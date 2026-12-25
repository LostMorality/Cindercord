use phoenix_runtime::{
   Chosen,
   Tweak,
};
use plugin_harness::scenario;

scenario!(waits_ten_minutes_and_never_less_than_discord, |app| {
   assert_eq!(app.tweaks(), [Tweak::IdleTimeout(10)]);

   app.setting("idleTimeout").number(0.0);
   assert_eq!(app.tweaks(), [Tweak::IdleTimeout(0)]);

   app.setting("idleTimeout").number(0.25);
   assert_eq!(app.tweaks(), [Tweak::IdleTimeout(10)]);

   app.setting("idleTimeout").number(4.0);
   assert_eq!(app.tweaks(), [Tweak::IdleTimeout(10)]);

   app.setting("idleTimeout").number(-3.0);
   assert_eq!(app.tweaks(), [Tweak::IdleTimeout(0)]);

   app.setting("idleTimeout").number(45.4);
   assert_eq!(app.tweaks(), [Tweak::IdleTimeout(45)]);

   // The original's slider ends at an hour.
   app.setting("idleTimeout").number(90.4);
   assert_eq!(app.tweaks(), [Tweak::IdleTimeout(60)]);
});

scenario!(
   takes_over_the_minutes_of_the_setting_before,
   storage = None,
   settings = &[("minutes", Chosen::Number(45.0))],
   |app| {
      assert_eq!(app.tweaks(), [Tweak::IdleTimeout(45)]);

      app.setting("idleTimeout").number(20.0);
      app.restart();
      assert_eq!(app.tweaks(), [Tweak::IdleTimeout(20)]);
   }
);
