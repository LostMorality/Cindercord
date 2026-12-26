use std::time::Duration;

use phoenix_runtime::{
   Surface,
   wasm,
};
use plugin_harness::{
   Api,
   App,
   Change,
   Channel,
   Event,
   Method,
   Server,
   scenario,
};
use rusqlite::Connection;
use serde_json::{
   Value,
   json,
};

const ROLE: u64 = 700;
const VIEW: u64 = 1 << 10;
const MANAGE: u64 = 1 << 4;
const FAILED: &str = "Could not create the category. Check your permissions and try again.";

/// The servers a session starts with: `server`, where the account's role has
/// `permissions`, with one category.
fn ready(app: &App, server: Server, place: Channel, permissions: u64, overwrites: &Value, until: &Value) {
   app.gateway_json(
      Event::Ready,
      &json!({
         "user": {"id": app.me().to_string()},
         "guilds": [{
            "id": server.id().to_string(),
            "data_mode": "full",
            "properties": {"owner_id": "987654321"},
            "roles": [
               {"id": server.id().to_string(), "permissions": VIEW.to_string()},
               {"id": ROLE.to_string(), "permissions": permissions.to_string()},
            ],
            "channels": [{
               "id": place.id().to_string(),
               "type": 4,
               "name": "Ops \"team\"",
               "permission_overwrites": overwrites,
            }],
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

fn joined(app: &App, permissions: u64, overwrites: &Value) -> (Server, Channel) {
   let server = app.server();
   let place = server.channel();
   ready(app, server, place, permissions, overwrites, &Value::Null);
   (server, place)
}

fn overwrites() -> Value {
   json!([
      {"id": "700", "type": 0, "allow": "1024", "deny": "0"},
      {"id": "55", "type": 1, "allow": "0", "deny": "9007199254740993"},
   ])
}

fn posts(server: Server) -> Api {
   Api::Other {
      method: Method::Post,
      path:   format!("/guilds/{}/channels", server.id()),
   }
}

fn bodies(app: &App) -> Vec<Value> {
   app.raw_requests()
      .iter()
      .filter(|request| request.url.ends_with("/channels"))
      .map(|request| serde_json::from_slice(&request.body).expect("the body is JSON"))
      .collect()
}

fn open(app: &App, place: Channel) {
   let rows = app.channel_actions();
   assert_eq!(rows.len(), 1);
   assert_eq!(rows[0].label(), "Duplicate Category");
   assert!(rows[0].shown_on(place), "the category has no row");
   rows[0].press(place);
}

fn shown(app: &App, place: Channel) -> bool {
   app.channel_actions()[0].shown_on(place)
}

scenario!(copies_the_category_with_its_permissions, |app| {
   let (server, place) = joined(app, MANAGE, &overwrites());
   app.reply(posts(server), 201);
   open(app, place);
   let page = app.page();
   assert_eq!(page.title(), "Create Category");
   assert_eq!(page.texts(), [
      "Category Name",
      "Copy Permissions",
      "Copy the original category's permissions to the new category. Turn this off to use the \
       server's default permissions.",
   ]);
   assert_eq!(page.buttons(), ["Cancel", "Create Category"]);
   page.press(1);
   assert_eq!(bodies(app), [json!({
      "name": "Ops \"team\"",
      "type": 4,
      "permission_overwrites": overwrites(),
   })]);
   assert_eq!(app.toasts(), ["Category created."]);
});

scenario!(leaves_permissions_out_when_turned_off, |app| {
   let (server, place) = joined(app, MANAGE, &overwrites());
   app.reply(posts(server), 201);
   open(app, place);
   app.page().type_text(0, "  New place ");
   app.page().press_box(0);
   app.page().press(1);
   assert_eq!(bodies(app), [json!({
      "name": "New place",
      "type": 4,
      "permission_overwrites": [],
   })]);
});

scenario!(needs_a_name_of_at_most_100, |app| {
   let (server, place) = joined(app, MANAGE, &json!([]));
   app.reply(posts(server), 201);
   open(app, place);
   app.page().type_text(0, "   ");
   app.page().press(1);
   assert!(bodies(app).is_empty(), "sent a category without a name");
   app.page().type_text(0, &"x".repeat(130));
   app.page().press(1);
   assert_eq!(bodies(app)[0]["name"], "x".repeat(100));
});

scenario!(a_refusal_stays_in_the_dialog, |app| {
   let (server, place) = joined(app, MANAGE, &json!([]));
   app.reply(posts(server), 403);
   open(app, place);
   app.page().press(1);
   assert_eq!(app.page().texts().last(), Some(&FAILED));
   assert!(app.toasts().is_empty());
   app.page().press(1);
   assert_eq!(bodies(app).len(), 2, "the second try sent nothing");
   let page = app.page();
   let errors = page.texts().into_iter().filter(|text| *text == FAILED).count();
   assert_eq!(errors, 1);
});

scenario!(a_deleted_category_says_so, |app| {
   let (_, place) = joined(app, MANAGE, &json!([]));
   open(app, place);
   app.change(Change::ChannelDeleted { channel: place.id() });
   app.page().press(1);
   assert_eq!(
      app.page().texts().last(),
      Some(&"The original category no longer exists.")
   );
   assert!(bodies(app).is_empty());
});

scenario!(cancel_sends_nothing, |app| {
   let (_, place) = joined(app, MANAGE, &json!([]));
   open(app, place);
   app.page().press(0);
   assert!(bodies(app).is_empty());
   assert!(app.toasts().is_empty());
});

scenario!(only_shows_on_categories_the_account_manages, |app| {
   let (server, place) = joined(app, 0, &json!([]));
   let text = server.channel();
   assert!(!shown(app, place), "shows without Manage Channels");
   assert!(!shown(app, text), "shows on a text channel");

   let mine = json!([{"id": app.me().to_string(), "type": 1, "allow": MANAGE.to_string(), "deny": "0"}]);
   ready(app, server, place, 0, &mine, &Value::Null);
   assert!(shown(app, place), "an overwrite for the account counts for nothing");
   ready(app, server, place, 0, &mine, &json!("2999-01-01T00:00:00+00:00"));
   assert!(!shown(app, place), "shows while timed out");
   ready(app, server, place, 0, &mine, &json!("2020-01-01T00:00:00+00:00"));
   assert!(shown(app, place), "an old timeout still counts");
});

scenario!(a_denied_role_hides_it_but_not_from_administrators, |app| {
   let denied = json!([{"id": "700", "type": 0, "allow": "0", "deny": MANAGE.to_string()}]);
   let (_, place) = joined(app, MANAGE, &denied);
   assert!(!shown(app, place), "shows where the role is denied");
   let (_, place) = joined(app, 1 << 3, &denied);
   assert!(shown(app, place), "hidden from an administrator");
});

scenario!(another_account_starting_changes_nothing, |app| {
   let (server, place) = joined(app, MANAGE, &json!([]));
   let start = |user: u64, permissions: u64| {
      app.gateway_json(
         Event::Ready,
         &json!({
            "user": {"id": user.to_string()},
            "guilds": [{
               "id": server.id().to_string(),
               "data_mode": "full",
               "properties": {"owner_id": "987654321"},
               "roles": [
                  {"id": server.id().to_string(), "permissions": VIEW.to_string()},
                  {"id": ROLE.to_string(), "permissions": permissions.to_string()},
               ],
               "channels": [{"id": place.id().to_string(), "type": 4, "name": "Ops"}],
            }],
         })
         .to_string(),
      );
   };
   start(app.me() + 1, 0);
   assert!(shown(app, place), "took the servers of an account in the background");
   start(app.me(), MANAGE);
   assert!(shown(app, place), "forgot the account's roles when READY left them out");
   start(app.me(), 0);
   assert!(!shown(app, place), "kept what the role could do before");
});

scenario!(odd_spaces_are_no_name, |app| {
   let (server, place) = joined(app, MANAGE, &json!([]));
   app.reply(posts(server), 201);
   open(app, place);
   app.page().type_text(0, "\u{FEFF}\u{A0}");
   app.page().press(1);
   assert!(bodies(app).is_empty(), "sent a category without a name");
   app.page().type_text(0, "\u{FEFF}New\u{A0}");
   app.page().press(1);
   assert_eq!(bodies(app)[0]["name"], "New");
});

scenario!(turning_the_switch_twice_keeps_the_permissions, |app| {
   let (server, place) = joined(app, MANAGE, &overwrites());
   app.reply(posts(server), 201);
   open(app, place);
   app.page().press_box(0);
   app.page().press_box(0);
   app.page().press(1);
   assert_eq!(bodies(app)[0]["permission_overwrites"], overwrites());
});

scenario!(an_emoji_past_the_limit_is_dropped, |app| {
   let (server, place) = joined(app, MANAGE, &json!([]));
   app.reply(posts(server), 201);
   open(app, place);
   app.page().type_text(0, &format!("{}\u{1F600}", "x".repeat(99)));
   app.page().press(1);
   assert_eq!(bodies(app)[0]["name"], "x".repeat(99));
});

scenario!(permissions_that_do_not_read_are_not_copied_as_none, |app| {
   for unread in [
      Value::Null,
      json!([{"id": "700", "type": 0, "allow": "1024"}]),
      json!([{"id": "700", "type": 0, "allow": "0", "deny": "none"}]),
   ] {
      let (server, place) = joined(app, MANAGE, &unread);
      app.reply(posts(server), 201);
      let before = bodies(app).len();
      open(app, place);
      app.page().press(1);
      assert_eq!(bodies(app).len(), before, "copied {unread} as something else");
      assert_eq!(
         app.page().texts().last(),
         Some(
            &"The original category's permissions could not be read. Try again, or turn off Copy \
              Permissions."
         )
      );
      app.page().press_box(0);
      app.page().press(1);
      assert_eq!(bodies(app)[before]["permission_overwrites"], json!([]));
   }
});

/// Brings an account to the front that owns `server`, whose category `place`
/// the cache keeps without its permissions, `stored` in their own table where
/// it has one.
fn owns_from_cache(app: &App, account: u64, server: Server, place: Channel, stored: Option<&[&str]>) {
   let mark = format!("sunbird-harness-{}-", std::process::id());
   let home = std::fs::read_dir(std::env::temp_dir())
      .expect("the temp folder reads")
      .filter_map(Result::ok)
      .filter(|entry| entry.file_name().to_string_lossy().starts_with(&mark))
      .max_by_key(std::fs::DirEntry::file_name)
      .expect("the harness made its folder")
      .path();
   let folder = home.join("store").join(account.to_string());
   std::fs::create_dir_all(&folder).expect("the cache folder is made");
   let cache = Connection::open(folder.join("cache.sqlite")).expect("the cache opens");
   let table = |name: &str| {
      cache
         .execute_batch(&format!(
            "CREATE TABLE {name} (k TEXT PRIMARY KEY NOT NULL, v BLOB NOT NULL) WITHOUT ROWID;"
         ))
         .expect("the table is made");
   };
   let put = |name: &str, key: String, value: &str| {
      cache
         .execute(&format!("INSERT INTO {name} (k, v) VALUES (?1, ?2)"), (key, value.as_bytes()))
         .expect("the row is stored");
   };
   for name in ["guilds", "roles", "members", "channels"] {
      table(name);
   }
   let (server, place) = (format!("{:020}", server.id()), place.id());
   put(
      "guilds",
      server.clone(),
      &json!({"owner_id": account.to_string()}).to_string(),
   );
   put(
      "channels",
      format!("{server}:{place:020}"),
      &json!({"type": 4, "name": "Ops"}).to_string(),
   );
   if let Some(rows) = stored {
      table("channel_overwrites");
      for row in rows {
         put("channel_overwrites", format!("{server}:{place:020}"), row);
      }
   }
   drop(cache);
   app.accounts(account, false);
   wasm::host().expect("the host runs").account_switched(account);
   app.elapse(Duration::ZERO);
}

scenario!(reads_permissions_the_cache_keeps_apart, |app| {
   let mut account = 40;
   let mut copied = |stored: Option<&[&str]>| {
      account += 1;
      let server = app.server();
      let place = server.channel();
      app.reply(posts(server), 201);
      owns_from_cache(app, account, server, place, stored);
      let before = bodies(app).len();
      open(app, place);
      app.page().press(1);
      let mut sent = bodies(app).split_off(before);
      sent.pop().map(|mut body| body["permission_overwrites"].take())
   };
   assert_eq!(copied(None), None, "copied what the cache has no table for");
   assert_eq!(copied(Some(&["packed"])), None, "copied a row that does not read");
   assert_eq!(copied(Some(&[])), Some(json!([])));
   assert_eq!(copied(Some(&[&overwrites().to_string()])), Some(overwrites()));
});

scenario!(starts_in_the_name_and_says_so_in_green, |app| {
   app.offers(Surface::Notices);
   let (server, place) = joined(app, MANAGE, &overwrites());
   app.reply(posts(server), 201);
   open(app, place);
   assert!(app.page().focuses());
   app.page().press(1);

   let told = app.notices();
   assert_eq!(told.len(), 1);
   assert_eq!(told[0].args, json!({ "text": "Category created.", "kind": "success" }));
   assert!(app.toasts().is_empty());
});
