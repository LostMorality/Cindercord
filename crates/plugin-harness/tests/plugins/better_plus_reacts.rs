use plugin_harness::{
   Api,
   scenario,
};
use serde_json::json;

fn react(channel: u64, message: u64, emoji: &str) -> Api {
   Api::React {
      channel,
      message,
      emoji: emoji.to_owned(),
      burst: false,
   }
}

scenario!(finds_an_emoji_of_another_server, |app| {
   let server = app.server();
   let channel = server.channel();
   app.keeps_expressions(
      server.id() + 1,
      &json!([{ "id": "77", "name": "wave", "animated": false }]),
      &json!([]),
   );
   app.restart();
   channel.open();
   let latest = Api::Messages {
      channel: channel.id(),
   };
   let reaction = react(channel.id(), 500, "wave:77");
   app.reply_with(
      latest.clone(),
      200,
      &json!([{ "id": "501" }, { "id": "500" }]),
   );
   app.reply(reaction.clone(), 204);
   assert_eq!(app.send("++:wave:"), None);
   app.wait_until("the reaction", |app| app.requests().contains(&reaction));
   assert_eq!(app.requests(), [latest, reaction]);
});

scenario!(an_event_without_emojis_keeps_the_known_ones, |app| {
   let server = app.server();
   let channel = server.channel();
   channel.open();
   app.gateway_event(
      "GUILD_CREATE",
      &json!({ "id": "9001", "emojis": [{ "id": "77", "name": "wave" }] }),
   );
   app.gateway_event("GUILD_CREATE", &json!({ "id": "9001" }));
   let latest = Api::Messages {
      channel: channel.id(),
   };
   let reaction = react(channel.id(), 500, "wave:77");
   app.reply_with(latest, 200, &json!([{ "id": "501" }, { "id": "500" }]));
   app.reply(reaction.clone(), 204);
   assert_eq!(app.send("++:wave:"), None);
   app.wait_until("the reaction", |app| app.requests().contains(&reaction));
});

scenario!(other_text_goes_out_untouched, |app| {
   app.server().channel().open();
   for text in ["hello", "1 + 1", "+:wave:", "++", "++C is a language"] {
      assert_eq!(app.send(text).as_deref(), Some(text));
   }
   assert!(app.requests().is_empty());
});
