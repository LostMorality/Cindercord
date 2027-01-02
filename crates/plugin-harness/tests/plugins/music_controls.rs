use std::{
   io::{
      BufRead,
      BufReader,
      Read,
      Write,
   },
   net::{
      TcpListener,
      TcpStream,
   },
   thread,
   time::{
      Duration,
      Instant,
   },
};

use phoenix_runtime::{
   Chosen,
   PageKind,
   gateway,
};
use plugin_harness::{
   Api,
   App,
   Method,
   Page,
   scenario,
};
use serde_json::{
   Value,
   json,
};

const PLAYER: &str = "https://api.spotify.com/v1/me/player";
const LYRICA: &str = "https://lyrica.thororen.com/lyrics/";
const GOOGLE: &str = "https://translate.googleapis.com/translate_a/single";
/// Marks the ids of what plugins hold.
const HELD: u64 = 1 << 63;

fn playing(playing: bool) -> Value {
   json!({
      "device": {"id": "dev", "is_active": true, "volume_percent": 40},
      "is_playing": playing,
      "progress_ms": 61_000,
      "shuffle_state": false,
      "repeat_state": "context",
      "item": {
         "type": "track", "id": "song1", "name": "A Song", "duration_ms": 187_000,
         "artists": [{"name": "First"}, {"name": "Second"}],
         "album": {"name": "Album", "images": [{"url": "https://i.scdn.co/image/a"}]}
      }
   })
}

fn connects(app: &App, player: &Value) {
   app.plain_panels();
   links(app, player);
}

/// [`connects`] on a client whose user panel takes nodes.
fn links(app: &App, player: &Value) {
   let discord = |path: &str, body: Value| {
      app.reply_with(
         Api::Other {
            method: Method::Get,
            path:   path.to_owned(),
         },
         200,
         &body,
      );
   };
   discord(
      "/users/@me/connections",
      json!([
         {"type": "steam", "id": "1"}, {"type": "spotify", "id": "me", "revoked": false}
      ]),
   );
   discord(
      "/users/@me/connections/spotify/me/access-token",
      json!({"access_token": "tok"}),
   );
   app.web(PLAYER, 200, player);
}

fn title(app: &App) -> Option<String> {
   app.panel().map(|panel| panel.title)
}

scenario!(asks_nothing_until_a_player_is_wanted, |app| {
   connects(app, &playing(true));
   app.elapse(Duration::from_secs(3));
   assert_eq!(title(app), None);
   assert!(app.fetched().is_empty(), "fetched {:?}", app.fetched());
});

scenario!(shows_and_steers_spotify, |app| {
   connects(app, &playing(true));
   app.setting("showSpotifyControls").switch(true);
   app.wait_until("the player", |app| app.panel().is_some());
   let panel = app.panel().expect("the player shows");
   assert_eq!(panel.title, "A Song");
   assert_eq!(panel.subtitle, "First, Second\nAlbum");
   let asked = app
      .raw_requests()
      .into_iter()
      .find(|request| request.url == PLAYER)
      .expect("the player was read");
   assert!(
      asked
         .headers
         .iter()
         .any(|(name, value)| name.eq_ignore_ascii_case("authorization") && value == "Bearer tok")
   );

   for route in ["shuffle", "seek", "pause", "next", "repeat"] {
      app.web(&format!("{PLAYER}/{route}"), 204, &json!(null));
   }
   for id in 1..40 {
      phoenix_runtime::wasm_button_pressed(HELD | id);
      thread::sleep(Duration::from_millis(5));
   }
   app.wait_until("the buttons", |app| {
      app.fetched()
         .iter()
         .filter(|url| url.contains("device_id=dev"))
         .count()
         >= 5
   });
   let mut told = app
      .raw_requests()
      .into_iter()
      .filter(|request| request.url.contains("device_id=dev"))
      .map(|request| {
         format!(
            "{} {}",
            request.method,
            request.url.trim_start_matches(PLAYER)
         )
      })
      .collect::<Vec<_>>();
   told.sort();
   assert_eq!(told, [
      "POST /next?device_id=dev",
      "PUT /pause?device_id=dev",
      "PUT /repeat?state=track&device_id=dev",
      "PUT /seek?position_ms=0&device_id=dev",
      "PUT /shuffle?state=true&device_id=dev",
   ]);
});

scenario!(tells_other_plugins_it_paused_spotify, |app| {
   phoenix_runtime::save_source(
      "listener",
      r#"// @id example.listener
// @permissions ipc
const controls = { plugin: "cindercord.music-controls", service: "spotify", version: "^1" };
phoenix.ipc.subscribe(controls, "paused", () => phoenix.storage.set("heard", true));"#
         .to_owned(),
   )
   .unwrap();
   let heard = || {
      let stored = phoenix_runtime::state()
         .expect("the runtime runs")
         .storage_path("listener");
      std::fs::read_to_string(stored).is_ok_and(|stored| stored.contains("heard"))
   };
   connects(app, &playing(true));
   app.setting("showSpotifyControls").switch(true);
   app.wait_until("the player", |app| app.panel().is_some());
   assert!(!heard());
   app.web(&format!("{PLAYER}/pause"), 204, &json!(null));
   for id in 1..40 {
      phoenix_runtime::wasm_button_pressed(HELD | id);
      thread::sleep(Duration::from_millis(5));
   }
   app.wait_until("word of the pause", |_| heard());
});

scenario!(a_refused_wait_is_kept, |app| {
   connects(app, &playing(true));
   app.web(PLAYER, 429, &json!({}));
   app.setting("showSpotifyControls").switch(true);
   app.wait_until("the player's read", |app| !app.fetched().is_empty());
   app.elapse(Duration::from_secs(3));
   assert_eq!(app.fetched().len(), 1);
   assert_eq!(title(app), None);
});

scenario!(
   sings_translated_and_forgets,
   storage = None,
   settings = &[("lyricsConversion", Chosen::Text("Translated".to_owned()))],
   |app| {
      connects(app, &playing(true));
      app.web(
         LYRICA,
         200,
         &json!({"status": "success", "data": {"timed_lyrics": [
            {"text": "one", "start_time": 1000, "end_time": 2000},
            {"text": " \u{266a} ", "start_time": 59_000, "end_time": 60_000},
            {"text": "hallo", "start_time": 60_500, "end_time": 70_000},
            {"text": "welt", "start_time": 180_000, "end_time": 181_000}
         ]}}),
      );
      app.web(
         GOOGLE,
         200,
         &json!({"sentences": [{"trans": "hello", "orig": "hallo"}]}),
      );
      app.setting("showSpotifyLyrics").switch(true);
      app.wait_until("the lyrics", |app| title(app).as_deref() == Some("hello"));
      assert!(app.fetched().contains(&format!(
         "{LYRICA}?artist=First&song=A+Song&timestamps=true"
      )));
      assert_eq!(
         app.fetched()
            .iter()
            .filter(|url| url.starts_with(GOOGLE))
            .count(),
         3,
         "each different line is asked about once"
      );
      app.setting("lyricsConversion").pick("None");
      app.wait_until("the original", |app| title(app).as_deref() == Some("hallo"));
      app.setting("translateTo").pick("de");
      assert_eq!(app.toasts(), ["Translations cleared"]);
      app.setting("purgeLyricsCache").press();
      assert_eq!(
         app.toasts().last().map(String::as_str),
         Some("Lyrics cache purged")
      );
   }
);

scenario!(no_lyrics_leave_a_note, |app| {
   connects(app, &playing(true));
   app.web(LYRICA, 200, &json!({"status": "error"}));
   app.setting("showSpotifyLyrics").switch(true);
   app.wait_until("the note", |app| title(app).as_deref() == Some("\u{266a}"));
   app.setting("showMusicNoteOnNoLyrics").switch(false);
   app.wait_until("nothing", |app| title(app).is_none());
});

/// TidaLuna's side of the connection the plugin opens to `server`.
fn accept(server: &TcpListener) -> TcpStream {
   server
      .set_nonblocking(true)
      .expect("the listener need not block");
   let started = Instant::now();
   let mut stream = loop {
      match server.accept() {
         Ok((stream, _)) => break stream,
         Err(err) => {
            assert!(
               started.elapsed() < Duration::from_secs(10),
               "the plugin did not connect: {err}"
            );
         },
      }
      thread::sleep(Duration::from_millis(10));
   };
   stream
      .set_nonblocking(false)
      .expect("the stream waits for what comes");
   stream
      .set_read_timeout(Some(Duration::from_secs(5)))
      .expect("the timeout is set");
   let mut lines = BufReader::new(stream.try_clone().expect("the stream is shared")).lines();
   let first = lines.next().expect("a request").expect("a line");
   assert_eq!(first, "GET / HTTP/1.1");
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
   write!(
      stream,
      "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: \
       Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n",
      phoenix_runtime::web_socket_answer(&key)
   )
   .expect("the answer goes out");
   stream
}

/// The next message the plugin sends, all of which are short.
fn told(stream: &mut TcpStream) -> Value {
   let mut head = [0; 6];
   stream.read_exact(&mut head).expect("a frame comes");
   assert_eq!(head[0], 0x81, "a whole text message");
   let mut words = vec![0; usize::from(head[1] & 0x7F)];
   stream.read_exact(&mut words).expect("the words");
   for (index, byte) in words.iter_mut().enumerate() {
      *byte ^= head[2 + index % 4];
   }
   serde_json::from_slice(&words).expect("the plugin sends JSON")
}

fn tell(stream: &mut TcpStream, message: &Value) {
   let words = message.to_string();
   let length = u16::try_from(words.len()).expect("a short message");
   let mut frame = vec![0x81, 126];
   frame.extend(length.to_be_bytes());
   frame.extend(words.as_bytes());
   stream.write_all(&frame).expect("the message goes out");
}

scenario!(shows_and_steers_tidal, |app| {
   app.plain_panels();
   let server = TcpListener::bind("127.0.0.1:0").expect("a free port");
   let port = server.local_addr().expect("the listener has a port").port();
   app.setting("websocketURL")
      .text(&format!("ws://localhost:{port}"));
   let greeted = thread::spawn(move || accept(&server));
   app.setting("showTidalControls").switch(true);
   let mut tidal = greeted.join().expect("the plugin connects");
   assert_eq!(
      told(&mut tidal),
      json!({
         "action": "subscribe", "all": true, "fields": ["currentTime"]
      })
   );
   tell(
      &mut tidal,
      &json!({"type": "update", "all": true, "fields": {
         "track": {
            "id": 7, "title": "Wave", "artist": {"name": "Sea"}, "album": {"title": "Shore"},
            "duration": 100
         },
         "currentTime": 50, "playing": true, "repeatMode": 1, "shuffle": false,
         "coverUrl": "https://resources.tidal.com/a.jpg", "padding": "so the length takes two bytes"
      }}),
   );
   app.wait_until("the player", |app| app.panel().is_some());
   let panel = app.panel().expect("the player shows");
   assert_eq!(
      (panel.title.as_str(), panel.subtitle.as_str()),
      ("Wave", "by Sea\non Shore")
   );

   for id in 1..40 {
      phoenix_runtime::wasm_button_pressed(HELD | id);
      thread::sleep(Duration::from_millis(5));
   }
   let mut asked = (0..5)
      .map(|_| told(&mut tidal).to_string())
      .collect::<Vec<_>>();
   asked.sort();
   assert_eq!(asked, [
      json!({"action": "next"}).to_string(),
      json!({"action": "pause"}).to_string(),
      json!({"action": "seek", "time": 0}).to_string(),
      json!({"action": "setRepeatMode", "mode": 2}).to_string(),
      json!({"action": "setShuffleMode", "shuffle": true}).to_string(),
   ]);

   app.setting("showTidalControls").switch(false);
   let left = std::iter::repeat_with(|| tidal.read(&mut [0; 64]))
      .take(8)
      .any(|read| matches!(read, Ok(0)));
   assert!(left, "the connection outlived the player");
   assert!(app.panel().is_none());
});

scenario!(another_address_starts_a_player_of_its_own, |app| {
   app.plain_panels();
   let listen = || {
      let server = TcpListener::bind("127.0.0.1:0").expect("a free port");
      let port = server.local_addr().expect("the listener has a port").port();
      (
         thread::spawn(move || accept(&server)),
         format!("ws://localhost:{port}"),
      )
   };
   let update = |title: &str, repeat: u64| {
      json!({"type": "update", "all": true, "fields": {
         "track": {"id": title, "title": title, "artist": {"name": "Sea"}, "duration": 100},
         "currentTime": 50, "playing": true, "repeatMode": repeat, "shuffle": false,
         "padding": "so the length of this message takes two bytes in its frame, as the others do"
      }})
   };
   let (first, address) = listen();
   app.setting("websocketURL").text(&address);
   app.setting("showTidalControls").switch(true);
   let mut old = first.join().expect("the plugin connects");
   told(&mut old);
   tell(&mut old, &update("Old", 2));
   app.wait_until("the player", |app| title(app).as_deref() == Some("Old"));

   let (second, address) = listen();
   app.setting("websocketURL").text(&address);
   let mut new = second.join().expect("the plugin connects");
   told(&mut new);
   tell(&mut new, &update("New", 0));
   app.wait_until("the other player", |app| {
      title(app).as_deref() == Some("New")
   });
   for id in 1..60 {
      phoenix_runtime::wasm_button_pressed(HELD | id);
      thread::sleep(Duration::from_millis(5));
   }
   let asked = (0..5).map(|_| told(&mut new)).collect::<Vec<_>>();
   assert!(asked.contains(&json!({"action": "setRepeatMode", "mode": 1})));
   assert_eq!(title(app).as_deref(), Some("New"));
});

/// Tells the plugin that a connection of the account changed, and gives it
/// time to take that in.
fn links_another() {
   gateway::observe(
      gateway::event("USER_CONNECTIONS_UPDATE").expect("the build has the event"),
      "{}",
   );
   thread::sleep(Duration::from_millis(300));
}

scenario!(
   an_answer_from_before_a_connection_changed_is_dropped,
   |app| {
      connects(app, &playing(true));
      app.before_reply(links_another);
      app.setting("showSpotifyControls").switch(true);
      app.wait_until("the player", |app| app.panel().is_some());
      let paths = app
         .requests()
         .into_iter()
         .map(|request| format!("{request:?}"))
         .collect::<Vec<_>>();
      assert_eq!(paths.len(), 3, "asked {paths:?}");
      assert!(!paths[1].contains("access-token"), "asked {paths:?}");
      assert!(paths[2].contains("access-token"), "asked {paths:?}");
      assert_eq!(app.fetched().len(), 1);
   }
);

scenario!(a_press_is_not_sent_for_the_next_account, |app| {
   connects(app, &playing(true));
   app.setting("showSpotifyControls").switch(true);
   app.wait_until("the player", |app| app.panel().is_some());
   app.web(&format!("{PLAYER}/"), 401, &json!(null));
   app.before_reply(links_another);
   let pressed = |app: &App| {
      app.fetched()
         .iter()
         .filter(|url| url.starts_with(&format!("{PLAYER}/")))
         .count()
   };
   for id in 1..40 {
      phoenix_runtime::wasm_button_pressed(HELD | id);
      app.elapse(Duration::from_millis(20));
      if pressed(app) > 0 {
         break;
      }
   }
   app.elapse(Duration::from_secs(1));
   assert_eq!(pressed(app), 1, "asked {:?}", app.fetched());
});

scenario!(
   discord_is_asked_once_about_a_missing_spotify_account,
   |app| {
      let connections = || {
         Api::Other {
            method: Method::Get,
            path:   "/users/@me/connections".to_owned(),
         }
      };
      app.reply_with(connections(), 200, &json!([{"type": "steam", "id": "1"}]));
      app.setting("showSpotifyControls").switch(true);
      let asked = |app: &App| app.requests().len();
      app.wait_until("the question", |app| asked(app) == 1);
      let told = |event: &str, json: &str| {
         gateway::observe(
            gateway::event(event).expect("the build has the event"),
            json,
         );
         app.elapse(Duration::from_secs(2));
      };
      told("SESSIONS_REPLACE", "[]");
      told("SESSIONS_REPLACE", "[]");
      assert_eq!(asked(app), 1);
      told("USER_CONNECTIONS_UPDATE", "{}");
      assert_eq!(asked(app), 2, "a newly linked account is not looked for");
      assert!(app.fetched().is_empty());
   }
);

scenario!(
   a_line_without_a_romanization_is_no_failure,
   storage = None,
   settings = &[("lyricsConversion", Chosen::Text("Romanized".to_owned()))],
   |app| {
      connects(app, &playing(true));
      app.web(
         LYRICA,
         200,
         &json!({"status": "success", "data": {"timed_lyrics": [
            {"text": "caf\u{e9}", "start_time": 60_500, "end_time": 70_000}
         ]}}),
      );
      app.web(GOOGLE, 200, &json!({"sentences": [{"orig": "caf\u{e9}"}]}));
      app.setting("showSpotifyLyrics").switch(true);
      app.wait_until("Google", |app| {
         app.fetched().iter().any(|url| url.starts_with(GOOGLE))
      });
      app.elapse(Duration::from_secs(1));
      assert_eq!(title(app).as_deref(), Some("caf\u{e9}"));
      assert!(app.banners().is_empty());
   }
);

/// What the plugin draws over the user's name while it shows.
fn drawn(app: &App) -> Option<Page<'_>> {
   app.settings_card(Some("user-panel"))
      .filter(|card| !card.draws(|kind| matches!(kind, PageKind::Box(style) if style.opacity == 0.0)))
}

/// Whether `card` leaves `px` of room.
fn high(card: &Page<'_>, px: u32) -> bool {
   card.draws(|kind| matches!(kind, PageKind::Box(style) if style.height == Some(px)))
}

fn says(app: &App, text: &str) -> bool {
   drawn(app).is_some_and(|card| card.texts().contains(&text))
}

fn lyrics(app: &App) {
   app.web(
      LYRICA,
      200,
      &json!({"status": "success", "data": {"timed_lyrics": [
         {"text": "before", "start_time": 1000, "end_time": 2000},
         {"text": "sung", "start_time": 60_500, "end_time": 170_000},
         {"text": "after", "start_time": 180_000, "end_time": 181_000},
         {"text": "last", "start_time": 182_000, "end_time": 183_000}
      ]}}),
   );
}

scenario!(draws_the_player_and_seeks, |app| {
   let mut player = playing(false);
   player["shuffle_state"] = json!(true);
   links(app, &player);
   app.setting("showSpotifyControls").switch(true);
   app.wait_until("the player", |app| says(app, "A Song"));
   assert!(app.panel().is_none(), "both players show");
   let card = drawn(app).expect("the player shows");
   for text in ["First", "Second", "Album", "01:01", "03:07"] {
      assert!(card.texts().contains(&text), "no {text} in {:?}", card.texts());
   }
   assert!(high(&card, 155), "the player is another height");
   assert!(!card.extras().iter().any(|extras| extras.hover_shown
      && extras.layer.is_none()));
   let bar = card
      .extras()
      .into_iter()
      .find_map(|extras| extras.bar.clone())
      .expect("the seek bar is thin");
   assert_eq!((bar.height, bar.thumb), (3.0, 16.0));
   // Shuffle and repeat are on.
   assert_eq!(
      card
         .backgrounds()
         .into_iter()
         .filter(|color| *color == "#1db9541a")
         .count(),
      2
   );
   // The volume in the cover's menu comes before the bar.
   card.slide(1, 90_400.0);
   app.wait_until("the new time", |app| says(app, "01:30"));
   let sought = |app: &App| {
      app.raw_requests()
         .into_iter()
         .filter(|request| request.url.starts_with(&format!("{PLAYER}/seek")))
         .map(|request| request.url)
         .collect::<Vec<_>>()
   };
   app.wait_until("the seek", |app| !sought(app).is_empty());
   assert_eq!(sought(app), [format!(
      "{PLAYER}/seek?position_ms=90400&device_id=dev"
   )]);
   player["device"]["volume_percent"] = json!(25);
   app.web(PLAYER, 200, &player);
   let menus = card.menus();
   card.slide(0, 25.0);
   app.wait_until("the volume", |app| {
      app.raw_requests().iter().any(|request| {
         request.url == format!("{PLAYER}/volume?volume_percent=25&device_id=dev")
      })
   });
   let volume = |app: &App| {
      drawn(app).is_some_and(|card| {
         card.draws(|kind| matches!(kind, PageKind::Slider { value, max, .. } if (*value, *max) == (25.0, 100.0)))
      })
   };
   app.wait_until("the volume in the menu", volume);
   let now = drawn(app).expect("the player shows").menus();
   assert_eq!(now, menus, "the volume closes its menu");
});

scenario!(
   the_buttons_wait_for_the_pointer,
   storage = None,
   settings = &[("hoverControls", Chosen::Switch(true))],
   |app| {
      links(app, &playing(true));
      app.setting("showSpotifyControls").switch(true);
      app.wait_until("the player", |app| says(app, "A Song"));
      let card = drawn(app).expect("the player shows");
      assert!(high(&card, 123), "the player is another height");
      assert!(card.extras().iter().any(|extras| extras.hover_shown
         && extras.layer.is_none()));
   }
);

scenario!(draws_the_lyrics_and_their_dialog, |app| {
   links(app, &playing(false));
   lyrics(app);
   app.setting("showSpotifyLyrics").switch(true);
   app.wait_until("the lyrics", |app| says(app, "sung"));
   let card = drawn(app).expect("the lyrics show");
   let words = card
      .texts()
      .into_iter()
      .filter(|text| ["before", "sung", "after", "last"].contains(text))
      .collect::<Vec<_>>();
   assert_eq!(words, ["before", "sung", "after"]);
   let copy = card
      .buttons()
      .iter()
      .position(|label| *label == "Copy current lyric")
      .expect("the menu copies the lyric");
   card.press(copy);
   assert_eq!(app.toasts(), ["Lyric copied!"]);
   card.press_box(0);
   app.elapse(Duration::from_millis(100));
   let dialog = app.page();
   for text in ["before", "sung", "after", "last", "0:01", "3:00"] {
      assert!(
         dialog.texts().contains(&text),
         "no {text} in {:?}",
         dialog.texts()
      );
   }
   let menus = card.menus();
   // The cover, then the time of each line.
   dialog.press_box(3);
   app.wait_until("the next line", |app| says(app, "last"));
   let now = drawn(app).expect("the lyrics show").menus();
   assert_eq!(now, menus, "a new line closes the menu");
});

scenario!(a_song_without_lyrics_has_a_note, |app| {
   links(app, &playing(true));
   app.web(LYRICA, 200, &json!({"status": "error"}));
   app.setting("showSpotifyLyrics").switch(true);
   app.wait_until("the note", |app| {
      drawn(app).is_some_and(|card| card.tooltips().contains(&"No synced lyrics found"))
   });
   app.setting("showMusicNoteOnNoLyrics").switch(false);
   app.wait_until("nothing", |app| drawn(app).is_none());
});
