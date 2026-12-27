use std::time::Duration;

use phoenix_runtime::{
   CommandOutcome,
   PageEvent,
   PageKind,
   PageNode,
   Surface,
   arguments::{
      Argument,
      Value,
   },
};
use plugin_harness::{
   App,
   scenario,
};

fn press(app: &App, label: &str) {
   let page = app.page();
   let buttons = page.buttons();
   let at = buttons
      .iter()
      .position(|button| *button == label)
      .unwrap_or_else(|| panic!("no {label} among {buttons:?}"));
   page.press(at);
}

/// Makes a tag through the dialog `/tags create` opens.
fn create(app: &App, name: &str, message: &str) {
   drop(app.command("tags", "create"));
   app.page().type_text(0, name);
   app.page().type_text(1, message);
   press(app, "Create");
}

fn picked(name: &str, value: Value) -> Argument {
   Argument {
      name: name.to_owned(),
      value,
   }
}

fn sent(text: &str) -> CommandOutcome {
   CommandOutcome::Send(text.to_owned())
}

scenario!(sends_a_tag_from_its_own_command, |app| {
   create(app, "greet", r"Hello there!\nBye");

   assert_eq!(app.command("greet", ""), sent("Hello there!\nBye"));

   app.restart();
   assert_eq!(app.command("greet", ""), sent("Hello there!\nBye"));
});

scenario!(fills_in_arguments_and_defaults, |app| {
   create(
      app,
      "greet",
      "Hello {{user}}! I am feeling {{mood = great}}.",
   );
   let user = || picked("user", Value::Text("Clyde".to_owned()));

   assert_eq!(
      app.command_with("greet", vec![user()]),
      sent("Hello Clyde! I am feeling great.")
   );
   assert_eq!(
      app.command_with("greet", vec![
         user(),
         picked("mood", Value::Text("tired".to_owned()))
      ]),
      sent("Hello Clyde! I am feeling tired.")
   );
});

scenario!(takes_a_required_argument_after_an_optional_one, |app| {
   create(app, "mix", "{{a = 1}} {{b}}");

   assert_eq!(
      app.command_with("mix", vec![picked("b", Value::Text("2".to_owned()))]),
      sent("1 2")
   );
});

scenario!(shows_an_ephemeral_response_only_to_you, |app| {
   create(app, "greet", "hello");

   assert_eq!(
      app.command_with("greet", vec![picked("ephemeral", Value::Boolean(true))]),
      CommandOutcome::Nothing
   );
   assert_eq!(app.toasts(), ["hello"]);
});

scenario!(lists_and_deletes_tags, |app| {
   drop(app.command("tags", "list"));
   create(app, "greet", &format!(r"one\ntwo{}", "x".repeat(80)));
   drop(app.command("tags", "list"));
   drop(app.command("tags", "delete greet"));
   drop(app.command("tags", "delete greet"));

   assert_eq!(app.toasts(), [
      "Woops! There are no tags yet, use `/tags create` to create one!".to_owned(),
      format!("`greet`: one two{}...", "x".repeat(64)),
      "Successfully deleted the tag **greet**!".to_owned(),
      "A Tag with the name **greet** does not exist!".to_owned(),
   ]);
});

scenario!(edits_and_renames_from_the_settings_page, |app| {
   create(app, "greet", "hello");

   app.setting("edit:greet").press();
   assert_eq!(app.page().title(), "Edit Tag");
   app.page().type_text(0, "hi");
   press(app, "Save");

   assert_eq!(app.command("hi", ""), sent("hello"));
   app.setting("delete:hi").press();
   drop(app.command("tags", "delete greet"));
   drop(app.command("tags", "delete hi"));
   assert_eq!(app.toasts(), [
      "A Tag with the name **greet** does not exist!",
      "A Tag with the name **hi** does not exist!",
   ]);
});

scenario!(warns_in_the_dialog, |app| {
   create(app, "greet", "hello");
   app.setting("createTag").press();
   let shows = |text: &str| app.page().texts().contains(&text);

   app.page().type_text(0, "greet");
   assert!(shows(
      "A tag with the name \"greet\" already exists and will be overwritten."
   ));

   app.page().type_text(1, "{{ephemeral}}");
   assert!(shows(
      "The argument name \"ephemeral\" is reserved and cannot be used."
   ));
   press(app, "Create");
   assert_eq!(app.command("greet", ""), sent("hello"));

   app.page().type_text(1, "{{who = you}}");
   assert!(shows("Detected Arguments"));
   assert!(shows("(default: you)"));
   press(app, "Create");
   assert_eq!(app.command("greet", ""), sent("you"));
});

scenario!(a_tag_gets_its_command_once_the_name_is_free, |app| {
   create(app, "greet", "one");
   create(app, "Greet", "two");
   assert_eq!(app.toasts(), ["Command 'Greet' already exists."]);
   assert_eq!(app.command("greet", ""), sent("one"));

   drop(app.command("tags", "delete greet"));

   assert_eq!(app.command("greet", ""), sent("two"));
});

scenario!(leaves_odd_braces_as_the_original_does, |app| {
   create(app, "odd", "{{=x}} {{a=}}| {{b = 1 = 2}} {{open");

   assert_eq!(app.command("odd", ""), sent("x | 1 {{open"));
});

/// The keys of the buttons under `node`, top to bottom.
fn buttons(node: &PageNode) -> Vec<u32> {
   let own = matches!(node.kind, PageKind::Button { .. }).then_some(node.key);
   own.into_iter()
      .chain(node.children.iter().flat_map(buttons))
      .collect()
}

scenario!(quick_deletes_only_take_their_own_tags, |app| {
   app.offers(Surface::SettingsPages);
   for name in ["one", "two", "three"] {
      create(app, name, name);
   }
   // An edit and a delete button for each tag.
   let (id, keys) = (1..200)
      .map(|id| 1 << 63 | id)
      .filter_map(|id| Some((id, buttons(&phoenix_runtime::wasm_page_tree(id)?))))
      .find(|(_, keys)| keys.len() == 6)
      .expect("the cards are up");

   // The dialogs keep the plugin busy, so both deletes come before either
   // redrew the cards.
   for _ in 0..5 {
      phoenix_runtime::wasm_page_event(id, PageEvent::Pressed(keys[0]));
   }
   phoenix_runtime::wasm_page_event(id, PageEvent::Pressed(keys[1]));
   phoenix_runtime::wasm_page_event(id, PageEvent::Pressed(keys[3]));
   app.elapse(Duration::ZERO);

   assert_eq!(app.command("three", ""), sent("three"));
   drop(app.command("tags", "delete one"));
   drop(app.command("tags", "delete two"));
   assert_eq!(app.toasts(), [
      "A Tag with the name **one** does not exist!",
      "A Tag with the name **two** does not exist!",
   ]);
});
