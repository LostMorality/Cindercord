use std::time::Duration;

use phoenix_runtime::{
   Chosen,
   Surface,
   gateway::{
      SendAction,
      observe_send,
   },
};
use plugin_harness::scenario;
use serde_json::{
   Value,
   json,
};

/// The presence update the client sends with `activities` in it, as the plugin
/// leaves it.
fn sent(activities: &Value) -> Value {
   let frame = json!({"op": 3, "d": {
      "status": "online", "since": 0, "afk": false, "activities": activities
   }});
   let frame = match observe_send(&frame.to_string()) {
      SendAction::Pass => frame,
      SendAction::Replace(frame) => serde_json::from_str(&frame).expect("the frame is JSON"),
      SendAction::Drop => panic!("the presence update was dropped"),
   };
   assert_eq!(frame["d"]["status"], "online", "the status got lost");
   frame["d"]["activities"].clone()
}

fn every() -> Value {
   json!([
      {"name": "Game", "type": 0, "application_id": "11"},
      {"name": "Other", "type": 0, "application_id": "12"},
      {"name": "Live", "type": 1},
      {"name": "Spotify", "type": 2},
      {"name": "Show", "type": 3},
      {"name": "Custom Status", "type": 4, "state": "hi"},
      {"name": "Cup", "type": 5}
   ])
}

fn names(activities: &Value) -> Vec<&str> {
   activities
      .as_array()
      .expect("activities")
      .iter()
      .filter_map(|activity| activity["name"].as_str())
      .collect()
}

scenario!(nothing_is_ignored_at_first, |_app| {
   assert_eq!(sent(&every()), every());
});

scenario!(each_switch_ignores_its_kind, |app| {
   for (key, gone) in [
      ("ignorePlaying", &["Game", "Other"][..]),
      ("ignoreStreaming", &["Live"]),
      ("ignoreListening", &["Spotify"]),
      ("ignoreWatching", &["Show"]),
      ("ignoreCompeting", &["Cup"]),
   ] {
      app.setting(key).switch(true);
      let left = sent(&every());
      let left = names(&left);
      let all = every();
      let wanted = names(&all)
         .into_iter()
         .filter(|name| !gone.contains(name))
         .collect::<Vec<_>>();
      assert_eq!(left, wanted, "{key}");
      app.setting(key).switch(false);
   }
});

scenario!(
   the_whitelist_keeps_a_listed_app,
   storage = None,
   settings = &[
      ("ignorePlaying", Chosen::Switch(true)),
      ("idsList", Chosen::Text("99,  12 ".to_owned()))
   ],
   |app| {
      assert_eq!(names(&sent(&every()))[..2], ["Other", "Live"]);
      app.setting("ignorePlaying").switch(false);
      assert_eq!(sent(&every()), every(), "a whitelist alone hides nothing");
   }
);

scenario!(
   the_blacklist_drops_a_listed_app,
   storage = None,
   settings = &[
      ("listMode", Chosen::Text("1".to_owned())),
      ("idsList", Chosen::Text("12".to_owned()))
   ],
   |_app| {
      let left = sent(&every());
      assert_eq!(names(&left)[..2], ["Game", "Live"]);
   }
);

scenario!(a_change_sends_the_presence_again_once, |app| {
   app.setting("ignorePlaying").switch(true);
   app.setting("ignoreListening").switch(true);
   app.elapse(Duration::from_secs(1));
   assert_eq!(app.presence_asks(), 1);
   let mark =
      json!([{"name": "x", "type": 3, "application_id": "5", "details": "presence-refresh"}]);
   assert_eq!(sent(&mark), json!([]), "the refresh status went out");
});

fn import(app: &plugin_harness::App) {
   app.settings_card(Some("importCustomRPC"))
      .expect("the import button")
      .press(0);
}

scenario!(
   the_custom_rpc_id_joins_the_list_once,
   storage = None,
   settings = &[("idsList", Chosen::Text("12,99 , 12".to_owned()))],
   |app| {
      app.offers(Surface::SettingsPages);
      app.restart();
      assert_eq!(
         app.settings_card(Some("importCustomRPC")).unwrap().texts(),
         ["Import the application id of the CustomRPC plugin to the filter list"]
      );
      import(app);
      assert_eq!(app.toasts(), ["CustomRPC application ID is not set."]);
      app.offer_shared("custom-rpc", "appID", false, &json!("77"));
      import(app);
      assert_eq!(app.toasts().len(), 1);
      app.setting("listMode").pick("1");
      app.setting("ignorePlaying").switch(false);
      let listed = json!([{"name": "Mine", "type": 0, "application_id": "77"}]);
      assert_eq!(sent(&listed), json!([]));
      import(app);
      assert_eq!(
         app.toasts()[1..],
         ["CustomRPC application ID is already added."]
      );
   }
);

#[track_caller]
fn row(app: &plugin_harness::App, game: &Value) -> bool {
   let rows = app.menu_rows("registered-game", game);
   assert_eq!(rows.len(), 1, "{rows:?}");
   assert_eq!(rows[0]["label"], "Enable Activity");
   rows[0]["checked"].as_bool().expect("a checkbox")
}

fn press_row(app: &plugin_harness::App, game: &Value) {
   app.press_menu_row("registered-game", game, &["ignore-activities-toggle-activity"]);
}

scenario!(a_registered_game_can_be_ignored, offers = Surface::Menus, |app| {
   let game = json!({"id": "11", "name": "Game", "exe_path": "c:/a/a.exe"});
   let own = json!({"name": "Mine", "exe_path": "c:/b/mine.exe"});
   app.see_games(json!([game, {"id": null, "name": "Mine", "exe_path": "c:/b/mine.exe"}]));
   let playing = json!([
      {"name": "Game", "type": 0, "application_id": "11"},
      {"name": "Mine", "type": 0}
   ]);
   assert!(row(app, &game) && row(app, &own));
   press_row(app, &game);
   assert!(!row(app, &game) && row(app, &own));
   assert_eq!(names(&sent(&playing)), ["Mine"]);
   press_row(app, &own);
   assert_eq!(names(&sent(&playing)), [] as [&str; 0]);

   app.restart();
   assert!(!row(app, &game), "it is kept");
   app.setting("idsList").text("11");
   assert_eq!(names(&sent(&playing)), ["Game"], "the whitelist wins");
   app.setting("idsList").text("");
   press_row(app, &game);
   press_row(app, &own);
   assert_eq!(sent(&playing), playing);

   press_row(app, &game);
   app.see_games(json!([]));
   app.restart();
   assert!(row(app, &game), "a game Discord forgot is no longer ignored");
});

scenario!(an_activity_in_the_launcher_can_be_ignored, |app| {
   const ACTIVITY: u64 = 880_218_394_199_220_334;
   let name = format!("launcher-search-activity-{ACTIVITY}");
   let eye = || {
      let pins = app.pins(&name, ACTIVITY);
      assert_eq!(pins.len(), 1, "{pins:?}");
      pins[0]["tooltip"].as_str().expect("a tooltip").to_owned()
   };
   let activity = json!([{"name": "Together", "type": 0, "application_id": ACTIVITY.to_string()}]);
   assert_eq!(eye(), "Disable Activity");
   app.press_pin(&name, ACTIVITY);
   assert_eq!(eye(), "Enable Activity");
   assert_eq!(sent(&activity), json!([]));
   app.restart();
   assert_eq!(eye(), "Enable Activity", "an activity is no registered game");
   app.press_pin(&name, ACTIVITY);
   assert_eq!(eye(), "Disable Activity");
   assert_eq!(sent(&activity), activity);
});
