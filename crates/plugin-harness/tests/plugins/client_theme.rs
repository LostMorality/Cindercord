use phoenix_runtime::{
   Look,
   Surface,
};
use plugin_harness::{
   App,
   scenario,
};

fn css(app: &App) -> String {
   let looks = app.looks();
   let [Look::ThemeCss(css)] = &looks[..] else {
      panic!("one theme is on, not {looks:?}");
   };
   css.clone()
}

scenario!(tints_each_mode_with_a_shade_its_text_reads_on, |app| {
   app.setting("color").pick("#172019");
   assert!(css(app).contains(".theme-dark { --background-secondary: #172019; }"));
   assert!(css(app).contains(".theme-light { --background-secondary: #d2dbd4; }"));

   app.setting("color").pick("#cfe8d5");
   assert!(css(app).contains(".theme-dark { --background-secondary: #233c29; }"));
   assert!(css(app).contains(".theme-light { --background-secondary: #cfe8d5; }"));
});

scenario!(keeps_the_color_after_a_restart, |app| {
   app.setting("color").pick("#172019");
   let picked = css(app);

   app.restart();

   assert_eq!(css(app), picked);
});

scenario!(offers_the_presets_of_the_original, |app| {
   app.offers(Surface::SettingsPages);
   app.restart();

   let looks = app.field_looks();
   let presets = looks["color"]["presets"].as_array().expect("presets");
   assert_eq!(presets.len(), 20);
   assert_eq!((&presets[0], &presets[19]), (&"#1E1514".into(), &"#ad94bb".into()));
});
