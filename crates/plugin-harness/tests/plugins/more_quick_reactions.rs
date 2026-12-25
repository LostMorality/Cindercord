use phoenix_runtime::Tweak;
use plugin_harness::scenario;

scenario!(shows_five_until_set_and_no_more_than_fit, |app| {
   // The menu shows two rows of four until set.
   assert_eq!(app.tweaks(), [
      Tweak::MenuQuickReactions(8),
      Tweak::QuickReactions(5)
   ]);

   app.setting("reactionCount").number(8.0);
   app.setting("columns").number(5.0);
   assert_eq!(app.tweaks(), [
      Tweak::MenuQuickReactions(10),
      Tweak::QuickReactions(8)
   ]);

   app.setting("reactionCount").number(99.0);
   app.setting("rows").number(16.0);
   assert_eq!(app.tweaks(), [
      Tweak::MenuQuickReactions(42),
      Tweak::QuickReactions(20)
   ]);
});
