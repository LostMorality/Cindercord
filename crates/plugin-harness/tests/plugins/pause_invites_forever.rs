use std::{
   env,
   process::Command,
};

use phoenix_runtime::MenuTarget;
use plugin_harness::{
   Api,
   App,
   Event,
   Host,
   Method,
   Paths,
   Server,
   Session,
   scenario,
};
use rusqlite::Connection;
use serde_json::{
   Value,
   json,
};

const ROLE: u64 = 700;
const MANAGE_ROLES: u64 = 1 << 28;
const MANAGE_GUILD: u64 = 1 << 5;
const ADMINISTRATOR: u64 = 1 << 3;

/// A session with `server`, where the account's role has `permissions`.
fn ready(app: &App, server: Server, permissions: u64, features: &Value, until: &Value) {
   app.gateway_json(
      Event::Ready,
      &json!({
         "user": {"id": app.me().to_string()},
         "guilds": [{
            "id": server.id().to_string(),
            "data_mode": "full",
            "properties": {"owner_id": "987654321", "features": features},
            "roles": [
               {"id": server.id().to_string(), "permissions": "1024"},
               {"id": ROLE.to_string(), "permissions": permissions.to_string()},
            ],
            "channels": [],
         }],
         "merged_members": [[{
            "user_id": app.me().to_string(),
            "roles": [ROLE.to_string()],
            "communication_disabled_until": until,
         }]],
      })
      .to_string(),
   );
}

fn joined(app: &App, permissions: u64, features: &Value) -> Server {
   let server = app.server();
   ready(app, server, permissions, features, &Value::Null);
   server
}

/// The menu row as the client knows it.
fn row(server: u64) -> u64 {
   (0..1000)
      .find(|id| phoenix_runtime::wasm_menu_asked(*id, MenuTarget::Guild, server).is_some())
      .expect("the row is there")
}

fn shown(app: &App, server: Server) -> bool {
   app.server_actions()[0].shown_on(server)
}

fn bodies(app: &App, server: Server) -> Vec<Value> {
   let path = format!("/guilds/{}", server.id());
   app.raw_requests()
      .iter()
      .filter(|request| request.url.ends_with(&path))
      .map(|request| {
         assert_eq!(request.method, "PATCH");
         serde_json::from_slice(&request.body).expect("the body is JSON")
      })
      .collect()
}

fn answers(app: &App, server: Server, status: u16) {
   app.reply(
      Api::Other {
         method: Method::Patch,
         path:   format!("/guilds/{}", server.id()),
      },
      status,
   );
}

scenario!(pauses_from_the_submenu_with_every_feature_kept, |app| {
   let server = joined(app, MANAGE_ROLES, &json!(["COMMUNITY", "NEWS"]));
   answers(app, server, 200);
   assert_eq!(app.server_actions().len(), 1);
   assert_eq!(app.server_actions()[0].label(), "Pause Invites");
   assert!(shown(app, server));

   let me = phoenix_runtime::account::current_user();
   assert!(phoenix_runtime::wasm_menu_press(
      row(server.id()),
      Some(0),
      MenuTarget::Guild,
      server.id(),
      me
   ));
   app.wait_until("the server is changed", |app| !bodies(app, server).is_empty());
   assert_eq!(bodies(app, server), [json!({
      "features": ["COMMUNITY", "NEWS", "INVITES_DISABLED"],
   })]);
   assert!(app.toasts().is_empty());
});

/// Runs `body` as each client in a process of its own, for events and cache
/// tables `scenario!` has no name for.
fn on_every_client(test: &str, body: fn(&Session)) {
   const AS: &str = "PAUSE_INVITES_AS";
   if let Some(host) = env::var(AS).ok().and_then(|host| host.parse::<Host>().ok()) {
      let paths = Paths::from_env(host).expect("the harness paths are set");
      body(&Session::start(&paths, host, "pause-invites-forever").expect("the plugin starts"));
      return;
   }
   let hosts = Paths::hosts().expect("the harness paths are set");
   assert!(!hosts.is_empty(), "SUNBIRD_EVENTS has no <host>.events");
   for host in hosts {
      let ran = Command::new(env::current_exe().expect("the test binary has a path"))
         .args([
            &format!("pause_invites_forever::{test}"),
            "--exact",
            "--nocapture",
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

fn asked(server: u64) -> bool {
   phoenix_runtime::wasm_menu_asked(row(server), MenuTarget::Guild, server)
      .expect("the plugin answers whether its row shows")
}

#[test]
fn a_partial_ready_beats_the_cache() {
   on_every_client("a_partial_ready_beats_the_cache", |session| {
      const ME: u64 = 1;
      let mark = format!("sunbird-harness-{}-", std::process::id());
      let home = std::fs::read_dir(env::temp_dir())
         .expect("the temp folder reads")
         .filter_map(Result::ok)
         .filter(|entry| entry.file_name().to_string_lossy().starts_with(&mark))
         .max_by_key(std::fs::DirEntry::file_name)
         .expect("the harness made its folder")
         .path();
      // The harness answers for its own cache, so the tables go in another.
      std::fs::remove_dir_all(home.join("store")).expect("the harness's own cache goes");
      let store = home.join("store").join("777");
      std::fs::create_dir_all(&store).expect("the cache folder is made");
      let cache = Connection::open(store.join("cache.sqlite")).expect("the cache opens");
      let put = |table: &str, key: String, value: Value| {
         cache
            .execute_batch(&format!(
               "CREATE TABLE IF NOT EXISTS {table} (k TEXT PRIMARY KEY NOT NULL, v BLOB NOT NULL) \
                WITHOUT ROWID;"
            ))
            .expect("the table is made");
         cache
            .execute(
               &format!("INSERT INTO {table} (k, v) VALUES (?1, ?2)"),
               (key, value.to_string().into_bytes()),
            )
            .expect("the row is stored");
      };
      for id in [5_u64, 6, 7] {
         let paused = if id == 6 { json!(["INVITES_DISABLED"]) } else { json!([]) };
         put("guilds", format!("{id:020}"), json!({"owner_id": "9", "features": paused}));
         put("roles", format!("{id:020}:{ROLE:020}"), json!({"permissions": "268435456"}));
         put("members", format!("{id:020}:{ME:020}"), json!({"roles": [ROLE.to_string()]}));
      }
      deliver(session, "READY", &json!({
         "user": {"id": ME.to_string()},
         "guilds": [
            {"id": "5", "data_mode": "partial", "properties": {"features": ["INVITES_DISABLED"]}},
            {"id": "6", "data_mode": "partial", "properties": {"features": []}},
            {"id": "7", "data_mode": "partial"},
         ],
      }));
      assert!(!asked(5), "the cache hid that invites are paused");
      assert!(asked(6), "the cache hid that invites are open again");
      assert!(asked(7), "a server the session says nothing new of comes from the cache");
      deliver(session, "GUILD_UPDATE", &json!({"id": "5", "features": ["NEWS"]}));
      assert!(asked(5));
   });
}

#[test]
fn follows_changes_to_the_server() {
   on_every_client("follows_changes_to_the_server", changes);
}

fn changes(session: &Session) {
   let deliver = |event: &str, data: Value| deliver(session, event, &data);
   let shown = || asked(5);
   deliver("READY", json!({"user": {"id": "1"}, "guilds": []}));
   assert!(!shown());
   deliver("GUILD_CREATE", json!({
      "id": "5",
      "properties": {"owner_id": "9", "features": ["INVITES_DISABLED"]},
      "roles": [{"id": "5", "permissions": "0"}, {"id": "7", "permissions": "268435456"}],
      "members": [{"user": {"id": "1"}, "roles": ["7"]}],
   }));
   assert!(!shown(), "invites are paused already");
   deliver("GUILD_UPDATE", json!({"id": "5", "features": ["NEWS"]}));
   assert!(shown());
   deliver("GUILD_UPDATE", json!({"id": "5", "features": ["NEWS", "INVITES_DISABLED"]}));
   assert!(!shown());
   deliver("GUILD_UPDATE", json!({"id": "5", "features": []}));

   deliver("GUILD_ROLE_UPDATE", json!({"guild_id": "5", "role": {"id": "7", "permissions": "0"}}));
   assert!(!shown());
   deliver("GUILD_ROLE_CREATE", json!({"guild_id": "5", "role": {"id": "8", "permissions": "8"}}));
   deliver("GUILD_MEMBER_UPDATE", json!({"guild_id": "5", "user": {"id": "2"}, "roles": ["8"]}));
   assert!(!shown(), "someone else got the role");
   deliver("GUILD_MEMBER_UPDATE", json!({"guild_id": "5", "user": {"id": "1"}, "roles": ["8"]}));
   assert!(shown());
   deliver("GUILD_ROLE_DELETE", json!({"guild_id": "5", "role_id": "8"}));
   assert!(!shown());

   deliver("GUILD_UPDATE", json!({"id": "5", "owner_id": "1"}));
   assert!(shown(), "the owner needs no role");
   deliver("GUILD_DELETE", json!({"id": "5", "unavailable": true}));
   assert!(shown());
   deliver("GUILD_DELETE", json!({"id": "5"}));
   assert!(!shown());
}

scenario!(needs_manage_roles, |app| {
   let none = json!([]);
   let server = joined(app, MANAGE_GUILD, &none);
   assert!(!shown(app, server));
   ready(app, server, ADMINISTRATOR, &none, &Value::Null);
   assert!(shown(app, server));
});

scenario!(a_timeout_takes_the_permission, |app| {
   let none = json!([]);
   let server = app.server();
   let later = json!("2999-01-01T00:00:00.000000+00:00");
   ready(app, server, MANAGE_ROLES, &none, &later);
   assert!(!shown(app, server));
   ready(app, server, ADMINISTRATOR, &none, &later);
   assert!(shown(app, server), "timeouts leave administrators alone");
   ready(app, server, MANAGE_ROLES, &none, &json!("2020-01-01T00:00:00+00:00"));
   assert!(shown(app, server));
});

scenario!(never_guesses_the_features, |app| {
   let server = joined(app, MANAGE_ROLES, &Value::Null);
   assert!(!shown(app, server));
   app.server_actions()[0].press(server);
   assert!(bodies(app, server).is_empty());
});

scenario!(a_refusal_stays_quiet, |app| {
   let server = joined(app, MANAGE_ROLES, &json!([]));
   answers(app, server, 403);
   app.server_actions()[0].press(server);
   assert_eq!(bodies(app, server).len(), 1);
   assert!(app.toasts().is_empty());
   assert!(shown(app, server), "the row went without the invites paused");
});
