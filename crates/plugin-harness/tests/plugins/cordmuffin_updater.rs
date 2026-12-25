use plugin_harness::scenario;

scenario!(opens_its_page_from_its_settings, |app| {
   app.setting("openUpdater").press();
   let page = app.page();

   assert_eq!(page.title(), "Cordmuffin Updater");
   assert_eq!(page.buttons(), ["Check now"]);
   assert_eq!(page.texts()[..3], ["Updates", "Not checked yet.", "Never checked"]);
   assert!(app.toasts().is_empty());
});

scenario!(opens_again_after_a_restart, |app| {
   app.setting("openUpdater").press();
   app.restart();
   app.setting("openUpdater").press();

   assert_eq!(app.page().title(), "Cordmuffin Updater");
});
