use phoenix_runtime::Tweak;
use plugin_harness::scenario;

scenario!(holds_the_tweak_while_it_is_on, |app| {
   assert_eq!(app.tweaks(), [Tweak::PlainStatusIcons]);

   app.turn(false);
   assert_eq!(app.tweaks(), []);

   app.turn(true);
   assert_eq!(app.tweaks(), [Tweak::PlainStatusIcons]);
});

scenario!(holds_the_tweak_after_a_restart, |app| {
   app.restart();
   assert_eq!(app.tweaks(), [Tweak::PlainStatusIcons]);
});
