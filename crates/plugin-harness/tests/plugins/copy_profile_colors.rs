use std::time::Duration;

use phoenix_runtime::discord;
use plugin_harness::{
   Api,
   App,
   Read,
   Server,
   User,
   scenario,
};
use serde_json::{
   Value,
   json,
};

const USER_ROW: usize = 0;
const SERVER_ROW: usize = 1;
const NOTHING: &str = "No profile colors found!";
const COPIED: &str = "Profile colors copied to clipboard!";

fn opened(app: &App, user: User, profile: &Value) {
   let left: Value = app.reads(Read::Profile { user: user.id() }, profile);
   assert_eq!(&left, profile);
}

fn press(app: &App, row: usize, user: User) {
   app.user_actions()[row].press(user);
}

fn server_profile(server: Server, colors: &Value) -> Value {
   json!({
      "user_profile": { "theme_colors": [1, 2] },
      "guild_member_profile": { "guild_id": server.id().to_string(), "theme_colors": colors },
   })
}

fn reads(app: &App, user: User) -> usize {
   let read = Api::Profile { user: user.id() };
   app.requests().iter().filter(|sent| **sent == read).count()
}

scenario!(names_its_rows, |app| {
   let rows = app.user_actions();
   let labels = rows.iter().map(|row| row.label()).collect::<Vec<_>>();
   assert_eq!(labels, [
      "Copy Profile Colors",
      "Copy Server Profile Colors"
   ]);
});

scenario!(copies_the_colors_of_an_opened_profile, |app| {
   let user = app.user();
   opened(
      app,
      user,
      &json!({ "user_profile": { "theme_colors": [0x00_00ff, 0xAB_CDEF, 3] } }),
   );
   press(app, USER_ROW, user);

   assert_eq!(app.copied(), [
      "Primary-color #0000ff, Secondary-Color #abcdef"
   ]);
   assert_eq!(app.toasts(), [COPIED]);
   assert_eq!(reads(app, user), 0);
});

scenario!(copies_the_latest_colors, |app| {
   let user = app.user();
   for colors in [[1, 2], [3, 4]] {
      opened(
         app,
         user,
         &json!({ "user_profile": { "theme_colors": colors } }),
      );
   }
   press(app, USER_ROW, user);

   assert_eq!(app.copied(), [
      "Primary-color #000003, Secondary-Color #000004"
   ]);
});

scenario!(says_when_a_profile_has_no_pair_of_colors, |app| {
   for colors in [json!(null), json!([]), json!([5])] {
      let user = app.user();
      opened(
         app,
         user,
         &json!({ "user_profile": { "theme_colors": colors } }),
      );
      press(app, USER_ROW, user);
   }

   assert!(app.copied().is_empty());
   assert_eq!(app.toasts(), [NOTHING; 3]);
});

scenario!(reads_a_profile_that_was_never_opened, |app| {
   let user = app.user();
   app.reply_with(
      Api::Profile { user: user.id() },
      200,
      &json!({ "user_profile": { "theme_colors": [0x11_2233, 0x44_5566] } }),
   );
   press(app, USER_ROW, user);
   press(app, USER_ROW, user);

   assert_eq!(
      app.copied(),
      ["Primary-color #112233, Secondary-Color #445566"; 2]
   );
   assert_eq!(reads(app, user), 1);
});

scenario!(says_so_when_discord_refuses_the_profile, |app| {
   let user = app.user();
   app.reply(Api::Profile { user: user.id() }, 403);
   press(app, USER_ROW, user);

   assert!(app.copied().is_empty());
   assert_eq!(app.toasts(), [NOTHING]);
});

scenario!(offers_server_colors_only_in_that_server, |app| {
   let user = app.user();
   let server = app.server();
   let _here = server.channel().open();
   let shown = || app.user_actions()[SERVER_ROW].shown_on(user);
   assert!(app.user_actions()[USER_ROW].shown_on(user));
   assert!(!shown());

   opened(
      app,
      user,
      &server_profile(server, &json!([0xFF_0000, 0x00_FF00])),
   );
   assert!(shown());
   assert!(!app.user_actions()[SERVER_ROW].shown_on(app.user()));
   press(app, SERVER_ROW, user);
   press(app, USER_ROW, user);
   assert_eq!(app.copied(), [
      "Primary-color #ff0000, Secondary-Color #00ff00",
      "Primary-color #000001, Secondary-Color #000002",
   ]);

   let _there = app.server().channel().open();
   assert!(!shown());
   let _dm = app.dm().open();
   assert!(!shown());
});

scenario!(hides_the_server_row_without_server_colors, |app| {
   let user = app.user();
   let server = app.server();
   let _here = server.channel().open();
   for colors in [json!(null), json!([7])] {
      opened(app, user, &server_profile(server, &colors));
      assert!(!app.user_actions()[SERVER_ROW].shown_on(user));
   }
});

/// Has Discord answer the client's save of the user's own profile at `path`.
fn saves(app: &App, path: &str, status: i32, answer: &Value) {
   let url = format!("https://discord.com/api/v9{path}");
   let watched = discord::watch_response("PATCH", &url).expect("the plugin watches the save");
   let sent = answer.to_string().into_bytes();
   let left = discord::run_response_hooks(watched, status, sent.clone());
   assert_eq!(left, (status, sent));
   app.elapse(Duration::ZERO);
}

scenario!(follows_the_users_own_saved_profiles, |app| {
   let me = app.user();
   app.accounts(me.id(), false);
   let own = json!({ "user_profile": { "theme_colors": [1, 2] } });
   let left: Value = app.reads(Read::Profile { user: me.id() }, &own);
   assert_eq!(left, own);
   let server = app.server();
   let _here = server.channel().open();
   let copy = |row: usize| {
      app.user_actions()[row].press(me);
      app.copied().last().cloned()
   };

   saves(app, "/users/@me/profile", 200, &json!({ "bio": "hi" }));
   saves(
      app,
      "/users/@me/profile",
      400,
      &json!({ "theme_colors": [8, 9] }),
   );
   assert_eq!(
      copy(USER_ROW).as_deref(),
      Some("Primary-color #000001, Secondary-Color #000002")
   );

   saves(
      app,
      "/users/@me/profile",
      200,
      &json!({ "theme_colors": [3, 4] }),
   );
   assert_eq!(
      copy(USER_ROW).as_deref(),
      Some("Primary-color #000003, Secondary-Color #000004")
   );

   let path = format!("/guilds/{}/profile/@me", server.id());
   saves(app, &path, 200, &json!({ "theme_colors": [5, 6] }));
   assert_eq!(
      copy(SERVER_ROW).as_deref(),
      Some("Primary-color #000005, Secondary-Color #000006")
   );
   assert_eq!(
      copy(USER_ROW).as_deref(),
      Some("Primary-color #000003, Secondary-Color #000004")
   );
});

scenario!(has_its_rows_in_the_profiles_more_menu, |app| {
   let user = app.user();
   let server = app.server();
   let _here = server.channel().open();
   let labels = || {
      app.profile_rows(user)
         .into_iter()
         .map(|(_, label)| label)
         .collect::<Vec<_>>()
   };
   assert_eq!(labels(), ["Copy Profile Colors"]);
   opened(
      app,
      user,
      &server_profile(server, &json!([0xFF_0000, 0x00_FF00])),
   );
   assert_eq!(labels(), ["Copy Profile Colors", "Copy Server Profile Colors"]);
   for (id, _) in app.profile_rows(user) {
      app.press_profile_row(&id, user);
   }
   assert_eq!(app.copied(), [
      "Primary-color #000001, Secondary-Color #000002",
      "Primary-color #ff0000, Secondary-Color #00ff00",
   ]);
   assert_eq!(app.toasts(), [COPIED; 2]);
   let _ = app.press_badge("CopyProfileColors", user);
   assert_eq!(app.copied().len(), 2, "a badge is no row");
});
