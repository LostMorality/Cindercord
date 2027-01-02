use phoenix_runtime::{
   Chosen,
   Surface,
};
use plugin_harness::{
   App,
   Host,
   scenario,
};

const FAULT: &str = "SyntaxError: Invalid regular expression: /(/: ";

/// Rules as they were kept before the editor, one to a line.
fn lines(rules: &str) -> Chosen {
   Chosen::Text(rules.to_owned())
}

/// Opens the card `at`, which is a button where a box can't be pressed.
fn press_card(app: &App, title: &str, at: usize) {
   let page = app.page();
   match page.buttons().iter().position(|label| *label == title) {
      Some(button) => page.press(button),
      None => page.press_box(at),
   }
}

fn shows(app: &App, text: &str) -> bool {
   app.page().texts().contains(&text)
}

scenario!(
   replaces_a_literal,
   storage = None,
   settings = &[("rules", lines("brb=>be right back"))],
   |app| {
      assert_eq!(app.send("brb in 5").as_deref(), Some("be right back in 5"));
   }
);

scenario!(
   a_rehearsed_message_is_replaced_too,
   storage = None,
   settings = &[("rules", lines("brb=>be right back"))],
   |app| {
      assert_eq!(
         app.rehearse("brb in 5").as_deref(),
         Some("be right back in 5")
      );
      assert!(app.requests().is_empty());
   }
);

scenario!(
   a_regex_puts_in_new_lines,
   storage = None,
   settings = &[("rules", lines(r"/, /g=>\n"))],
   |app| {
      assert_eq!(
         app.send("one, two, three").as_deref(),
         Some("one\ntwo\nthree")
      );
   }
);

scenario!(
   other_backslashes_are_sent_as_written,
   storage = None,
   settings = &[("rules", lines(r"/shrug/=>¯\\\_(ツ)\_/¯"))],
   |app| {
      assert_eq!(app.send("shrug").as_deref(), Some(r"¯\\\_(ツ)\_/¯"));
   }
);

scenario!(
   replaces_by_regex,
   storage = None,
   settings = &[("rules", lines("/colou?r/gi=>hue"))],
   |app| {
      assert_eq!(app.send("Color and colour").as_deref(), Some("hue and hue"));
   }
);

scenario!(
   rewrites_a_link_to_another_host,
   storage = None,
   settings = &[(
      "rules",
      lines(r"/https:\/\/example\.com\/([^\s]+)/g=>https://example.org/$1")
   )],
   |app| {
      assert_eq!(
         app.send("See https://example.com/post/1").as_deref(),
         Some("See https://example.org/post/1")
      );
   }
);

scenario!(
   keeps_a_message_no_rule_matches,
   storage = None,
   settings = &[("rules", lines("brb=>be right back"))],
   |app| {
      assert_eq!(app.send("hello").as_deref(), Some("hello"));
   }
);

scenario!(
   says_which_rule_does_not_compile,
   storage = None,
   settings = &[("rules", lines("/(/=>oops\nbrb=>be right back"))],
   |app| {
      assert_eq!(app.send("brb").as_deref(), Some("be right back"));

      app.setting("editRules").press();
      // After the simple rule and the empty one behind it.
      press_card(app, "Rule 1 - /(/", 2);
      assert!(
         app.page()
            .texts()
            .iter()
            .any(|text| text.starts_with(FAULT))
      );
   }
);

scenario!(a_rule_made_in_the_editor_runs_and_is_kept, |app| {
   assert_eq!(app.send("brb").as_deref(), Some("brb"));

   app.setting("editRules").press();
   press_card(app, "Empty Rule 1", 0);
   // The tester and the search come first, then the name.
   app.page().type_text(3, "brb");
   app.page().type_text(4, "be right back");
   assert_eq!(app.send("brb in 5").as_deref(), Some("be right back in 5"));

   app.page().type_text(0, "ok brb");
   assert!(shows(app, "ok be right back"));

   app.page().type_text(6, "in 5");
   assert_eq!(app.send("brb in 5").as_deref(), Some("brb in 5"));
   assert_eq!(app.send("brb").as_deref(), Some("be right back"));

   app.restart();
   assert_eq!(app.send("brb").as_deref(), Some("be right back"));
   assert_eq!(app.send("brb in 5").as_deref(), Some("brb in 5"));
});

scenario!(a_rule_for_others_leaves_my_messages, |app| {
   app.setting("editRules").press();
   press_card(app, "Empty Rule 1", 0);
   app.page().type_text(3, "brb");
   app.page().type_text(4, "be right back");
   app.page().pick(0, "othersMessages");
   assert_eq!(app.send("brb").as_deref(), Some("brb"));

   app.page().pick(0, "allMessages");
   assert_eq!(app.send("brb").as_deref(), Some("be right back"));
});

scenario!(edits_its_rules_on_the_settings_page, |app| {
   app.offers(Surface::SettingsPages);
   app.restart();
   if matches!(app.host(), Host::Android | Host::Ios) {
      assert!(app.settings_card(Some("editRules")).is_none());
      return;
   }
   let card = app.settings_card(Some("editRules")).expect("the card");
   assert!(card.texts().contains(&"Simple Replacements"));
   assert!(card.texts().contains(&"Regex Replacements"));
   assert!(card.buttons().contains(&"Export JSON"));
});
