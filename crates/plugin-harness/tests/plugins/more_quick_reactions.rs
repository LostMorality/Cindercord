use phoenix_runtime::Tweak;
use plugin_harness::scenario;

scenario!(shows_five_until_set_and_no_more_than_fit, |app| {
   assert_eq!(app.tweaks(), [
      Tweak::MenuQuickReactions(5),
      Tweak::QuickReactions(5)
   ]);

   app.setting("count").number(8.0);
   assert_eq!(app.tweaks(), [
      Tweak::MenuQuickReactions(8),
      Tweak::QuickReactions(8)
   ]);

   app.setting("count").number(99.0);
   assert_eq!(app.tweaks(), [
      Tweak::MenuQuickReactions(42),
      Tweak::QuickReactions(20)
   ]);
});
