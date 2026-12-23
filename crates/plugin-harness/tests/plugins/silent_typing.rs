use phoenix_runtime::MountSlot;
use plugin_harness::{
   Host,
   Routine,
   scenario,
};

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
         "Typing shows (all)"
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
   assert_eq!(button().label(), "Typing hidden");

   button().press();
   assert_eq!(button().label(), "Typing shows here");

   button().press();
   assert_eq!(button().label(), "Typing hidden here");
});

scenario!(stays_off_after_a_restart_once_pressed_off, |app| {
   if matches!(app.host(), Host::Android | Host::Ios) {
      return;
   }
   let _dm = app.dm().open();
   app.button(MountSlot::ComposerActions).press();

   app.restart();
   let button = || app.button(MountSlot::ComposerActions);

   // The next press takes the DM back off the list it was saved on.
   button().press();
   assert_eq!(button().label(), "Typing hidden here");
});
