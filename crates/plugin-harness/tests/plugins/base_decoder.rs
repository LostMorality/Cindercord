use plugin_harness::{
   App,
   Message,
   scenario,
};

fn decoded(app: &App, content: &str) -> Vec<String> {
   app.action().press(&Message::new(900).saying(content));
   app.page()
      .texts()
      .into_iter()
      .skip(1)
      .map(str::to_owned)
      .collect()
}

scenario!(the_button_shows_on_every_message, |app| {
   assert_eq!(app.action().label(), "Decode Base64 (Left Click)");
   assert!(app.action().shown_on(&Message::new(900)));
});

scenario!(shows_each_decoded_text_with_a_copy_button, |app| {
   app.action().press(&Message::new(900).saying("SGVsbG8gdGhlcmU and d29ybGQh"));

   let page = app.page();
   assert_eq!(page.title(), "Decoded Base64 Content");
   assert_eq!(page.texts(), ["Decoded Content", "Hello there", "world!"]);
   assert_eq!(page.buttons(), [
      "Copy Decoded Content 1",
      "Copy Decoded Content 2"
   ]);

   page.press(1);
   assert_eq!(app.copied(), ["world!"]);
   assert_eq!(app.toasts(), ["Decoded content copied to clipboard!"]);
});

scenario!(padding_may_be_there_or_not, |app| {
   assert_eq!(decoded(app, "SGVsbG8="), ["Hello"]);
   assert_eq!(decoded(app, "SGVsbG8"), ["Hello"]);
   assert_eq!(decoded(app, "SGVsbG8hIQ=="), ["Hello!!"]);
});

scenario!(leaves_out_what_is_not_text, |app| {
   assert!(decoded(app, "/////w== abcde").is_empty());
   assert!(app.page().buttons().is_empty());
});

scenario!(keeps_one_character_for_each_byte, |app| {
   assert_eq!(decoded(app, "w6nDqcOp"), ["\u{c3}\u{a9}\u{c3}\u{a9}\u{c3}\u{a9}"]);
});

scenario!(opens_empty_without_base64, |app| {
   app.action().press(&Message::new(900).saying("hi"));

   assert_eq!(app.page().texts(), ["Decoded Content"]);
   assert!(app.page().buttons().is_empty());
});

scenario!(the_other_click_method_copies_at_once, |app| {
   app.setting("clickMethod").pick("Right");
   assert_eq!(app.action().label(), "Copy Decoded (Left Click)");

   app.action().press(&Message::new(900).saying("SGVsbG8gdGhlcmU and d29ybGQh"));

   assert_eq!(app.copied(), ["Hello there", "world!"]);
   assert_eq!(app.toasts(), ["Copied to clipboard!", "Copied to clipboard!"]);
});

scenario!(a_second_message_takes_the_dialog_over, |app| {
   assert_eq!(decoded(app, "SGVsbG8gdGhlcmU"), ["Hello there"]);
   assert_eq!(decoded(app, "d29ybGQh"), ["world!"]);

   app.page().press(0);
   assert_eq!(app.copied(), ["world!"]);
});
