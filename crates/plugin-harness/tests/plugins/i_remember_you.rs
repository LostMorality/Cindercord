use std::time::Duration;

use phoenix_runtime::discord;
use plugin_harness::{
   App,
   scenario,
};
use serde_json::{
   Value,
   json,
};

const SAVED: &str = r#"{"irememberyou.data":{
   "dm":{"name":"dm","id":"dm","users":{
      "101":{"id":"101","username":"ada","tag":"ada","extra":{"updatedAt":1700000000000},"iconURL":"https://cdn.discordapp.com/embed/avatars/0.png"}
   }},
   "900":{"name":"Garden","id":"900","users":{
      "102":{"id":"102","username":"bob","tag":"bob#0042","extra":{"isOwner":true,"updatedAt":1700000000000}},
      "103":{"id":"103","username":"cy","tag":"cy","extra":{"updatedAt":1700000000000}}
   }}
}}"#;

fn open(app: &App) {
   app.setting("open").press();
}

/// Has Discord answer the account's own message in `channel` with `message`.
fn posted(app: &App, channel: u64, message: &Value) {
   let url = format!("https://discord.com/api/v9/channels/{channel}/messages");
   let watched = discord::watch_response("POST", &url).expect("the plugin watches sent messages");
   let body = message.to_string().into_bytes();
   let (status, left) = discord::run_response_hooks(watched, 200, body.clone());
   assert_eq!((status, left), (200, body), "Discord gets its own answer");
   app.elapse(Duration::from_millis(100));
}

fn person(id: u64, name: &str, bot: bool) -> Value {
   json!({ "id": id.to_string(), "username": name, "discriminator": "0", "avatar": null, "bot": bot })
}

scenario!(says_when_nobody_is_remembered, |app| {
   open(app);
   let page = app.page();
   assert_eq!(page.title(), "I Remember You");
   assert_eq!(page.texts().last(), Some(&"It's empty right now"));
});

scenario!(
   lists_the_largest_group_first,
   storage = Some(SAVED),
   |app| {
      open(app);
      let page = app.page();
      assert_eq!(page.texts()[1..], [
         "Garden",
         "(900)",
         "bob#0042 (owner)",
         "102",
         "cy",
         "103",
         "dm",
         "ada",
         "101",
      ]);
      page.press_box(0);
      assert_eq!(app.copied(), ["900"]);
      assert_eq!(app.toasts(), ["Server ID copied to clipboard"]);
   }
);

scenario!(
   a_name_says_when_it_was_updated,
   storage = Some(SAVED),
   |app| {
      open(app);
      let page = app.page();
      let tips = page.tooltips();
      assert_eq!(tips.len(), 3);
      assert!(tips[0].starts_with("bob, updated at "), "{tips:?}");
   }
);

scenario!(
   finds_people_by_tag_and_username,
   storage = Some(SAVED),
   |app| {
      open(app);
      app.page().type_text(0, "0042");
      let page = app.page();
      assert_eq!(page.texts()[1..4], ["bob#0042", "102", "Garden"]);
      app.page().type_text(0, "");
      assert_eq!(app.page().texts()[1], "Garden");
   }
);

scenario!(remembers_whom_a_message_answers_and_mentions, |app| {
   let channel = app.server().channel().open().id();
   posted(
      app,
      channel,
      &json!({
         "id": "7",
         "channel_id": channel.to_string(),
         "content": "hi <@!205>, <@202> and <@204>",
         "mentions": [person(202, "dee", false), person(205, "fay", false), person(203, "eve", false), person(204, "robot", true)],
         "referenced_message": { "id": "6", "author": person(203, "eve", false) },
      }),
   );
   open(app);
   let page = app.page();
   let texts = page.texts();
   assert!(
      texts.ends_with(&["eve", "203", "fay", "205", "dee", "202"]),
      "{texts:?}"
   );
   assert!(!texts.contains(&"robot"));
});

scenario!(
   a_mention_that_reaches_nobody_is_not_remembered,
   storage = Some(SAVED),
   |app| {
      let channel = app.server().channel().open().id();
      posted(
         app,
         channel,
         &json!({ "id": "7", "channel_id": channel.to_string(), "content": "<@102>", "mentions": [] }),
      );
      open(app);
      let page = app.page();
      let bobs = page
         .texts()
         .iter()
         .filter(|text| text.starts_with("bob"))
         .count();
      assert_eq!(bobs, 1, "a mention Discord didn't take is nobody");
   }
);

scenario!(a_refused_message_remembers_nobody, |app| {
   let channel = app.server().channel().open().id();
   let url = format!("https://discord.com/api/v9/channels/{channel}/messages");
   let watched = discord::watch_response("POST", &url).expect("the plugin watches sent messages");
   let body = json!({ "content": "<@202>", "mentions": [person(202, "dee", false)] });
   discord::run_response_hooks(watched, 403, body.to_string().into_bytes());
   app.elapse(Duration::from_millis(100));
   open(app);
   assert_eq!(app.page().texts().last(), Some(&"It's empty right now"));
});
