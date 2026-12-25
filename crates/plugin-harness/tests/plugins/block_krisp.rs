use phoenix_runtime::Tweak;
use plugin_harness::scenario;

scenario!(keeps_krisp_off, |app| {
   assert_eq!(app.tweaks(), [Tweak::BlockKrisp]);
   app.restart();
   assert_eq!(app.tweaks(), [Tweak::BlockKrisp]);
});
