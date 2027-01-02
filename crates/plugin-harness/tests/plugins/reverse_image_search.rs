use phoenix_runtime::{
   MenuSide,
   Surface,
};
use plugin_harness::{
   Message,
   Placement,
   scenario,
};

const TINEYE: u32 = 5;
const ALL: u32 = 7;

scenario!(sits_by_discords_own_rows, |app| {
   let place = app.host().desktop().then(|| Placement {
      side: MenuSide::With,
      row:  "copy-link".to_owned(),
   });
   assert_eq!(app.action().place(), place);
});

scenario!(shows_only_on_a_message_with_an_image, |app| {
   let row = app.action();
   assert_eq!(row.label(), "Search Image");
   assert!(row.shown_on(&Message::new(900).file("cat.png")));
   assert!(!row.shown_on(&Message::new(901).file("notes.txt")));
   assert!(!row.shown_on(&Message::new(902)));
});

scenario!(opens_the_engine_picked_in_the_submenu, |app| {
   app.action()
      .press_row(TINEYE, &Message::new(900).file("cat.png"));

   assert_eq!(app.opened(), [
      "https://www.tineye.com/search?url=https%3A%2F%2Fcdn.discordapp.com%2Fattachments%2F900%2F1%2Fcat.png"
   ]);
});

scenario!(opens_every_engine_from_the_last_row, |app| {
   app.action()
      .press_row(ALL, &Message::new(900).file("cat.png"));

   let opened = app.opened();
   assert_eq!(opened.len(), 7);
   assert!(opened[0].starts_with("https://lens.google.com/"));
   assert!(opened[6].starts_with("https://imgops.com/"));
});

scenario!(asks_which_image_when_there_are_two, |app| {
   app.pick(1);

   app.action()
      .press_row(TINEYE, &Message::new(900).file("cat.png").file("dog.jpg"));

   assert_eq!(app.opened(), [
      "https://www.tineye.com/search?url=https%3A%2F%2Fcdn.discordapp.com%2Fattachments%2F900%2F2%2Fdog.jpg"
   ]);
});

scenario!(opens_nothing_when_the_picker_is_dismissed, |app| {
   app.action()
      .press_row(TINEYE, &Message::new(900).file("cat.png").file("dog.jpg"));

   assert_eq!(app.opened(), [""; 0]);
});

scenario!(searches_from_the_message_and_the_viewer, |app| {
   app.offers(Surface::Menus);
   app.restart();
   let url = "https://cdn.discordapp.com/attachments/1/2/cat.png";
   for context in [
      serde_json::json!({ "src": url, "message": {} }),
      serde_json::json!({ "src": url, "viewer": true }),
   ] {
      let rows = app.menu_rows("image", &context);
      assert_eq!(rows.len(), 1);
      assert_eq!(rows[0]["id"], "search-image");
      assert_eq!(rows[0]["children"].as_array().map(Vec::len), Some(8));
      app.press_menu_row("image", &context, &["search-image", "search-image-TinEye"]);
   }
   assert!(
      app.menu_rows("image", &serde_json::json!({ "viewer": true }))
         .is_empty()
   );
   let search = "https://www.tineye.com/search?url=https%3A%2F%2Fcdn.discordapp.com%2Fattachments%2F1%2F2%2Fcat.png";
   assert_eq!(app.opened(), [search; 2]);
});
