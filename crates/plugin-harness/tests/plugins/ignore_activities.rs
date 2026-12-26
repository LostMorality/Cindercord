use std::time::Duration;

use phoenix_runtime::{
   Chosen,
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
