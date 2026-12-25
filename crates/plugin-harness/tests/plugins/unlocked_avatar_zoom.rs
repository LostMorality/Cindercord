use phoenix_runtime::Tweak;
use plugin_harness::scenario;

scenario!(zooms_four_times_and_follows_the_slider, |app| {
   assert_eq!(app.tweaks(), [Tweak::AvatarZoom(4)]);

   app.setting("zoomMultiplier").number(16.0);
   assert_eq!(app.tweaks(), [Tweak::AvatarZoom(16)]);

   app.setting("zoomMultiplier").number(2.0);
   assert_eq!(app.tweaks(), [Tweak::AvatarZoom(2)]);
});
