use phoenix_runtime::{
   Decoration,
   Look,
   Surface,
};
use plugin_harness::{
   App,
   Event,
   Message,
   scenario,
};

const BOX: &str = "message-content-900";
const WORDS: &str = r#"{"ContentWarning_words":["spider","a.b",""]}"#;

fn draw(app: &App, id: u64, text: &str) {
   app.draw_message(&Message::new(id).decorated().saying(text));
   assert!(app.decorations(Decoration::MessageMark, id).is_empty());
}

/// The rules in effect, empty without any.
fn rules(app: &App) -> String {
   match &app.looks()[..] {
      [] => String::new(),
      [Look::ElementRules(css)] => css.clone(),
      looks => panic!("one set of rules at most, not {looks:?}"),
   }
}

scenario!(
   covers_messages_with_a_word_until_the_pointer_is_on_them,
   storage = Some(WORDS),
   |app| {
      draw(app, 900, "a spider sat there");
      draw(app, 901, "a Spider sat there");
      draw(app, 902, "aXb");
      draw(app, 903, "a.b");

      let css = rules(app);
      assert!(
         css.contains("#message-content-900 { opacity: 0.998"),
         "{css}"
      );
      assert!(
         css.contains("#message-content-900:hover { opacity: 1;"),
         "{css}"
      );
      let filter = "#message-content-900::text, #message-content-900::image \
                    { filter: blur(5px) brightness(30%); }";
      assert!(css.contains(filter), "{css}");
      assert!(css.contains("#message-content-903 {"), "{css}");
      assert!(!css.contains("901") && !css.contains("902"), "{css}");
      assert!(app.pins(BOX, 900).is_empty());
   }
);

scenario!(
   a_click_shows_it_with_the_setting,
   storage = Some(WORDS),
   |app| {
      app.setting("onClick").switch(true);
      draw(app, 900, "a spider sat there");
      draw(app, 903, "a.b");
      assert!(!rules(app).contains("hover"));
      assert_eq!(app.pins(BOX, 900).len(), 1);

      app.press_pin(BOX, 900);
      assert!(rules(app).contains("#message-content-900::image { filter: blur(0px)"));
      assert!(rules(app).contains("#message-content-903::image { filter: blur(5px)"));
      assert!(app.pins(BOX, 900).is_empty());

      app.setting("onClick").switch(false);
      assert!(rules(app).contains("#message-content-900:hover"));
   }
);

scenario!(follows_edits, storage = Some(WORDS), |app| {
   draw(app, 900, "a spider sat there");
   app.gateway(Event::MessageUpdate, &Message::new(900).saying("nothing"));
   assert_eq!(rules(app), "");
   app.gateway(Event::MessageUpdate, &Message::new(900).saying("spiders"));
   assert!(rules(app).contains("900"));
});

scenario!(
   words_are_listed_on_the_settings_page,
   offers = Surface::SettingsPages,
   |app| {
      let list = || {
         app.settings_card(Some("flagged"))
            .expect("the list of words")
      };
      assert_eq!(list().texts(), ["Flagged Words"]);
      assert_eq!(list().buttons().len(), 0);
      draw(app, 900, "a spider sat there");
      assert_eq!(rules(app), "");

      list().type_text(0, "spider");
      assert_eq!(list().buttons().len(), 1);
      draw(app, 900, "a spider sat there");
      assert!(rules(app).contains("900"));

      // The box that came after it is empty and flags nothing.
      list().type_text(1, "wasp");
      assert_eq!(list().buttons().len(), 2);
      list().press(0);
      assert_eq!(list().buttons().len(), 1);
      draw(app, 900, "a spider sat there");
      draw(app, 901, "a wasp");
      assert!(!rules(app).contains("900") && rules(app).contains("901"));

      // Closed and opened again, a box has what was typed last.
      list().type_text(0, "wasps");
      assert_eq!(list().reopened_inputs(), ["wasps", ""]);
      list().type_text(0, "wasp");

      app.restart();
      assert_eq!(list().buttons().len(), 1);
      draw(app, 901, "a wasp");
      assert!(rules(app).contains("901"));
   }
);

scenario!(the_list_opens_from_a_button_without_a_place_for_it, |app| {
   app.setting("flagged").press();
   assert_eq!(app.page().texts(), ["Flagged Words"]);
   app.page().type_text(0, "spider");
   draw(app, 900, "a spider sat there");
   assert!(rules(app).contains("900"));
});
