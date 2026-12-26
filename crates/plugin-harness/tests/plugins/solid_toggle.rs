use phoenix_runtime::{
   Surface,
   Tweak,
};
use plugin_harness::scenario;
use serde_json::json;

scenario!(the_eye_sits_beside_the_settings_cross, |app| {
   app.offers(Surface::SettingsPages);
   app.restart();
   let eye = |label: &str, icon: &str, active: bool| {
      [json!({ "id": "solid-toggle", "label": label, "icon": icon, "active": active })]
   };
   assert_eq!(app.settings_buttons(), eye("Solid backgrounds", "Eye", false));

   app.press_settings_button("solid-toggle");
   assert_eq!(app.settings_buttons(), eye("Show see-through", "EyeSlash", true));
   assert_eq!(app.tweaks(), [Tweak::SolidSurfaces]);

   app.press_settings_button("solid-toggle");
   assert_eq!(app.settings_buttons(), eye("Solid backgrounds", "Eye", false));
   assert!(app.tweaks().is_empty());

   app.turn(false);
   assert!(app.settings_buttons().is_empty());
});
