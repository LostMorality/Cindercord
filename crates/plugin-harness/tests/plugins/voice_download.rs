use plugin_harness::{
   Host,
   scenario,
};

scenario!(puts_its_button_on_the_player, |app| {
   let buttons = app.pins("voice-message", 900);

   if matches!(app.host(), Host::Android | Host::Ios) {
      assert!(buttons.is_empty());
      return;
   }
   assert_eq!(buttons.len(), 1);
   assert_eq!(buttons[0]["size"], 24);
   // A message the client no longer has.
   app.press_pin("voice-message", 900);
   assert_eq!(app.toasts(), ["Couldn't save the voice message"]);
});
