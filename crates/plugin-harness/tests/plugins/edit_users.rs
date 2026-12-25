use phoenix_runtime::CommandOutcome;
use plugin_harness::{
   App,
   Event,
   Message,
   Read,
   Received,
   User,
   scenario,
};

/// The name `user` shows under in a message the gateway brings.
fn shown(app: &App, user: User) -> Option<String> {
   let message = Message::new(900).by(user.id()).saying("hi");
   app.receive(Event::MessageCreate, &message)
      .expect("the message is kept")
      .author_name()
      .map(str::to_owned)
}

/// Runs `/name typed` and returns its reply.
fn reply(app: &App, name: &str, typed: &str) -> String {
   assert_eq!(app.command(name, typed), CommandOutcome::Nothing);
   app.toasts().pop().expect("the command replies")
}

/// Presses the open dialog's button named `label`.
fn press(app: &App, label: &str) {
   let page = app.page();
   let at = page
      .buttons()
      .iter()
      .position(|button| *button == label)
      .unwrap_or_else(|| panic!("no {label} button"));
   page.press(at);
}

scenario!(renames_someone_until_their_name_is_reset, |app| {
   let (user, other) = (app.user(), app.user());

   assert_eq!(
      reply(app, "editname", &format!("<@{}> Boss", user.id())),
      "You now see them as Boss"
   );
   assert_eq!(shown(app, user).as_deref(), Some("Boss"));
   assert_eq!(shown(app, other), None);

   reply(app, "resetname", &format!("<@{}>", user.id()));
   assert_eq!(shown(app, user), None);
});

scenario!(renames_the_history_a_channel_loads, |app| {
   let (user, other) = (app.user(), app.user());
   reply(app, "editname", &format!("<@{}> Boss", user.id()));

   let history: Vec<Received> = app.reads(Read::Messages { channel: 1 }, &[
      Message::new(900).by(user.id()),
      Message::new(901).by(other.id()),
   ]);

   assert_eq!(history[0].author_name(), Some("Boss"));
   assert_eq!(history[1].author_name(), None);
});

scenario!(keeps_names_across_a_restart, |app| {
   let user = app.user();
   reply(app, "editname", &format!("<@{}> Boss", user.id()));

   app.restart();

   assert_eq!(shown(app, user).as_deref(), Some("Boss"));
});

scenario!(renames_from_the_menu_on_someone, |app| {
   let user = app.user();
   // Not every client has a menu on people that plugins can add to.
   let Some(edit) = app.user_actions().pop() else {
      return;
   };
   assert_eq!(edit.label(), "Edit User");
   assert!(edit.shown_on(user));

   edit.press(user);
   app.page().type_text(0, "  Boss  ");
   press(app, "Save");
   assert_eq!(shown(app, user).as_deref(), Some("Boss"));
   assert_eq!(app.toasts(), ["User edits saved."]);

   // Reset All only clears the form, as a dismissed dialog changes nothing.
   edit.press(user);
   press(app, "Reset All");
   assert_eq!(shown(app, user).as_deref(), Some("Boss"));
   press(app, "Save");
   assert_eq!(shown(app, user), None);
});
