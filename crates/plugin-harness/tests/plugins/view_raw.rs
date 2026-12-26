use phoenix_runtime::Surface;
use plugin_harness::{
   Host,
   Message,
   scenario,
};
use rusqlite::Connection;
use serde_json::json;

scenario!(opens_a_page_with_the_raw_text, |app| {
   // The stand-in has no hover bar, where the plugin keeps the menu row.
   assert_eq!(app.action().label(), "View Raw");
   app.action().press(&Message::new(900).saying("**hi**"));

   let page = app.page();
   assert_eq!(page.title(), "Raw Message Data");
   let texts = page.texts();
   assert_eq!(texts[..3], ["Message Content", "**hi**", "Message Data"]);
   assert!(texts[3].contains("\"content\": \"**hi**\""), "{}", texts[3]);
   assert_eq!(page.buttons(), ["Copy Message Data", "Copy Raw Content"]);
});

scenario!(copies_the_data_and_the_text, |app| {
   app.action().press(&Message::new(900).saying("**hi**"));

   app.page().press(0);
   app.page().press(1);

   let copied = app.copied();
   let [data, text] = &copied[..] else {
      panic!("copied {copied:?}");
   };
   assert!(data.contains("\"id\": \"900\""), "{data}");
   assert_eq!(text, "**hi**");
   assert_eq!(app.toasts(), [
      "Message data copied to clipboard!",
      "Content copied to clipboard!"
   ]);
});

scenario!(offers_no_raw_text_for_a_message_without_any, |app| {
   app.action().press(&Message::new(900));

   assert_eq!(app.page().buttons(), ["Copy Message Data"]);
});

scenario!(views_from_the_menu_whatever_the_hover_button_does, |app| {
   app.setting("clickMethod").pick("Right");
   app.setting("messageContextMenu").switch(true);

   app.action().press(&Message::new(900).saying("**hi**"));

   assert_eq!(app.page().title(), "Raw Message Data");
   assert!(app.copied().is_empty());
});

scenario!(a_right_click_on_the_hover_button_copies, |app| {
   if matches!(app.host(), Host::Android | Host::Ios) {
      return;
   }
   app.offers(Surface::Composer);
   app.turn(false);
   app.turn(true);

   app.draw_message(&Message::new(900).saying("**hi**"));
   app.composer_event(
      "button-context",
      &json!({ "mouse": "right", "place": "message", "message": "900" }),
   );
   assert_eq!(app.copied(), ["**hi**"]);
   assert_eq!(app.toasts(), ["Copied to clipboard!"]);
});

scenario!(a_role_kept_apart_from_its_server_is_shown, |app| {
   const OTHER: u64 = 77;
   if matches!(app.host(), Host::Android | Host::Ios) {
      return;
   }
   app.offers(Surface::Menus);
   app.restart();
   let mark = format!("sunbird-harness-{}-", std::process::id());
   let home = std::fs::read_dir(std::env::temp_dir())
      .expect("the temp folder reads")
      .filter_map(Result::ok)
      .filter(|entry| entry.file_name().to_string_lossy().starts_with(&mark))
      .max_by_key(std::fs::DirEntry::file_name)
      .expect("the harness made its folder")
      .path();
   // Else the newest file is the one read, and both are from this moment.
   let _ = std::fs::remove_dir_all(home.join("store"));
   let folder = home.join("store").join(OTHER.to_string());
   std::fs::create_dir_all(&folder).expect("the cache folder is made");
   let cache = Connection::open(folder.join("cache.sqlite")).expect("the cache opens");
   for (table, key, value) in [
      ("guilds", format!("{:020}", 5), json!({"id": "5"})),
      (
         "roles",
         format!("{:020}:{:020}", 5, 30),
         json!({"id": "30", "name": "Mods"}),
      ),
   ] {
      cache
         .execute_batch(&format!(
            "CREATE TABLE {table} (k TEXT PRIMARY KEY NOT NULL, v BLOB NOT NULL) WITHOUT ROWID;"
         ))
         .expect("the table is made");
      cache
         .execute(
            &format!("INSERT INTO {table} (k, v) VALUES (?1, ?2)"),
            (key, value.to_string().into_bytes()),
         )
         .expect("the row is stored");
   }
   app.accounts(OTHER, false);

   let role = json!({"role_id": "30", "guild_id": "5"});
   let row = app.menu_rows("role", &role).remove(0);
   app.press_menu_row("role", &role, &[row["id"].as_str().expect("an id")]);

   let page = app.page();
   assert_eq!(page.title(), "Raw Role Data");
   assert!(page.texts().iter().any(|text| text.contains("\"Mods\"")));
});
