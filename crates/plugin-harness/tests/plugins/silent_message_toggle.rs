use phoenix_runtime::{
   Chosen,
   MountSlot,
};
use plugin_harness::{
   App,
   Draft,
   scenario,
};

fn toggle(app: &App) {
   app.button(MountSlot::ComposerActions).press();
}

fn is_on(app: &App) -> bool {
   match app.button(MountSlot::ComposerActions).label() {
      "Disable Silent Message" => true,
      "Enable Silent Message" => false,
      label => panic!("not the toggle: {label}"),
   }
}

fn silent(app: &App, text: &str) -> bool {
   let sent = app.post(Draft::new(text)).expect("the message is sent");
   assert_eq!(sent.content(), text);
   sent.silent()
}

scenario!(sends_a_message_silently_once_toggled, |app| {
   assert!(!is_on(app));
   toggle(app);
   assert!(is_on(app));

   assert!(silent(app, "hello"));
});

scenario!(notifies_for_the_message_after_a_silent_one, |app| {
   toggle(app);
   assert!(silent(app, "hello"));

   assert!(!is_on(app));
   assert!(!silent(app, "hello"));
});

scenario!(stays_on_when_it_does_not_disable_itself, |app| {
   app.setting("autoDisable").switch(false);
   toggle(app);

   assert!(silent(app, "one"));
   assert!(silent(app, "two"));
   toggle(app);
   assert!(!silent(app, "three"));
});

scenario!(
   silences_everything_when_it_was_set_to,
   storage = None,
   settings = &[("always", Chosen::Switch(true))],
   |app| {
      assert!(is_on(app));
      assert!(silent(app, "one"));
      assert!(silent(app, "two"));

      app.restart();
      assert!(silent(app, "three"));
   }
);

scenario!(preview_does_not_consume_a_pending_silent_send, |app| {
   toggle(app);
   assert_eq!(app.rehearse("plain").as_deref(), Some("plain"));
   assert!(is_on(app));
   assert!(silent(app, "first"));
   assert_eq!(app.rehearse("second").as_deref(), Some("second"));
   assert!(!silent(app, "ordinary"));
});

scenario!(turns_off_in_another_channel_unless_kept, |app| {
   let (here, there) = (app.dm(), app.dm());
   let _ = here.open();
   toggle(app);
   let _ = there.open();
   assert!(!silent(app, "hello"));
   let _ = here.open();
   assert!(!silent(app, "hello"));

   app.setting("persistState").pick("channels");
   toggle(app);
   let _ = there.open();
   assert!(silent(app, "hello"));
});

scenario!(is_kept_over_a_restart_only_when_set_to, |app| {
   app.setting("persistState").pick("channels");
   toggle(app);
   app.restart();
   assert!(!is_on(app));

   app.setting("persistState").pick("restarts");
   toggle(app);
   app.restart();
   assert!(is_on(app));
   assert!(silent(app, "hello"));
});
