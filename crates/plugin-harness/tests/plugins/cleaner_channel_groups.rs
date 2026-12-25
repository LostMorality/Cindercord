use phoenix_runtime::Tweak;
use plugin_harness::scenario;

scenario!(empties_collapsed_categories, |app| {
   assert_eq!(app.tweaks(), [Tweak::HideCollapsedChannels]);
});
