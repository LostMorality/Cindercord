use phoenix_runtime::{
   ButtonStyle,
   MountSlot,
   Tweak,
};
use plugin_harness::{
   App,
   scenario,
};

fn press(app: &App) {
   app.button(MountSlot::AccountActions).press();
}

/// Whether the button shows the test as running.
fn shows_on(app: &App) -> bool {
   let button = app.button(MountSlot::AccountActions);
   assert_eq!(button.label(), "Mic Test Loopback");
   button.style() != ButtonStyle::Danger
}

scenario!(the_button_starts_and_ends_the_test, |app| {
   assert!(!shows_on(app) && app.tweaks().is_empty());
   press(app);
   assert!(shows_on(app));
   assert_eq!(app.tweaks(), [Tweak::MicLoopback]);
   press(app);
   assert!(!shows_on(app) && app.tweaks().is_empty());
});

scenario!(turning_the_plugin_off_ends_the_test, |app| {
   press(app);
   app.turn(false);
   assert!(app.tweaks().is_empty(), "the test went on");
   app.turn(true);
   assert!(!shows_on(app) && app.tweaks().is_empty());
});
