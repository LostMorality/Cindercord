use std::time::Duration;

use phoenix_runtime::gateway::{
   SendAction,
   observe_send,
};
use plugin_harness::{
   Surface,
   scenario,
};
use serde_json::{
   Value,
   json,
};

/// The activities of a presence update the client sends, as the plugin leaves
/// them.
fn sent() -> Value {
   let frame = json!({"op": 3, "d": {
      "status": "online", "since": 0, "afk": false, "activities": []
   }});
   match observe_send(&frame.to_string()) {
      SendAction::Pass => json!([]),
      SendAction::Replace(frame) => {
         let frame: Value = serde_json::from_str(&frame).expect("the frame is JSON");
         frame["d"]["activities"].clone()
      },
      SendAction::Drop => panic!("the presence update was dropped"),
   }
}

const TWO: &str = r#"{
   "profiles": [
      { "id": "a", "label": "Work", "appID": "1108588077900898414", "appName": "Rust" },
      { "id": "b", "appID": "1108588077900898415", "appName": "Rest" }
   ],
   "selectedProfileId": "a"
}"#;

scenario!(the_toolbox_has_only_the_switch_without_profiles, |app| {
   assert_eq!(
      app.toolbox(),
      json!([{ "id": "show", "label": "Show Custom RPC", "kind": "check", "checked": true }])
   );
   assert_eq!(app.shared("appID"), Some(json!("")));
});

scenario!(
   the_toolbox_picks_the_profile,
   storage = Some(TWO),
   |app| {
      let picked = |app: &plugin_harness::App| {
         let rows = app.toolbox()[1].clone();
         assert_eq!(rows["label"], "RPC profile");
         rows["children"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
               assert_eq!(row["kind"], "radio");
               (
                  row["label"].as_str().unwrap().to_owned(),
                  row["checked"] == true,
               )
            })
            .collect::<Vec<_>>()
      };
      let named = |work, rest| vec![("Work".to_owned(), work), ("Unnamed profile".to_owned(), rest)];
      assert_eq!(picked(app), named(true, false));
      assert_eq!(app.shared("appID"), Some(json!("1108588077900898414")));
      assert_eq!(sent()[0]["name"], "Rust");
      app.press_toolbox("profile-b");
      assert_eq!(picked(app), named(false, true));
      assert_eq!(app.shared("appID"), Some(json!("1108588077900898415")));
      assert_eq!(sent()[0]["name"], "Rest");
      app.press_toolbox("show");
      assert_eq!(app.toolbox()[0]["checked"], false);
      assert_eq!(sent(), json!([]));
      app.press_toolbox("show");
      assert_eq!(app.toolbox()[0]["checked"], true);
      assert_eq!(sent()[0]["name"], "Rest");
   }
);

scenario!(
   turning_it_off_clears_the_status_at_once,
   storage = Some(TWO),
   |app| {
      assert_eq!(sent()[0]["name"], "Rust");
      let before = app.presence_asks();
      app.turn(false);
      assert_eq!(app.presence_asks(), before + 1);
      assert_eq!(sent(), json!([]));
   }
);

scenario!(
   the_preview_counts_while_the_page_is_open,
   storage = Some(
      r#"{
         "profiles": [{
            "id": "a", "appID": "1108588077900898414", "appName": "Rust", "timestampMode": 1,
            "imageBig": "https://cdn.discordapp.com/a.png",
            "imageSmall": "https://cdn.discordapp.com/b.png"
         }],
         "selectedProfileId": "a"
      }"#
   ),
   |app| {
      app.offers(Surface::SettingsPages);
      app.restart();
      let time = || {
         app.settings_card(Some("config"))
            .expect("the profiles are on the settings page")
            .texts()
            .into_iter()
            .find(|text| text.ends_with(" elapsed"))
            .map(str::to_owned)
      };
      let before = time();
      assert!(before.is_some());
      app.elapse(Duration::from_millis(2_100));
      assert_eq!(time(), before, "nobody looks");
      app.own_page(true);
      app.elapse(Duration::from_millis(2_100));
      let later = time();
      assert_ne!(later, before);
      app.own_page(false);
      app.elapse(Duration::from_millis(2_100));
      assert_eq!(time(), later);
   }
);
