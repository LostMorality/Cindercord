use plugin_harness::{
   Api,
   Message,
   scenario,
};

const DEFAULT_ID: &str = "1026532993923293184";

fn husk(message: u64, channel: u64, emoji: &str) -> Api {
   Api::React {
      channel,
      message,
      emoji: emoji.to_owned(),
      burst: false,
   }
}

scenario!(reacts_with_the_emoji_in_settings, |app| {
   let server = app.server();
   let channel = server.channel();
   let request = husk(500, channel.id(), &format!("husk:{DEFAULT_ID}"));
   app.reply(request.clone(), 204);
   app.action_labeled("Husk")
      .press(&Message::new(500).in_server(server).in_channel(channel.id()));
   assert_eq!(app.requests(), [request]);
});

scenario!(uses_a_changed_emoji, |app| {
   app.setting("findInServer").switch(false);
   app.setting("emojiName").text("wave");
   app.setting("emojiID").text("42");
   let dm = app.dm();
   let request = husk(500, dm.id(), "wave:42");
   app.reply(request.clone(), 204);
   app.action_labeled("Husk")
      .press(&Message::new(500).in_channel(dm.id()));
   assert_eq!(app.requests(), [request]);
});

scenario!(a_refused_reaction_is_tried_once_and_says_nothing, |app| {
   let dm = app.dm();
   let request = husk(500, dm.id(), &format!("husk:{DEFAULT_ID}"));
   app.reply(request.clone(), 403);
   app.action_labeled("Husk")
      .press(&Message::new(500).in_channel(dm.id()));
   assert_eq!(app.requests(), [request]);
   assert!(app.toasts().is_empty());
});

scenario!(finds_the_servers_own_emoji, |app| {
   let server = app.server();
   let channel = server.channel();
   app.keeps_expressions(
      server.id(),
      &serde_json::json!([{ "id": "77", "name": "husk", "animated": false }]),
      &serde_json::json!([]),
   );
   let request = husk(500, channel.id(), "husk:77");
   app.reply(request.clone(), 204);
   app.action_labeled("Husk")
      .press(&Message::new(500).in_server(server).in_channel(channel.id()));
   assert_eq!(app.requests(), [request]);
});
