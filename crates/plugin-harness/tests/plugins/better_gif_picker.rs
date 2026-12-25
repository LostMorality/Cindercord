use phoenix_runtime::Tweak;
use plugin_harness::scenario;

scenario!(opens_new_pickers_in_the_favorites, |app| {
   assert_eq!(app.tweaks(), [Tweak::GifPickerFavorites]);
});
