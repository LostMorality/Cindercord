use phoenix_runtime::Decoration;
use plugin_harness::{
   App,
   Event,
   scenario,
};
use serde_json::{
   Value,
   json,
};

const PINNED: u64 = 900_000_000_000_000_001;
const OTHER: u64 = 900_000_000_000_000_002;

fn icons(app: &App, message: u64) -> Vec<Value> {
   app.pins("chat-visit-{}", message)
}

fn update(app: &App, message: u64, pinned: bool) {
   let change = json!({ "id": message.to_string(), "channel_id": "1", "pinned": pinned });
   app.gateway_json(Event::MessageUpdate, &change.to_string());
}

scenario!(marks_only_pinned_messages, |app| {
   update(app, OTHER, false);
   assert!(icons(app, OTHER).is_empty());
   update(app, PINNED, true);
   let icons_drawn = icons(app, PINNED);
   let [icon] = &icons_drawn[..] else {
      panic!("one icon: {icons_drawn:?}");
   };
   assert_eq!(icon["place"], "over");
   assert_eq!(icon["inset"], json!({ "top": 0, "right": 0 }));
   assert_eq!(icon["size"], 16);
   assert!(icons(app, OTHER).is_empty());
});

scenario!(an_unpinned_message_loses_it, |app| {
   update(app, PINNED, true);
   update(app, OTHER, true);
   assert_eq!(icons(app, OTHER).len(), 1);
   update(app, PINNED, false);
   assert!(icons(app, PINNED).is_empty());
   assert_eq!(icons(app, OTHER).len(), 1, "the other keeps it");
   update(app, OTHER, false);
   assert!(icons(app, OTHER).is_empty());
});

scenario!(an_edit_that_says_nothing_of_pins_changes_nothing, |app| {
   update(app, PINNED, true);
   let edit = json!({ "id": PINNED.to_string(), "channel_id": "1", "content": "hi" });
   app.gateway_json(Event::MessageUpdate, &edit.to_string());
   assert_eq!(icons(app, PINNED).len(), 1);
});

scenario!(draws_nothing_under_a_message, |app| {
   assert!(
      app.decorations(Decoration::MessageContent, PINNED)
         .is_empty()
   );
});
