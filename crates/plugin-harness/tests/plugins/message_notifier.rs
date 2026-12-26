use phoenix_runtime::Surface;
use plugin_harness::{
   App,
   Event,
   Message,
   scenario,
};
use serde_json::json;

fn told(app: &App, message: &Message) -> usize {
   let before = app.notices().len();
   app.gateway(Event::MessageCreate, message);
   app.notices().len() - before
}

scenario!(a_chosen_user_shows_a_notification_that_jumps, |app| {
   app.offers(Surface::Notices);
   app.restart();
   let friend = app.user();
   let dm = app.dm_with(friend).id();
   app.setting("users").text(&format!("12, {}", friend.id()));

   let id = 1_300_000_000_000_000_001;
   assert_eq!(
      told(app, &Message::new(id).by(friend.id()).in_channel(dm)),
      1
   );
   let shown = &app.notices()[0];
   assert_eq!(shown.args["title"], "someone sent a message");
   assert_eq!(shown.args["body"], "Click to jump to their dms");

   app.press_notice(shown);
   assert_eq!(app.opened(), [format!(
      "discord://-/channels/@me/{dm}/{id}"
   )]);
});

scenario!(others_and_other_kinds_of_message_show_nothing, |app| {
   app.offers(Surface::Notices);
   app.restart();
   let (friend, stranger) = (app.user(), app.user());
   let server = app.server();
   let channel = server.channel();
   let sent = |id, user| {
      Message::new(id)
         .by(user)
         .in_server(server)
         .in_channel(channel.id())
   };
   assert_eq!(told(app, &sent(10, friend.id())), 0, "nobody is chosen");

   app.setting("users").text(&friend.id().to_string());
   assert_eq!(told(app, &sent(11, stranger.id())), 0);
   app.gateway_event(
      "MESSAGE_CREATE",
      &json!({
         "id": "12",
         "type": 19,
         "channel_id": channel.id().to_string(),
         "guild_id": server.id().to_string(),
         "author": { "id": friend.id().to_string(), "username": "pal" },
         "content": "a reply",
      }),
   );
   assert!(app.notices().is_empty());

   assert_eq!(told(app, &sent(13, friend.id())), 1);
   assert_eq!(
      told(app, &sent(13, friend.id())),
      0,
      "another account got it too"
   );
   let _open = channel.open();
   assert_eq!(told(app, &sent(14, friend.id())), 0, "the channel is open");
});

scenario!(copies_for_other_accounts_may_come_later, |app| {
   app.offers(Surface::Notices);
   app.restart();
   let friend = app.user();
   let dm = app.dm_with(friend).id();
   app.setting("users").text(&friend.id().to_string());
   let sent = |id| Message::new(id).by(friend.id()).in_channel(dm);
   for (id, shown) in [(20, 1), (21, 1), (20, 0), (21, 0), (22, 1)] {
      assert_eq!(told(app, &sent(id)), shown, "message {id}");
   }
});
