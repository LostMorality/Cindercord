use std::time::Duration;

use phoenix_runtime::{
   MountSlot,
   Surface,
};
use plugin_harness::{
   Host,
   Routine,
   scenario,
};
use serde_json::json;

scenario!(keeps_typing_from_discord, |app| {
   assert!(!app.reports(Routine::Typing));
});

scenario!(shows_typing_again_when_switched_off, |app| {
   app.setting("enabled").switch(false);

   assert!(app.reports(Routine::Typing));
});

scenario!(stays_off_after_a_restart_once_switched_off, |app| {
   app.setting("enabled").switch(false);

   app.restart();

   assert!(app.reports(Routine::Typing));
   if !matches!(app.host(), Host::Android | Host::Ios) {
      assert_eq!(
         app.button(MountSlot::ComposerActions).label(),
         "Typing Visible (Global)"
      );
   }
});

scenario!(toggles_from_the_chat_bar_button, |app| {
   // Phones have no chat bar button.
   if matches!(app.host(), Host::Android | Host::Ios) {
      return;
   }
   let _dm = app.dm().open();
   let button = || app.button(MountSlot::ComposerActions);
   assert_eq!(button().label(), "Typing Hidden (Global)");

   button().press();
   assert_eq!(button().label(), "Typing Visible (Channel)");

   button().press();
   assert_eq!(button().label(), "Typing Hidden (Global)");
});

scenario!(stays_off_after_a_restart_once_pressed_off, |app| {
   if matches!(app.host(), Host::Android | Host::Ios) {
      return;
   }
   let _dm = app.dm().open();
   app.button(MountSlot::ComposerActions).press();

   app.restart();
   let button = || app.button(MountSlot::ComposerActions);

   assert_eq!(button().label(), "Typing Visible (Channel)");

   // The next press takes the DM back off the list it was saved on.
   button().press();
   assert_eq!(button().label(), "Typing Hidden (Global)");
});

scenario!(shows_typing_for_a_while_after_a_message, |app| {
   if matches!(app.host(), Host::Android | Host::Ios) {
      return;
   }
   let _dm = app.dm().open();
   app.setting("temporaryEnableThresholdDirectMessages")
      .number(3.0);
   app.restart();
   let button = || app.button(MountSlot::ComposerActions).label().to_owned();
   assert_eq!(button(), "Typing Hidden (Global)");

   app.send("one");
   app.elapse(Duration::from_secs(2));
   app.send("two");
   app.elapse(Duration::from_secs(2));
   assert_eq!(
      button(),
      "Typing Temporarily Visible In This Channel Due To A Recent Message"
   );

   app.elapse(Duration::from_secs(2));
   assert_eq!(button(), "Typing Hidden (Global)");
});

scenario!(the_message_box_menu_turns_the_switches, |app| {
   if matches!(app.host(), Host::Android | Host::Ios) {
      return;
   }
   app.offers(Surface::Menus);
   app.restart();
   let here = json!({});
   let row = app.menu_rows("textarea", &here).remove(0);
   assert_eq!((&row["label"], &row["before"]), (&json!("Silent Typing"), &json!("submit-button")));
   assert_eq!(row["children"][0], json!({"id": "enabled", "label": "Enabled", "checked": true}));

   app.press_menu_row("textarea", &here, &["vc-silent-typing", "enabled"]);

   assert!(app.reports(Routine::Typing));
   assert_eq!(app.menu_rows("textarea", &here)[0]["children"][0]["checked"], false);
   app.setting("chatContextMenu").switch(false);
   assert!(app.menu_rows("textarea", &here).is_empty());
});

scenario!(stays_pressed_on_once_the_button_is_hidden, |app| {
   if matches!(app.host(), Host::Android | Host::Ios) {
      return;
   }
   app.setting("chatIconLeftClickAction").pick("global");
   app.setting("enabled").switch(false);
   app.button(MountSlot::ComposerActions).press();
   assert!(!app.reports(Routine::Typing));

   app.setting("chatIcon").switch(false);

   assert!(!app.reports(Routine::Typing));
});
