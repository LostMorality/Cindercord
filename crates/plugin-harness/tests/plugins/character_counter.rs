use plugin_harness::{
   App,
   scenario,
};
use serde_json::{
   Value,
   json,
};

/// The overlay for a draft of `count` characters, `selected` of them selected.
fn overlay(app: &App, count: usize, selected: usize) -> Value {
   drop(app.composer_calls());
   let draft = json!({ "text": "a".repeat(count), "selection": [0, selected] });
   app.composer_event("draft-changed", &draft);
   let (op, args) = app.composer_calls().pop().expect("the counter is drawn");
   assert_eq!(op, "set-overlay");
   args
}

scenario!(counts_in_the_corner_of_the_box, |app| {
   let plain = overlay(app, 10, 0);
   assert_eq!(plain["place"], "inside");
   assert_eq!(plain["text"], "10/4000");
   assert_eq!(
      plain["parts"],
      json!([{ "text": "10/4000", "tone": "normal" }])
   );

   assert_eq!(
      overlay(app, 10, 3)["parts"],
      json!([{ "text": "3", "tone": "brand" }, { "text": "/10/4000", "tone": "normal" }])
   );
   assert_eq!(overlay(app, 0, 0), json!({ "text": null }));
});

scenario!(turns_yellow_orange_and_red_near_the_limit, |app| {
   let tone = |count| overlay(app, count, 0)["parts"][0]["tone"].clone();

   assert_eq!(tone(1999), "normal");
   assert_eq!(tone(2000), "warning");
   assert_eq!(tone(3000), "caution");
   assert_eq!(tone(3600), "danger");

   app.setting("colorEffects").switch(false);
   assert_eq!(overlay(app, 3600, 0)["parts"][0]["color"], 0xB5_BAC1);
});
