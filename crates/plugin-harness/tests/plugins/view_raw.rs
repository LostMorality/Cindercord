use plugin_harness::{
   Message,
   scenario,
};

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
