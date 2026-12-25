use plugin_harness::scenario;

scenario!(opens_its_page_from_its_settings, |app| {
   app.setting("openUpdater").press();
   let page = app.page();

   assert_eq!(page.title(), "Cordmuffin Updater");
   assert_eq!(page.buttons(), ["Check now"]);
   let texts = page.texts();
   assert_eq!(texts[0], "Update Preferences");
   let status = texts
      .iter()
      .position(|text| *text == "Updates")
      .expect("the status part");
   assert_eq!(texts[status + 1..status + 3], [
      "Hasn't checked yet. The first check runs shortly after Discord starts.",
      "Not checked yet."
   ]);
   assert!(app.toasts().is_empty());
});

scenario!(opens_again_after_a_restart, |app| {
   app.setting("openUpdater").press();
   app.restart();
   app.setting("openUpdater").press();

   assert_eq!(app.page().title(), "Cordmuffin Updater");
});
