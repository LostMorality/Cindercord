use phoenix_runtime::{
   Control,
   Tweak,
};
use plugin_harness::scenario;

scenario!(keeps_previews_playing, |app| {
   assert_eq!(app.tweaks(), [Tweak::NeverPausePreviews]);
});

scenario!(warns_about_the_resources_it_uses, |_app| {
   let settings = phoenix_runtime::plugins()
      .into_iter()
      .find(|plugin| plugin.name == "never-pause-previews")
      .expect("the plugin runs")
      .settings;
   let [notice] = &settings[..] else {
      panic!("{} settings, expected the notice alone", settings.len());
   };
   assert!(matches!(notice.control, Control::Notice { danger: false }));
   assert_eq!(
      notice.description.as_deref(),
      Some("This plugin will cause discord to use more resources than normal")
   );
});

scenario!(warns_in_yellow, |app| {
   app.offers(phoenix_runtime::Surface::SettingsPages);
   app.restart();

   assert_eq!(app.field_looks()["about"]["warning"], true);
});
