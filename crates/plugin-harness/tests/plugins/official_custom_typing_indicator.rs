use std::time::Duration;

use phoenix_runtime::wasm;
use plugin_harness::{
   App,
   Surface,
   scenario,
};
use serde_json::json;

/// `FrecencyUserSettings` with `checkered_flag` as its only favorite.
const FAVORITE: &str = "KhAKDmNoZWNrZXJlZF9mbGFn";
/// That favorite, which is far past the emoji the picker shows by itself.
const FLAG: &str = "\u{1F3C1}";
const OTHER: u64 = 77;

/// Whether the editor on the settings page says `text`.
fn shows(app: &App, text: &str) -> bool {
   let page = app
      .settings_card(Some("editor"))
      .expect("the editor is on the settings page");
   page.texts().contains(&text)
}

fn switch(app: &App, user: u64) {
   app.accounts(user, false);
   wasm::host().expect("the host runs").account_switched(user);
   app.elapse(Duration::from_millis(300));
}

scenario!(
   liked_emoji_stay_with_their_account,
   offers = Surface::SettingsPages,
   |app| {
      assert!(!shows(app, FLAG));
      app.gateway_event(
         "USER_SETTINGS_PROTO_UPDATE",
         &json!({ "settings": { "type": 2, "proto": FAVORITE }, "partial": false }),
      );
      assert!(shows(app, FLAG));
      switch(app, OTHER);
      assert!(!shows(app, FLAG));
      // The cache has none, so they come from what was kept.
      switch(app, app.me());
      assert!(shows(app, FLAG));
   }
);

scenario!(
   the_picker_names_its_emoji_and_the_preview_moves,
   offers = Surface::SettingsPages,
   |app| {
      app.gateway_event(
         "READY",
         &json!({ "user": {
            "id": app.me().to_string(),
            "username": "me",
            "typing_indicator_style": {
               "emojis": [
                  { "unicode_emoji": FLAG },
                  { "unicode_emoji": FLAG },
                  { "unicode_emoji": FLAG },
               ],
               "animation": 2,
               "typing_suggestion": 0,
            },
         } }),
      );
      let page = app.settings_card(Some("editor")).expect("the editor is there");
      let extras = page.extras();
      assert!(
         extras
            .iter()
            .any(|extras| extras.tooltip.as_deref() == Some(":grinning:"))
      );
      let moves = extras
         .iter()
         .filter_map(|extras| extras.motion.as_ref())
         .collect::<Vec<_>>();
      assert_eq!(moves.iter().map(|moves| moves.delay_ms).collect::<Vec<_>>(), [0, 150, 300]);
      assert!(
         moves
            .iter()
            .all(|moves| moves.kind == phoenix_runtime::MotionKind::Rotate)
      );
      app.own_page(true);
      assert!(!shows(app, "Reduced Motion"));
   }
);
