use phoenix_runtime::{
   Decoration,
   HeldKeys,
   Rendered,
};
use plugin_harness::{
   App,
   Host,
   Message,
   scenario,
};
use serde_json::json;

fn translated(app: &App) -> Rendered {
   app.web(
      "https://translate.googleapis.com/translate_a/single",
      200,
      &json!({
         "src": "es",
         "sentences": [{ "trans": "hello", "orig": "hola" }],
      }),
   );
   app.action().press(&Message::new(900).saying("hola"));
   app.decorations(Decoration::MessageContentMarkup, 900)
      .pop()
      .expect("a translation")
}

scenario!(ends_a_translation_in_a_word_that_dismisses_it, |app| {
   if matches!(app.host(), Host::Android | Host::Ios) {
      return;
   }
   let drawn = translated(app);
   assert_eq!(drawn.text(), "hello (translated from Spanish - Dismiss)");
   assert!(drawn.pieces.iter().all(|piece| piece.detail.italic));
   assert_eq!(drawn.pieces[0].icons.len(), 1);

   let message = Message::new(900).saying("hola");
   assert!(!app.click_on(&message, HeldKeys::default(), Some(drawn.decorator)));
   assert!(app.click_named(&message, drawn.decorator, "dismiss"));
   assert!(
      app.decorations(Decoration::MessageContentMarkup, 900)
         .is_empty()
   );
});
