use phoenix_runtime::Tweak;
use plugin_harness::scenario;

scenario!(doubles_the_sliders_until_set, |app| {
   assert_eq!(app.tweaks(), [Tweak::VolumeBoost(400)]);
   app.setting("multiplier").number(1.0);
   assert_eq!(app.tweaks(), [Tweak::VolumeBoost(200)]);
   app.setting("multiplier").number(4.5);
   assert_eq!(app.tweaks(), [Tweak::VolumeBoost(900)]);
});

scenario!(stays_between_one_and_five_times, |app| {
   app.setting("multiplier").number(9.0);
   assert_eq!(app.tweaks(), [Tweak::VolumeBoost(1000)]);
   app.setting("multiplier").number(0.0);
   assert_eq!(app.tweaks(), [Tweak::VolumeBoost(200)]);
});

scenario!(keeps_the_multiplier_and_lets_go_when_off, |app| {
   app.setting("multiplier").number(3.0);
   app.turn(false);
   assert!(app.tweaks().is_empty(), "the sliders stayed raised");
   app.turn(true);
   assert_eq!(app.tweaks(), [Tweak::VolumeBoost(600)]);
});
