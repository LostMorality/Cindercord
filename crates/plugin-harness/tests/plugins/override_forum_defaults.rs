use std::{
   env,
   path::PathBuf,
   process::Command,
};

use phoenix_runtime::{
   Chosen,
   discord::{
      Observed,
      observe_request,
      run_response_hooks,
      watch_response,
   },
};
use plugin_harness::{
   Event,
   Host,
   Paths,
   Session,
   scenario,
};
use rusqlite::Connection;
use serde_json::{
   Value,
   json,
};

const AS: &str = "FORUM_DEFAULTS_AS";
const NAME: &str = "override-forum-defaults";
/// An account whose cache the harness leaves to the test.
const OTHER: u64 = 777;

/// Runs `body` as each client in a process of its own. `scenario!` hands back
/// only messages, and these events are channels.
fn on_every_client(test: &str, body: fn(&Session)) {
   if let Some(host) = env::var(AS).ok().and_then(|host| host.parse::<Host>().ok()) {
      let paths = Paths::from_env(host).expect("the harness paths are set");
      body(&Session::start(&paths, host, NAME).expect("the plugin starts"));
      return;
   }
   let hosts = Paths::hosts().expect("the harness paths are set");
   assert!(!hosts.is_empty());
   for host in hosts {
      let ran = Command::new(env::current_exe().expect("the test binary has a path"))
         .args([
            &format!("override_forum_defaults::{test}"),
            "--exact",
            "--nocapture",
            "--test-threads=1",
         ])
         .env(AS, host.to_string())
         .output()
         .expect("the test binary starts");
      assert!(
         ran.status.success() && String::from_utf8_lossy(&ran.stdout).contains("1 passed"),
         "as {host}:\n{}",
         String::from_utf8_lossy(&ran.stderr)
      );
   }
}

fn deliver(session: &Session, event: &str, data: &Value) {
   let frame = json!({"t": event, "d": data}).to_string();
   assert!(session.receive(&frame).expect("the plugin settles"), "no {event}");
}

/// Everything Discord took since the last call, without the typing that makes
/// it take what plugins added.
fn taken(session: &Session) -> Vec<Value> {
   deliver(session, "TYPING_START", &json!({}));
   let mut all: Vec<Value> = std::iter::from_fn(|| session.taken())
      .map(|payload| serde_json::from_str(&payload).expect("Discord takes JSON"))
      .collect();
   assert_eq!(all.pop(), Some(json!({})));
   all
}

fn choose(session: &Session, key: &str, value: &str) {
   phoenix_runtime::set_setting(session.name(), key, Chosen::Text(value.to_owned()));
   session.wait().expect("the plugin settles");
}

fn defaults(channel: &Value) -> [&Value; 2] {
   [&channel["default_forum_layout"], &channel["default_sort_order"]]
}

fn forum(id: &str, layout: Value, sort: Value) -> Value {
   json!({
      "id": id,
      "guild_id": "5",
      "type": 15,
      "name": "help",
      "topic": "Read \"this\"",
      "permission_overwrites": [{"id": "5", "type": 0, "allow": "0", "deny": "1024"}],
      "default_forum_layout": layout,
      "default_sort_order": sort,
   })
}

fn patched(body: &Value) -> Value {
   let sent = body.to_string().into_bytes();
   let Observed::Now(action) = observe_request(
      "PATCH",
      "https://discord.com/api/v9/channels/10",
      &[],
      &sent,
   ) else {
      panic!("the request is held");
   };
   serde_json::from_slice(&action.outgoing(sent).expect("the request goes out"))
      .expect("the body is JSON")
}

#[test]
fn starts_with_list_and_recently_active() {
   on_every_client("starts_with_list_and_recently_active", |session| {
      deliver(session, "CHANNEL_CREATE", &forum("10", json!(2), json!(1)));
      assert_eq!(taken(session), [forum("10", json!(1), json!(0))]);
   });
}

#[test]
fn changes_forums_and_media_channels_only() {
   on_every_client("changes_forums_and_media_channels_only", |session| {
      choose(session, "defaultLayout", "2");
      choose(session, "defaultSortOrder", "1");
      let mut media = forum("11", json!(0), Value::Null);
      media["type"] = json!(16);
      let text = json!({"id": "12", "type": 0, "name": "chat"});
      let mut bare = forum("13", Value::Null, Value::Null);
      let fields = bare.as_object_mut().expect("a channel is an object");
      fields.remove("default_forum_layout");
      fields.remove("default_sort_order");
      deliver(
         session,
         "GUILD_CREATE",
         &json!({"id": "5", "channels": [forum("10", json!(1), json!(0)), media, text, bare, null]}),
      );
      let took = taken(session);
      let channels = &took[0]["channels"];
      for at in [0, 1, 3] {
         assert_eq!(defaults(&channels[at]), [&json!(2), &json!(1)]);
      }
      assert_eq!(channels[2], text);
      assert_eq!(channels[4], Value::Null);
   });
}

#[test]
fn changes_every_server_of_a_new_session() {
   on_every_client("changes_every_server_of_a_new_session", |session| {
      deliver(
         session,
         "READY",
         &json!({"user": {"id": "1"}, "guilds": [
            {"id": "5", "channels": [forum("10", json!(2), Value::Null)]},
            {"id": "6", "unavailable": true},
            {"id": "7", "partial_updates": {"channels": [forum("20", json!(2), json!(1))]}},
         ]}),
      );
      let took = taken(session);
      let guilds = &took[0]["guilds"];
      assert_eq!(defaults(&guilds[0]["channels"][0]), [&json!(1), &json!(0)]);
      assert_eq!(
         defaults(&guilds[2]["partial_updates"]["channels"][0]),
         [&json!(1), &json!(0)]
      );
   });
}

#[test]
fn a_changed_setting_redraws_known_forums() {
   on_every_client("a_changed_setting_redraws_known_forums", |session| {
      deliver(
         session,
         "GUILD_CREATE",
         &json!({"id": "5", "channels": [{"id": "10", "type": 15, "name": "help"}]}),
      );
      taken(session);
      choose(session, "defaultLayout", "2");
      let took = taken(session);
      assert_eq!(took.len(), 1);
      assert_eq!(took[0]["guild_id"], "5");
      assert_eq!(defaults(&took[0]), [&json!(2), &json!(0)]);
      choose(session, "defaultLayout", "2");
      assert!(taken(session).is_empty(), "redrew a forum that was right");

      deliver(session, "GUILD_DELETE", &json!({"id": "5", "unavailable": true}));
      taken(session);
      choose(session, "defaultLayout", "1");
      assert_eq!(taken(session).len(), 1, "an outage lost the forum");

      deliver(session, "CHANNEL_DELETE", &json!({"id": "10", "type": 15}));
      taken(session);
      choose(session, "defaultSortOrder", "1");
      assert!(taken(session).is_empty(), "brought a deleted forum back");
   });
}

#[test]
fn saving_channel_settings_keeps_the_servers_defaults() {
   on_every_client("saving_channel_settings_keeps_the_servers_defaults", |session| {
      deliver(session, "CHANNEL_UPDATE", &forum("10", json!(2), Value::Null));
      assert_eq!(
         patched(&json!({"name": "new", "default_forum_layout": 1, "default_sort_order": 0})),
         json!({"name": "new"})
      );
      let picked = json!({"default_forum_layout": 2, "default_sort_order": 1});
      assert_eq!(patched(&picked), picked);

      deliver(session, "CHANNEL_UPDATE", &forum("10", json!(1), json!(0)));
      let same = json!({"default_forum_layout": 1, "default_sort_order": 0});
      assert_eq!(patched(&same), same);
   });
}

#[test]
fn changes_channels_discord_answers_with() {
   on_every_client("changes_channels_discord_answers_with", |session| {
      let answer = |method: &str, path: &str, status: i32, body: &Value| -> Value {
         let sent = body.to_string().into_bytes();
         let url = format!("https://discord.com/api/v9{path}");
         let got = match watch_response(method, &url) {
            Some(watched) => run_response_hooks(watched, status, sent).1,
            None => sent,
         };
         session.wait().expect("the plugin settles");
         serde_json::from_slice(&got).expect("the answer is JSON")
      };
      let real = forum("10", json!(2), json!(1));
      let ours = forum("10", json!(1), json!(0));
      assert_eq!(answer("GET", "/channels/10", 200, &real), ours);
      assert_eq!(answer("PATCH", "/channels/10", 200, &real), ours);
      assert_eq!(answer("GET", "/guilds/5/channels", 200, &json!([real])), json!([ours]));
      assert_eq!(answer("GET", "/channels/10", 404, &real), real);
   });
}

fn cache(tables: &str) -> Connection {
   let mark = format!("sunbird-harness-{}-", std::process::id());
   let home: PathBuf = std::fs::read_dir(env::temp_dir())
      .expect("the temp folder reads")
      .filter_map(Result::ok)
      .filter(|entry| entry.file_name().to_string_lossy().starts_with(&mark))
      .max_by_key(std::fs::DirEntry::file_name)
      .expect("the harness made its folder")
      .path();
   // Else the newest file is the one read, and both are from this moment.
   std::fs::remove_dir_all(home.join("store")).expect("the harness's own cache goes");
   let store = home.join("store").join(OTHER.to_string());
   std::fs::create_dir_all(&store).expect("the cache folder is made");
   let cache = Connection::open(store.join("cache.sqlite")).expect("the cache opens");
   for table in tables.split(' ') {
      cache
         .execute_batch(&format!(
            "CREATE TABLE {table} (k TEXT PRIMARY KEY NOT NULL, v BLOB NOT NULL) WITHOUT ROWID;"
         ))
         .expect("the table is made");
   }
   cache
}

fn store(cache: &Connection, table: &str, id: u64, value: &Value) {
   cache
      .execute(
         &format!("INSERT OR REPLACE INTO {table} (k, v) VALUES (?1, ?2)"),
         (format!("{:020}:{id:020}", 5), value.to_string().into_bytes()),
      )
      .expect("the row is stored");
}

fn sign_in(session: &Session) -> Vec<Value> {
   deliver(
      session,
      "READY",
      &json!({"user": {"id": OTHER.to_string()}, "guilds": [{"id": "5"}]}),
   );
   let mut took = taken(session);
   took.remove(0);
   took.sort_by_key(|channel| channel["id"].to_string());
   took
}

#[test]
fn reads_forums_ready_left_out_from_the_cache() {
   on_every_client("reads_forums_ready_left_out_from_the_cache", |session| {
      let cache = cache("channels");
      store(&cache, "channels", 10, &forum("10", json!(2), json!(1)));
      store(&cache, "channels", 11, &forum("11", json!(1), json!(0)));
      store(&cache, "channels", 12, &json!({"id": "12", "type": 0}));
      assert_eq!(sign_in(session), [forum("10", json!(1), json!(0))]);
      assert_eq!(
         patched(&json!({"default_forum_layout": 1})),
         json!({}),
         "the server's own default is lost"
      );

      // The client stores what it was handed, which is not the server's own.
      store(&cache, "channels", 10, &forum("10", json!(1), json!(0)));
      session.turn(false).expect("the plugin stops");
      assert_eq!(
         taken(session),
         [forum("10", json!(2), json!(1))],
         "the server's own defaults are back"
      );
      session.turn(true).expect("the plugin starts");
      assert_eq!(
         taken(session),
         [forum("10", json!(1), json!(0))],
         "the cache still has ours, which Discord no longer shows"
      );
      assert_eq!(patched(&json!({"default_forum_layout": 1})), json!({}));
   });
}

#[test]
fn hands_back_cached_forums_with_their_permissions() {
   on_every_client("hands_back_cached_forums_with_their_permissions", |session| {
      let cache = cache("channels channel_overwrites channel_topics");
      let whole = forum("10", json!(2), json!(1));
      for id in [10, 11, 12] {
         store(&cache, "channels", id, &json!({
            "type": 15,
            "name": "help",
            "default_forum_layout": 2,
            "default_sort_order": 1,
         }));
      }
      store(&cache, "channel_overwrites", 10, &whole["permission_overwrites"]);
      store(&cache, "channel_topics", 10, &whole["topic"]);
      store(&cache, "channel_overwrites", 12, &json!("packed"));
      let mut bare = forum("11", json!(1), json!(0));
      bare["permission_overwrites"] = json!([]);
      bare.as_object_mut().expect("a channel is an object").remove("topic");
      assert_eq!(
         sign_in(session),
         [forum("10", json!(1), json!(0)), bare],
         "a forum whose permissions do not read is left alone"
      );
   });
}

#[test]
fn leaves_the_forums_of_a_left_server_alone() {
   on_every_client("leaves_the_forums_of_a_left_server_alone", |session| {
      deliver(session, "CHANNEL_CREATE", &forum("10", json!(1), json!(0)));
      let mut other = forum("20", json!(1), json!(0));
      other["guild_id"] = json!("6");
      deliver(session, "CHANNEL_CREATE", &other);
      deliver(session, "GUILD_DELETE", &json!({"id": "5"}));
      taken(session);
      choose(session, "defaultLayout", "2");
      let took = taken(session);
      assert_eq!(took.len(), 1);
      assert_eq!(took[0]["id"], "20");
   });
}

#[test]
fn a_redraw_keeps_the_latest_post() {
   on_every_client("a_redraw_keeps_the_latest_post", |session| {
      let cache = cache("channels");
      sign_in(session);
      let mut seen = forum("10", json!(1), json!(0));
      seen["last_message_id"] = json!("100");
      deliver(session, "CHANNEL_UPDATE", &seen);
      taken(session);
      seen["last_message_id"] = json!("200");
      store(&cache, "channels", 10, &seen);
      choose(session, "defaultSortOrder", "1");
      let took = taken(session);
      assert_eq!(took.len(), 1);
      assert_eq!(took[0]["last_message_id"], "200");
      assert_eq!(defaults(&took[0]), [&json!(1), &json!(1)]);
   });
}

scenario!(reads_the_cache_of_an_account_that_comes_to_the_front, |app| {
   let cache = cache("channels");
   store(&cache, "channels", 10, &forum("10", json!(2), json!(1)));
   assert!(app.edited().is_none());
   assert_eq!(phoenix_runtime::account::current_user(), Some(app.me()));
   app.accounts(OTHER, true);
   phoenix_runtime::account::nudge_now();
   app.wait_until("its forums are redrawn", |app| app.edited().is_some());
});

scenario!(redraws_after_an_account_switch, |app| {
   app.accounts(app.me(), true);
   let forum = forum("10", json!(1), json!(0));
   let ready = json!({
      "user": {"id": app.me().to_string()},
      "guilds": [{"id": "5", "channels": [forum]}],
   });
   app.gateway_json(Event::Ready, &ready.to_string());
   app.accounts(OTHER, true);
   app.setting("defaultLayout").pick("2");
   assert!(app.edited().is_some(), "the account behind keeps the old default");
   assert!(app.edited().is_none(), "redrawn twice");
});
