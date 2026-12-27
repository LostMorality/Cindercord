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
