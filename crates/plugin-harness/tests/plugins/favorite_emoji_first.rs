use plugin_harness::{
   App,
   Surface,
   scenario,
};
use serde_json::{
   Value,
   json,
};

const BLOB: u64 = 1_470_190_733_901_303_859;

fn start(app: &App) {
   app.offers(Surface::Menus);
   app.restart();
}

/// The labels of the rows, and of those under them, on a message.
fn labels(app: &App, target: &str, context: &Value) -> Vec<String> {
   app.menu_rows(target, context)
      .iter()
      .flat_map(|row| {
         let children = row["children"].as_array().cloned().unwrap_or_default();
         std::iter::once(row.clone()).chain(children)
      })
      .map(|row| row["label"].as_str().expect("a label").to_owned())
      .collect()
}

fn on(emoji: &Value) -> Value {
   json!({
      "message": {
         "content": format!("<:blob:{BLOB}> and \u{1F62D}"),
         "reactions": [{ "emoji": { "id": "1470190733901303860", "name": "wave" }, "count": 1 }],
      },
      "emoji": emoji,
   })
}

scenario!(the_row_is_for_the_emoji_under_the_pointer, offers = Surface::Composer, |app| {
   start(app);
   for emoji in [
      json!({ "id": BLOB.to_string() }),
      json!({ "text": "\u{1F62D}" }),
      json!({ "id": "1470190733901303860" }),
   ] {
      assert_eq!(labels(app, "message", &on(&emoji)), ["Set alias"], "{emoji}");
   }
   assert!(labels(app, "message", &on(&Value::Null)).is_empty());
   // One the client names no further leaves them all to pick from.
   assert_eq!(labels(app, "message", &on(&json!({}))).len(), 3);
   let mut older = on(&Value::Null);
   older.as_object_mut().expect("an object").remove("emoji");
   assert_eq!(labels(app, "message", &older).len(), 3);
});

scenario!(the_emoji_picker_has_the_row_too, offers = Surface::Composer, |app| {
   start(app);
   for emoji in [
      json!({ "id": BLOB.to_string(), "name": "blob", "animated": true }),
      json!({ "text": "\u{1F62D}" }),
   ] {
      assert_eq!(
         labels(app, "expression-picker", &json!({ "emoji": emoji })),
         ["Set alias"],
         "{emoji}"
      );
   }
});

scenario!(the_message_box_has_the_row_too, offers = Surface::Composer, |app| {
   start(app);
   let context = |emoji: Value| json!({ "channel_id": "7", "emoji": emoji });
   assert_eq!(
      labels(app, "textarea", &context(json!({ "text": "\u{1F62D}" }))),
      ["Set alias"]
   );
   app.hold_draft(json!({ "channel": "7", "text": format!("hi <:blob:{BLOB}>"), "editing": false }));
   assert_eq!(
      labels(app, "textarea", &context(json!({ "id": BLOB.to_string() }))),
      ["Set alias"]
   );
   assert!(labels(app, "textarea", &context(Value::Null)).is_empty());
   assert!(labels(app, "textarea", &json!({ "channel_id": "7" })).is_empty());
});
