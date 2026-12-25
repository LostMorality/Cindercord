use std::{
   cell::RefCell,
   env,
   io::{
      BufRead,
      BufReader,
      ErrorKind,
      Read,
      Write,
   },
   net::{
      TcpListener,
      TcpStream,
      UdpSocket,
   },
   path::PathBuf,
   thread,
   time::{
      Duration,
      Instant,
   },
};

use plugin_harness::{
   App,
   Event,
   scenario,
};
use rusqlite::Connection;
use serde_json::{
   Value,
   json,
};

/// An account whose cache the harness leaves to the test. The one in front is
/// still [`App::me`].
const OTHER: u64 = 777;
const SERVER: u64 = 5;
const CHANNEL: u64 = 10;
const DM: u64 = 11;
const GROUP: u64 = 12;
const FRIEND: u64 = 20;
const AVATAR: &str = "https://cdn.discordapp.com/avatars/20/abc.webp?size=128";

fn wide(id: u64) -> String {
   format!("{id:020}")
}

fn within(server: u64, id: u64) -> String {
   format!("{server:020}:{id:020}")
}

fn put(cache: &Connection, table: &str, key: &str, value: &Value) {
   cache
      .execute(
         &format!("INSERT OR REPLACE INTO {table} (k, v) VALUES (?1, ?2)"),
         (key, value.to_string().into_bytes()),
      )
      .expect("the row is stored");
}

/// The cache of a client with a server that notifies about every message.
fn cache() -> Connection {
   let mark = format!("sunbird-harness-{}-", std::process::id());
   let home: PathBuf = std::fs::read_dir(env::temp_dir())
      .expect("the temp folder reads")
      .filter_map(Result::ok)
      .filter(|entry| entry.file_name().to_string_lossy().starts_with(&mark))
      .max_by_key(std::fs::DirEntry::file_name)
      .expect("the harness made its folder")
      .path();
   // Else the newest file is the one read, and both are from this moment.
   let _ = std::fs::remove_dir_all(home.join("store"));
   let store = home.join("store").join(OTHER.to_string());
   std::fs::create_dir_all(&store).expect("the cache folder is made");
   let cache = Connection::open(store.join("cache.sqlite")).expect("the cache opens");
   for table in "channels guilds members relationships roles user_guild_settings \
                 user_settings_proto users"
      .split(' ')
   {
      cache
         .execute_batch(&format!(
            "CREATE TABLE {table} (k TEXT PRIMARY KEY NOT NULL, v BLOB NOT NULL) WITHOUT ROWID;"
         ))
         .expect("the table is made");
   }
   put(&cache, "guilds", &wide(SERVER), &json!({
      "properties": {"name": "Home", "default_message_notifications": 0},
   }));
   put(&cache, "channels", &within(SERVER, CHANNEL), &json!({
      "guild_id": SERVER.to_string(), "type": 0, "name": "chat",
   }));
   put(&cache, "channels", &within(0, DM), &json!({
      "type": 1, "recipient_ids": [FRIEND.to_string()],
   }));
   put(&cache, "channels", &within(0, GROUP), &json!({
      "type": 3, "name": "Us", "recipient_ids": ["20", "21"],
   }));
   put(&cache, "users", &wide(FRIEND), &json!({"username": "friend"}));
   put(&cache, "roles", &within(SERVER, 30), &json!({"id": "30", "name": "Mods", "color": 65408}));
   put(&cache, "roles", &within(SERVER, 31), &json!({"id": "31", "name": "Plain", "color": 0}));
   cache
}

thread_local! {
   static LINK: RefCell<Option<TcpStream>> = const { RefCell::new(None) };
}

/// XSOverlay's side of the connection, which stays in [`LINK`].
struct Overlay(TcpListener);

impl Overlay {
   fn start(app: &App) -> Self {
      let overlay = Self(TcpListener::bind("127.0.0.1:0").expect("a free port"));
      let port = overlay.0.local_addr().expect("the listener has a port").port();
      overlay.greet(|| app.setting("webSocketPort").number(f64::from(port)));
      overlay
   }

   /// Takes the connection the plugin opens during `act`.
   fn greet(&self, act: impl FnOnce()) {
      let server = self.0.try_clone().expect("the listener is shared");
      let greeted = thread::spawn(move || accept(&server));
      act();
      LINK.set(Some(greeted.join().expect("the plugin connects")));
   }

   /// The next notification, out of the message around it.
   #[expect(clippy::unused_self, reason = "there is a link only while it runs")]
   fn next(&self) -> Value {
      let words = LINK.with_borrow_mut(|link| read_text(link.as_mut().expect("a connection")));
      let message: Value = serde_json::from_slice(&words).expect("the plugin sends JSON");
      assert_eq!(message["sender"], "Vencord");
      assert_eq!(message["target"], "xsoverlay");
      assert_eq!(message["command"], "SendNotification");
      assert_eq!(message["rawData"], Value::Null);
      let notification = message["jsonData"].as_str().expect("JSON in JSON");
      serde_json::from_str(notification).expect("the notification is JSON")
   }

   /// Whether the plugin sent nothing more.
   #[expect(clippy::unused_self, reason = "there is a link only while it runs")]
   fn quiet(&self) -> bool {
      LINK.with_borrow_mut(|link| {
         let link = link.as_mut().expect("a connection");
         let wait = |link: &TcpStream, time| {
            link.set_read_timeout(Some(time)).expect("the timeout is set");
         };
         wait(link, Duration::from_millis(100));
         let quiet = link.read(&mut [0]).is_err();
         wait(link, Duration::from_secs(5));
         quiet
      })
   }
}

fn accept(server: &TcpListener) -> TcpStream {
   let (stream, key) = asked(server);
   answer(stream, &key)
}

/// The next connection, given up on after ten seconds.
fn connection(server: &TcpListener) -> TcpStream {
   server.set_nonblocking(true).expect("the listener takes the mode");
   let started = Instant::now();
   loop {
      match server.accept() {
         Ok((stream, _)) => {
            stream.set_nonblocking(false).expect("the stream takes the mode");
            return stream;
         },
         Err(err) if err.kind() == ErrorKind::WouldBlock => {
            assert!(started.elapsed() < Duration::from_secs(10), "the plugin never connected");
            thread::sleep(Duration::from_millis(5));
         },
         Err(err) => panic!("accepting: {err}"),
      }
   }
}

/// A connection whose request waits for its answer, and the key it came with.
fn asked(server: &TcpListener) -> (TcpStream, String) {
   let stream = connection(server);
   stream
      .set_read_timeout(Some(Duration::from_secs(5)))
      .expect("the timeout is set");
   let mut lines = BufReader::new(stream.try_clone().expect("the stream is shared")).lines();
   let first = lines.next().expect("a request").expect("a line");
   assert_eq!(first, "GET /?client=Equicord HTTP/1.1");
   let key = lines
      .map(|line| line.expect("a line"))
      .take_while(|line| !line.is_empty())
      .find_map(|line| {
         let (name, value) = line.split_once(':')?;
         name
            .eq_ignore_ascii_case("sec-websocket-key")
            .then(|| value.trim().to_owned())
      })
      .expect("the request has a key");
   (stream, key)
}

fn answer(mut stream: TcpStream, key: &str) -> TcpStream {
   let answer = [
      "HTTP/1.1 101 Switching Protocols",
      "Upgrade: websocket",
      "Connection: Upgrade",
      &format!("Sec-WebSocket-Accept: {}", phoenix_runtime::web_socket_answer(key)),
      "\r\n",
   ]
   .join("\r\n");
   stream.write_all(answer.as_bytes()).expect("the answer goes out");
   stream
}

/// The next text frame's words, which a client masks.
fn read_text(stream: &mut TcpStream) -> Vec<u8> {
   let mut head = [0; 2];
   stream.read_exact(&mut head).expect("a frame comes");
   assert_eq!(head[0], 0x81, "a whole text message");
   assert_eq!(head[1] & 0x80, 0x80, "it is masked");
   let length = match head[1] & 0x7f {
      126 => {
         let mut long = [0; 2];
         stream.read_exact(&mut long).expect("a length");
         usize::from(u16::from_be_bytes(long))
      },
      short => usize::from(short),
   };
   let mut mask = [0; 4];
   stream.read_exact(&mut mask).expect("a mask");
   let mut words = vec![0; length];
   stream.read_exact(&mut words).expect("the words");
   for (index, byte) in words.iter_mut().enumerate() {
      *byte ^= mask[index % 4];
   }
   words
}

fn sign_in(app: &App) -> Connection {
   let cache = cache();
   let ready = json!({"user": {"id": OTHER.to_string()}, "guilds": []});
   app.gateway_json(Event::Ready, &ready.to_string());
   app.web_bytes(AVATAR, 200, b"picture");
   cache
}

fn arrives(app: &App, channel: u64, fields: &Value) {
   let mut message = json!({
      "id": "900",
      "type": 0,
      "flags": 0,
      "channel_id": channel.to_string(),
      "author": {"id": FRIEND.to_string(), "username": "friend", "avatar": "abc"},
      "content": "hi",
      "mention_everyone": false,
      "mentions": [],
      "mention_roles": [],
      "embeds": [],
      "attachments": [],
      "referenced_message": null,
   });
   if channel == CHANNEL {
      message["guild_id"] = json!(SERVER.to_string());
   }
   for (key, value) in fields.as_object().expect("fields") {
      message[key] = value.clone();
   }
   app.gateway_json(Event::MessageCreate, &message.to_string());
}

scenario!(a_server_message_shows_as_the_original_sends_it, |app| {
   let _cache = sign_in(app);
   let overlay = Overlay::start(app);
   arrives(app, CHANNEL, &json!({}));
   assert_eq!(
      overlay.next(),
      json!({
         "type": 1,
         "timeout": 3,
         "height": 100,
         "opacity": 1,
         "volume": 0.2,
         "audioPath": "default",
         "title": "friend (Home, #chat)",
         "content": "hi",
         "useBase64Icon": true,
         "icon": "cGljdHVyZQ==",
         "sourceApp": "Vencord",
      })
   );
});

scenario!(a_message_shows_without_its_avatar, |app| {
   let _cache = sign_in(app);
   app.web_bytes(AVATAR, 503, b"unavailable");
   let overlay = Overlay::start(app);
   arrives(app, CHANNEL, &json!({}));
   let sent = overlay.next();
   assert_eq!(sent["content"], "hi");
   assert_eq!(sent["icon"], "default");
   assert_eq!(sent["useBase64Icon"], false);
});

scenario!(titles_tell_private_chats_and_replies, |app| {
   let _cache = sign_in(app);
   let overlay = Overlay::start(app);
   arrives(app, DM, &json!({"referenced_message": {"id": "1"}}));
   assert_eq!(overlay.next()["title"], "friend (reply)");
   arrives(app, GROUP, &json!({}));
   assert_eq!(overlay.next()["title"], "friend (Us)");
});

scenario!(the_words_tell_what_a_message_holds, |app| {
   let _cache = sign_in(app);
   let overlay = Overlay::start(app);
   let said = |fields: Value| {
      arrives(app, CHANNEL, &fields);
      overlay.next()["content"].as_str().expect("words").to_owned()
   };
   assert_eq!(said(json!({"embeds": [{}]})), "hi [embed] ");
   assert_eq!(said(json!({"content": "", "embeds": [{}]})), "sent message embed(s)");
   assert_eq!(said(json!({"content": "", "sticker_items": [{}]})), "sent a sticker");
   assert_eq!(
      said(json!({"attachments": [
         {"filename": "a.zip"},
         {"filename": "b.png", "content_type": "image/png"},
      ]})),
      "hi [image: b.png]  [attachment: a.zip] "
   );
   assert_eq!(
      said(json!({
         "content": "<@12345678901234567> <@!12345678901234568> <a:wave:1> <:ok:2> <#10> <#99> <b",
         "mentions": [{"id": "12345678901234567", "username": "ann"}],
      })),
      "<color=#7289da><b>@ann</color></b> <color=#7289da><b>@unknown-user</color></b> :wave: :ok: \
       <b><color=#8a2be2>#chat</color></b> <#99> <b"
   );
   assert_eq!(
      said(json!({"content": "<@&30> <@&31> <@&30>", "mention_roles": ["30", "31"]})),
      "<b><color=#00ff80>@Mods</color></b> <b><color=#7289da>@Plain</color></b> <@&30>"
   );
});

scenario!(longer_messages_stay_longer, |app| {
   let _cache = sign_in(app);
   let overlay = Overlay::start(app);
   for (length, height, timeout) in [(100, 100, 3), (101, 150, 4), (201, 200, 5), (301, 250, 6)] {
      arrives(app, CHANNEL, &json!({"content": "a".repeat(length)}));
      let sent = overlay.next();
      assert_eq!(sent["height"], height);
      assert_eq!(sent["timeout"], timeout);
   }
   app.setting("lengthBasedTimeout").switch(false);
   app.setting("timeout").number(1.5);
   arrives(app, CHANNEL, &json!({"content": "a".repeat(301)}));
   assert_eq!(overlay.next()["timeout"], 1.5);
});

scenario!(the_switches_leave_messages_out, |app| {
   let _cache = sign_in(app);
   let overlay = Overlay::start(app);
   let bot = json!({"author": {"id": "20", "username": "bot", "avatar": "abc", "bot": true}});
   arrives(app, CHANNEL, &bot);
   arrives(app, CHANNEL, &json!({"author": {"id": app.me().to_string(), "username": "me", "avatar": "me"}}));
   assert!(!app.fetched().iter().any(|url| url.contains("avatars")));
   arrives(app, CHANNEL, &json!({"flags": 1 << 12}));
   app.setting("serverNotifications").switch(false);
   arrives(app, CHANNEL, &json!({}));
   assert!(overlay.quiet());

   arrives(app, DM, &json!({"content": "one"}));
   assert_eq!(overlay.next()["content"], "one");
   app.setting("dmNotifications").switch(false);
   app.setting("groupDmNotifications").switch(false);
   arrives(app, DM, &json!({}));
   arrives(app, GROUP, &json!({}));
   assert!(overlay.quiet());

   // The original asks the server switch once those for private chats are off.
   app.setting("serverNotifications").switch(true);
   arrives(app, DM, &json!({"content": "two"}));
   assert_eq!(overlay.next()["content"], "two");
   app.setting("botNotifications").switch(true);
   arrives(app, CHANNEL, &bot);
   assert_eq!(overlay.next()["title"], "bot (Home, #chat)");
});

scenario!(a_muted_server_stays_quiet, |app| {
   let cache = sign_in(app);
   put(&cache, "user_guild_settings", &wide(SERVER), &json!({
      "guild_id": SERVER.to_string(), "muted": true, "mute_config": null, "channel_overrides": [],
   }));
   let overlay = Overlay::start(app);
   arrives(app, CHANNEL, &json!({}));
   assert!(overlay.quiet());
});

scenario!(settings_of_the_account_before_do_not_stay, |app| {
   let _cache = sign_in(app);
   let overlay = Overlay::start(app);
   app.switch_on_read("guilds", app.me());
   app.gateway_json(
      Event::UserGuildSettingsUpdate,
      &json!({"guild_id": SERVER.to_string(), "muted": true, "channel_overrides": []}).to_string(),
   );
   arrives(app, CHANNEL, &json!({}));
   assert_eq!(overlay.next()["content"], "hi");
});

scenario!(a_call_that_rings_you_shows, |app| {
   let _cache = sign_in(app);
   let overlay = Overlay::start(app);
   app.call_update(GROUP, &[FRIEND]);
   assert!(overlay.quiet(), "it rings someone else");
   app.call_update(GROUP, &[FRIEND, app.me()]);
   let sent = overlay.next();
   assert_eq!(sent["title"], "Us is calling you...");
   assert_eq!(sent["content"], "Incoming call");
   assert_eq!(sent["icon"], "default");
   assert_eq!(sent["useBase64Icon"], false);
   assert_eq!(sent["sourceApp"], "Equicord");
   app.setting("callNotifications").switch(false);
   app.call_update(GROUP, &[FRIEND, app.me()]);
   assert!(overlay.quiet());
});

scenario!(the_test_button_connects_again, |app| {
   let overlay = Overlay::start(app);
   app.setting("test").press();
   assert_eq!(overlay.next()["title"], "Hello from Vendor!");

   LINK.set(None);
   app.elapse(Duration::from_millis(200));
   overlay.greet(|| app.setting("test").press());
   assert_eq!(overlay.next()["content"], "This is a test notification! explode");
});

scenario!(a_slow_connection_never_replaces_a_newer_one, |app| {
   let bound = || Overlay(TcpListener::bind("127.0.0.1:0").expect("a free port"));
   let (slow, new) = (bound(), bound());
   // Without waiting for the plugin, which waits for the answer itself.
   let moves = |to: &Overlay| {
      let port = to.0.local_addr().expect("the listener has a port").port();
      phoenix_runtime::set_setting(
         "xs-overlay",
         "webSocketPort",
         phoenix_runtime::Chosen::Number(f64::from(port)),
      );
   };
   moves(&slow);
   let (waiting, key) = asked(&slow.0);
   new.greet(|| moves(&new));
   let _old = answer(waiting, &key);
   app.elapse(Duration::from_millis(200));

   app.setting("test").press();
   assert_eq!(new.next()["title"], "Hello from Vendor!");
});

scenario!(an_older_xsoverlay_gets_a_datagram, |app| {
   let Ok(overlay) = UdpSocket::bind("127.0.0.1:42069") else {
      // A real XSOverlay runs here.
      return;
   };
   overlay
      .set_read_timeout(Some(Duration::from_secs(5)))
      .expect("the timeout is set");
   app.setting("preferUDP").switch(true);
   app.setting("test").press();
   let mut bytes = [0; 2048];
   let length = overlay.recv(&mut bytes).expect("a datagram comes");
   let sent: Value = serde_json::from_slice(&bytes[..length]).expect("the plugin sends JSON");
   assert_eq!(sent["messageType"], 1);
   assert_eq!(sent["title"], "Hello from Vendor!");
});
