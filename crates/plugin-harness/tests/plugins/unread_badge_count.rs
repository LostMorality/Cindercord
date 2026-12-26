use phoenix_runtime::{
   Decoration,
   discord,
   gateway,
};
use plugin_harness::{
   App,
   Channel,
   Event,
   Message,
   Server,
   scenario,
};

const FIRST: u64 = 900;

/// What the badge of `channel` says, none without one.
fn badge(app: &App, channel: Channel) -> Option<String> {
   app.decorations(Decoration::ChannelEnd, channel.id())
      .into_iter()
      .flat_map(|drawn| drawn.pieces)
      .map(|piece| piece.text)
      .next()
}

/// `count` messages of someone else, the first with id `from`.
fn say(app: &App, server: Server, channel: Channel, from: u64, count: u64) {
   let user = app.user().id();
   for id in from..from + count {
      app.gateway(
         Event::MessageCreate,
         &Message::new(id)
            .in_server(server)
            .in_channel(channel.id())
            .by(user),
      );
   }
}

fn ack(app: &App, channel: Channel, message: u64, by_hand: bool) {
   let id = gateway::event("MESSAGE_ACK").expect("the build has the event");
   gateway::observe(
      id,
      &format!(
         r#"{{"channel_id":"{}","message_id":"{message}","manual":{by_hand}}}"#,
         channel.id()
      ),
   );
   app.elapse(std::time::Duration::from_millis(50));
}

scenario!(counts_until_the_channel_is_read, |app| {
   let server = app.server();
   let (busy, quiet) = (server.channel(), server.channel());
   say(app, server, busy, FIRST, 3);
   assert_eq!(badge(app, busy).as_deref(), Some("3"));
   assert!(app.decorations(Decoration::ChannelEnd, busy.id())[0].detail.badge);
   assert_eq!(badge(app, quiet), None);
   // Another account in the same server hears of the message again.
   say(app, server, busy, FIRST + 2, 1);
   assert_eq!(badge(app, busy).as_deref(), Some("3"));
   ack(app, busy, FIRST + 2, false);
   assert_eq!(badge(app, busy), None);
   ack(app, busy, FIRST, true);
   assert_eq!(badge(app, busy).as_deref(), Some("2"));
});

scenario!(the_clients_own_ack_reads_the_channel, |app| {
   let server = app.server();
   let channel = server.channel();
   say(app, server, channel, FIRST, 3);
   let url = format!(
      "https://discord.com/api/v9/channels/{}/messages/{}/ack",
      channel.id(),
      FIRST + 1
   );
   for (status, left) in [(500, "3"), (200, "1")] {
      let watched = discord::watch_response("POST", &url).expect("the plugin watches it");
      drop(discord::run_response_hooks(watched, status, b"{}".to_vec()));
      app.elapse(std::time::Duration::from_millis(100));
      assert_eq!(badge(app, channel).as_deref(), Some(left));
   }
});

scenario!(my_own_message_reads_the_channel, |app| {
   let server = app.server();
   let channel = server.channel();
   say(app, server, channel, FIRST, 2);
   app.gateway(
      Event::MessageCreate,
      &Message::new(FIRST + 5)
         .in_server(server)
         .in_channel(channel.id())
         .by(app.me()),
   );
   assert_eq!(badge(app, channel), None);
});

scenario!(a_direct_message_has_no_badge, |app| {
   let friend = app.user();
   let dm = app.dm_with(friend);
   app.gateway(
      Event::MessageCreate,
      &Message::new(FIRST).in_channel(dm.id()).by(friend.id()),
   );
   assert_eq!(badge(app, dm), None);
});

scenario!(a_muted_channel_shows_only_when_asked, |app| {
   let server = app.server();
   let channel = server.channel();
   app.gateway_json(
      Event::UserGuildSettingsUpdate,
      &format!(
         r#"{{"guild_id":"{}","channel_overrides":[{{"channel_id":"{}","muted":true,"mute_config":null}}]}}"#,
         server.id(),
         channel.id()
      ),
   );
   say(app, server, channel, FIRST, 1);
   assert_eq!(badge(app, channel), None);
   app.setting("showOnMutedChannels").switch(true);
   assert_eq!(badge(app, channel).as_deref(), Some("1"));
});

scenario!(the_limit_stands_in_for_large_counts, |app| {
   let server = app.server();
   let channel = server.channel();
   say(app, server, channel, FIRST, 100);
   assert_eq!(badge(app, channel).as_deref(), Some("100"));
   app.setting("notificationCountLimit").switch(true);
   assert_eq!(badge(app, channel).as_deref(), Some("+99"));
});
