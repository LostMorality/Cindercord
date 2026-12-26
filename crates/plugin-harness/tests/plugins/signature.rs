use phoenix_runtime::{
   MountSlot,
   arguments::{
      Argument,
      Value,
   },
};
use plugin_harness::{
   Draft,
   Surface,
   scenario,
};

scenario!(signs_what_you_send, |app| {
   assert_eq!(
      app.send("hello").as_deref(),
      Some("hello\n> a chronic discord user")
   );
});

scenario!(signs_without_a_header_when_there_is_none, |app| {
   app.setting("textHeader").text("");
   app.setting("name").text("me");

   assert_eq!(app.send("hello").as_deref(), Some("hello\nme"));
});

scenario!(sends_as_typed_while_off, |app| {
   app.setting("isEnabled").switch(false);

   assert_eq!(app.send("hello").as_deref(), Some("hello"));
});

scenario!(toggles_from_the_chat_bar_button, |app| {
   let button = || app.button(MountSlot::ComposerActions);
   assert_eq!(button().label(), "Disable Signature");

   button().press();
   assert_eq!(button().label(), "Enable Signature");
   assert_eq!(app.send("hello").as_deref(), Some("hello"));

   button().press();
   assert_eq!(button().label(), "Disable Signature");
});

scenario!(the_command_flips_the_signature, |app| {
   drop(app.command("signature", ""));
   assert_eq!(app.send("hello").as_deref(), Some("hello"));

   drop(app.command("signature", ""));

   assert_eq!(app.toasts(), ["Signature disabled!", "Signature enabled!"]);
   assert_eq!(
      app.button(MountSlot::ComposerActions).label(),
      "Disable Signature"
   );
});

scenario!(the_command_takes_a_value, |app| {
   let on = |on| {
      vec![Argument {
         name:  "value".to_owned(),
         value: Value::Boolean(on),
      }]
   };

   drop(app.command_with("signature", on(true)));
   drop(app.command_with("signature", on(false)));

   assert_eq!(app.toasts(), ["Signature enabled!", "Signature disabled!"]);
   assert_eq!(app.send("hello").as_deref(), Some("hello"));
});

scenario!(leaves_a_message_without_text_alone, |app| {
   assert_eq!(app.send("").as_deref(), Some(""));
});

scenario!(signs_without_the_button, |app| {
   app.setting("showIcon").switch(false);
   assert_eq!(
      app.send("hello").as_deref(),
      Some("hello\n> a chronic discord user")
   );

   app.setting("showIcon").switch(true);
   assert_eq!(
      app.button(MountSlot::ComposerActions).label(),
      "Disable Signature"
   );
});

scenario!(signs_files_sent_without_text, |app| {
   app.offers(Surface::Composer);

   let posted = app.post(Draft::new("").attachment("a.png"));
   assert_eq!(
      posted.as_ref().map(plugin_harness::Posted::content),
      Some("\n> a chronic discord user")
   );
});
