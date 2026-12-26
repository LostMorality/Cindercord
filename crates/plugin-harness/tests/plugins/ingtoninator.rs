use phoenix_runtime::MountSlot;
use plugin_harness::scenario;

scenario!(suffixes_a_word, |app| {
   assert_eq!(app.send("cat").as_deref(), Some("catington"));
   assert_eq!(app.send("CAT 12").as_deref(), Some("CATINGTON 12"));
   let sent = app.send("cat dog").expect("it is sent");
   assert!(
      ["catington dog", "cat dogington"].contains(&sent.as_str()),
      "{sent}"
   );
});

scenario!(completes_an_ending_that_started, |app| {
   for (word, whole) in [
      ("tin", "tington"),
      ("king", "kington"),
      ("WASHINGT", "WASHINGTON"),
      ("ski", "skington"),
      ("Washington", "Washington"),
   ] {
      assert_eq!(app.send(word).as_deref(), Some(whole));
   }
});

scenario!(leaves_vowels_and_links_alone, |app| {
   for text in ["i", "hello you", "123", "https://example.com/cat", "  "] {
      assert_eq!(app.send(text).as_deref(), Some(text));
   }
   assert_eq!(
      app.send("https://example.com/cat dog").as_deref(),
      Some("https://example.com/cat dogington")
   );
   assert_eq!(
      app.send("\u{fc}ber \u{1f431}").as_deref(),
      Some("\u{fc}berington \u{1f431}")
   );
});

scenario!(the_button_turns_it_off_and_on, |app| {
   let button = app.button(MountSlot::ComposerActions);
   assert_eq!(button.label(), "Ingtoninator Enabled");
   button.press();
   assert_eq!(
      app.button(MountSlot::ComposerActions).label(),
      "Ingtoninator Disabled"
   );
   assert_eq!(app.send("cat").as_deref(), Some("cat"));
   app.button(MountSlot::ComposerActions).press();
   assert_eq!(app.send("cat").as_deref(), Some("catington"));
});

scenario!(leaves_edits_of_messages_alone, |app| {
   for text in ["s/cat/dog/", "s|cat|dog"] {
      assert_eq!(app.send(text).as_deref(), Some(text));
   }
   assert_eq!(
      app.send("s/cat")
         .as_deref()
         .map(|text| text.contains("ington")),
      Some(true)
   );
});
