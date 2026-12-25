use phoenix_runtime::Tweak;
use plugin_harness::scenario;

scenario!(keeps_resource_channels_listed, |app| {
   assert_eq!(app.tweaks(), [Tweak::ShowResourceChannels]);
});
