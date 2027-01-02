use plugin_harness::{
   Api,
   App,
   Method,
   Surface,
   scenario,
};
use serde_json::{
   Value,
   json,
};

#[path = "../../../../plugins/status-presets/src/proto.rs"]
mod proto;

use proto::Custom;

/// The plugin's row in the menu where you set your status.
fn row(app: &App) -> Option<Value> {
   app.menu_rows("status", &json!({})).into_iter().next()
}

/// Presses the row, or the one `path` leads to in its submenu.
fn pick(app: &App, path: &[&str]) {
   let path: Vec<&str> = std::iter::once("custom-status")
      .chain(path.iter().copied())
      .collect();
   app.press_menu_row("status", &json!({}), &path);
}

fn press(app: &App, label: &str) {
   let page = app.page();
   let at = page
      .buttons()
      .iter()
      .position(|text| *text == label)
      .unwrap_or_else(|| panic!("no {label} among {:?}", page.buttons()));
   page.press(at);
}

/// The presets the row's submenu lists.
fn listed(app: &App) -> Vec<String> {
   let row = row(app).expect("the row");
   let presets = row["children"].as_array().expect("presets");
   presets
      .iter()
      .map(|preset| preset["label"].as_str().expect("a label").to_owned())
      .collect()
}

scenario!(the_row_opens_the_dialog, offers = Surface::Menus, |app| {
   let Some(row) = row(app) else {
      return;
   };
   assert_eq!(row["label"], "Set Custom Status");
   pick(app, &[]);
   assert_eq!(app.page().title(), "Set your status");
   assert_eq!(app.page().buttons(), ["Cancel", "Keep", "Save"]);
   assert!(app.requests().is_empty());
});

scenario!(
   keep_remembers_a_status_and_delete_forgets_it,
   offers = Surface::Menus,
   |app| {
      if row(app).is_none() {
         return;
      }
      pick(app, &[]);
      app.page().type_text(0, "at work");
      press(app, "Keep");
      assert_eq!(app.toasts(), ["Successfully Saved Status"]);
      app.page().type_text(0, "asleep");
      press(app, "Keep");
      // The same text again replaces the first.
      app.page().type_text(0, "at work");
      press(app, "Keep");
      assert_eq!(listed(app), ["at work", "asleep"]);
      app.restart();
      assert_eq!(listed(app), ["at work", "asleep"]);
      let row = row(app).expect("the row is back");
      let preset = &row["children"][0];
      assert_eq!(preset["disabled"], false);
      assert_eq!(preset["children"][0]["label"], "Delete Preset");
      let id = preset["id"].as_str().expect("an id");
      pick(app, &[id, "delete"]);
      assert_eq!(listed(app), ["asleep"]);
      assert!(app.requests().is_empty());
   }
);

scenario!(
   a_preset_shows_its_emoji_as_the_rows_icon,
   storage = Some(
      r#"{"StatusPresets":[{"emojiInfo":{"animated":false,"id":null,"name":"🦊"},"text":"out","clearAfter":null},
          {"emojiInfo":{"animated":false,"id":"42","name":"fox"},"text":"","clearAfter":"TODAY"}]}"#
   ),
   |app| {
      app.offers(Surface::Menus);
      app.restart();
      let Some(row) = row(app) else {
         return;
      };
      let presets = &row["children"];
      assert_eq!(presets[0]["label"], "out");
      assert_eq!(presets[0]["icon"], json!({ "emoji": "\u{1f98a}" }));
      assert_eq!(presets[1]["label"], ":fox:");
      assert!(
         presets[1]["icon"]
            .as_str()
            .is_some_and(|url| url.contains("/emojis/42."))
      );
   }
);

/// The one request there is before anything is written: the read of the
/// settings.
fn settings() -> Api {
   Api::Other {
      method: Method::Get,
      path:   "/users/@me/settings-proto/1".to_owned(),
   }
}

scenario!(settings_that_cannot_be_read_are_never_written, offers = Surface::Menus, |app| {
   if row(app).is_none() {
      return;
   }
   pick(app, &[]);
   app.page().type_text(0, "at work");
   press(app, "Keep");
   // Offline, then with an answer whose status part is cut short.
   pick(app, &["preset at work"]);
   assert_eq!(app.requests(), [settings()]);
   app.reply_with(settings(), 200, &json!({ "settings": "Wg4KBQ==" }));
   pick(app, &["preset at work"]);
   assert_eq!(app.requests(), [settings(), settings()]);
   assert_eq!(row(app).expect("a row")["label"], "Set Custom Status");
});

/// Settings of a theme and a do not disturb status with a custom one.
const SETTINGS: &[u8] = b"\x22\x02\x08\x01\x5a\x0e\x0a\x05\x0a\x03dnd\x12\x05\x0a\x03old";

#[test]
fn only_the_custom_status_changes() {
   let custom = Custom {
      text:       "at work".to_owned(),
      emoji_id:   42,
      emoji_name: "fox".to_owned(),
   };
   assert_eq!(
      proto::custom(SETTINGS)
         .flatten()
         .map(|custom| custom.text)
         .as_deref(),
      Some("old")
   );
   let set = proto::with_custom(SETTINGS, &custom, 7, 5).expect("the settings are whole");
   assert_eq!(proto::custom(&set), Some(Some(custom)));
   let status = b"\x0a\x07at work\x11\x2a\0\0\0\0\0\0\0\x1a\x03fox\x21\x07\0\0\0\0\0\0\0\x29\x05\0\0\0\0\0\0\0";
   let group = [
      &b"\x0a\x05\x0a\x03dnd\x12"[..],
      &[status.len() as u8],
      status,
   ]
   .concat();
   assert_eq!(set, [&[0x5A, group.len() as u8][..], &group].concat());
}

#[test]
fn an_empty_status_is_none_and_cut_settings_are_refused() {
   let cleared = proto::with_custom(SETTINGS, &Custom::default(), 0, 5).expect("it is whole");
   assert_eq!(proto::custom(&cleared), Some(None));
   assert_eq!(cleared, b"\x5a\x07\x0a\x05\x0a\x03dnd");
   let cut = &SETTINGS[..SETTINGS.len() - 1];
   assert_eq!(proto::custom(cut), None);
   assert_eq!(proto::with_custom(cut, &Custom::default(), 0, 5), None);
}

#[test]
fn base64_is_padded() {
   assert_eq!(proto::encode(b"a"), "YQ==");
   assert_eq!(proto::encode(b"ab"), "YWI=");
   assert_eq!(proto::encode(b"abc"), "YWJj");
}

scenario!(
   keep_in_discords_own_dialog_saves_what_it_holds,
   offers = Surface::Menus,
   |app| {
      app.offers(Surface::Composer);
      app.restart();
      if row(app).is_none() {
         return;
      }
      app.composer_event(
         "custom-status",
         &json!({
            "text": "at lunch",
            "emoji": { "id": "77", "name": "blob" },
            "clearAfter": 3_600_000,
         }),
      );
      app.composer_event(
         "custom-status",
         &json!({ "text": "away", "emoji": null, "clearAfter": null }),
      );
      assert_eq!(listed(app), ["at lunch", "away"]);
      assert_eq!(app.toasts(), ["Successfully Saved Status"; 2]);
      let icon = &row(app).expect("the row")["children"][0]["icon"];
      assert!(icon.to_string().contains("77"), "{icon}");
   }
);
