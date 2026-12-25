use phoenix_runtime::Tweak;
use plugin_harness::scenario;

scenario!(opens_full_profiles_for_popouts, |app| {
   assert_eq!(app.tweaks(), [Tweak::AlwaysExpandProfiles]);
});
