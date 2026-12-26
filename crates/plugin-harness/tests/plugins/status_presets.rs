use plugin_harness::{
   Api,
   App,
   Method,
   UserAction,
   scenario,
};
use serde_json::json;

#[path = "../../../../plugins/status-presets/src/proto.rs"]
mod proto;

use proto::Custom;

fn row(app: &App) -> Option<UserAction<'_>> {
   app.status_actions().into_iter().next()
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

/// The kept presets the dialog lists.
fn listed(app: &App, names: &[&str]) -> Vec<String> {
   app.page()
      .texts()
      .into_iter()
      .filter(|text| names.contains(text))
      .map(str::to_owned)
      .collect()
}

scenario!(the_row_opens_the_dialog, |app| {
   let Some(row) = row(app) else {
      return;
   };
   assert_eq!(row.label(), "Set Custom Status");
   row.press(app.user());
   assert_eq!(app.page().title(), "Set your status");
   assert_eq!(app.page().buttons(), ["Cancel", "Keep", "Save"]);
   assert!(app.requests().is_empty());
});

scenario!(keep_remembers_a_status_and_delete_forgets_it, |app| {
   let Some(first) = row(app) else {
      return;
   };
   first.press(app.user());
   app.page().type_text(0, "at work");
   press(app, "Keep");
   assert_eq!(app.toasts(), ["Successfully Saved Status"]);
   app.page().type_text(0, "asleep");
   press(app, "Keep");
   // The same text again replaces the first.
   app.page().type_text(0, "at work");
   press(app, "Keep");
   let names = ["at work", "asleep"];
   assert_eq!(listed(app, &names), names);
   app.restart();
   row(app).expect("the row is back").press(app.user());
   assert_eq!(listed(app, &names), names);
   press(app, "Delete Preset");
   assert_eq!(listed(app, &names), ["asleep"]);
   assert!(app.requests().is_empty());
});

/// The one request there is before anything is written: the read of the
/// settings.
fn settings() -> Api {
   Api::Other {
      method: Method::Get,
      path:   "/users/@me/settings-proto/1".to_owned(),
   }
}

scenario!(settings_that_cannot_be_read_are_never_written, |app| {
   let Some(first) = row(app) else {
      return;
   };
   first.press(app.user());
   app.page().type_text(0, "at work");
   press(app, "Keep");
   let picked = row(app).expect("the row is back");
   // Offline, then with an answer whose status part is cut short.
   picked.press_row(0, app.user());
   assert_eq!(app.requests(), [settings()]);
   app.reply_with(settings(), 200, &json!({ "settings": "Wg4KBQ==" }));
   picked.press_row(0, app.user());
   assert_eq!(app.requests(), [settings(), settings()]);
   assert_eq!(row(app).expect("a row").label(), "Set Custom Status");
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
