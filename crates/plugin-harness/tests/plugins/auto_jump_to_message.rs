use plugin_harness::{
   App,
   Change,
   Channel,
   Event,
   Message,
   Server,
   User,
   scenario,
};

fn message(author: User, server: Option<Server>, channel: Channel, mentions: &[u64]) -> String {
   let guild = server.map_or_else(String::new, |server| {
      format!(r#""guild_id":"{}","#, server.id())
   });
   let mentions = mentions
      .iter()
      .map(|id| format!(r#"{{"id":"{id}","username":"a"}}"#))
      .collect::<Vec<_>>()
      .join(",");
   format!(
      r#"{{"id":"900","type":0,"flags":0,{guild}"channel_id":"{}","author":{{"id":"{}","username":"b"}},"content":"hi","mention_everyone":false,"mentions":[{mentions}],"mention_roles":[]}}"#,
      channel.id(),
      author.id()
   )
}

fn arrives(app: &App, json: &str) {
   app.gateway_json(Event::MessageCreate, json);
}

/// Without a window in front known, the plugin only acts with the setting off.
fn always(app: &App) {
   app.setting("onlyWhenUnfocused").switch(false);
}

fn link(server: Option<Server>, channel: Channel) -> String {
   let server = server.map_or_else(|| "@me".to_owned(), |server| server.id().to_string());
   format!("discord://-/channels/{server}/{}", channel.id())
}

scenario!(a_dm_opens_while_another_window_is_in_front, |app| {
   let friend = app.user();
   let dm = app.dm_with(friend);
   arrives(app, &message(friend, None, dm, &[]));
   assert!(app.opened().is_empty(), "Discord is in front");
   let _game = app.front_window("game");
   arrives(app, &message(friend, None, dm, &[]));
   assert_eq!(app.opened(), [link(None, dm)]);
});

scenario!(the_setting_off_opens_with_discord_in_front, |app| {
   always(app);
   let friend = app.user();
   let dm = app.dm_with(friend);
   arrives(app, &message(friend, None, dm, &[]));
   assert_eq!(app.opened(), [link(None, dm)]);
});

scenario!(a_mention_opens_its_server_channel, |app| {
   always(app);
   let server = app.server();
   let channel = server.channel();
   let author = app.user();
   arrives(app, &message(author, Some(server), channel, &[]));
   assert!(app.opened().is_empty(), "nothing notified");
   arrives(app, &message(author, Some(server), channel, &[app.me()]));
   assert_eq!(app.opened(), [link(Some(server), channel)]);
});

scenario!(muted_channels_and_servers_stay_closed, |app| {
   always(app);
   let author = app.user();
   let server = app.server();
   let channel = server.channel().muted();
   arrives(app, &message(author, Some(server), channel, &[app.me()]));
   let server = app.server().muted();
   let channel = server.channel();
   arrives(app, &message(author, Some(server), channel, &[app.me()]));
   assert!(app.opened().is_empty());
});

scenario!(a_mention_of_everyone_opens_its_channel, |app| {
   always(app);
   let server = app.server();
   let channel = server.channel();
   let everyone = message(app.user(), Some(server), channel, &[])
      .replace(r#""mention_everyone":false"#, r#""mention_everyone":true"#);
   arrives(app, &everyone);
   assert_eq!(app.opened(), [link(Some(server), channel)]);
});

scenario!(a_message_without_its_fields_does_nothing, |app| {
   always(app);
   arrives(app, r#"{"id":"900","channel_id":"5"}"#);
   arrives(app, r#"{"id":"900","author":{"id":"7"}}"#);
   assert!(app.opened().is_empty());
});

scenario!(own_and_silent_messages_do_nothing, |app| {
   always(app);
   let friend = app.user();
   let dm = app.dm_with(friend);
   app.gateway(
      Event::MessageCreate,
      &Message::new(900).by(app.me()).in_channel(dm.id()),
   );
   app.gateway(
      Event::MessageCreate,
      &Message::new(901).by(friend.id()).in_channel(dm.id()).silent(),
   );
   assert!(app.opened().is_empty());
});

scenario!(the_open_channel_is_not_opened_again, |app| {
   always(app);
   let friend = app.user();
   let dm = app.dm_with(friend).open();
   arrives(app, &message(friend, None, dm, &[]));
   assert!(app.opened().is_empty());
});

scenario!(settings_are_read_again_after_a_new_session, |app| {
   always(app);
   let author = app.user();
   let server = app.server();
   let channel = server.channel();
   arrives(app, &message(author, Some(server), channel, &[app.me()]));
   assert_eq!(app.opened().len(), 1);
   let _muted = server.muted();
   app.change(Change::SignedIn);
   arrives(app, &message(author, Some(server), channel, &[app.me()]));
   assert_eq!(app.opened().len(), 1, "the server is muted now");
});

scenario!(what_the_cache_does_not_tell_opens_nothing, |app| {
   always(app);
   let author = app.user();
   let muted = app.server().muted();
   let closed = muted.channel();
   let server = app.server();
   let channel = server.channel();
   for table in [
      "user_guild_settings",
      "guilds",
      "relationships",
      "user_settings_proto",
   ] {
      app.unread(&[table]);
      arrives(app, &message(author, Some(muted), closed, &[app.me()]));
      arrives(app, &message(author, Some(server), channel, &[app.me()]));
      assert!(app.opened().is_empty(), "opened one without reading {table}");
   }
   app.unread(&[]);
   arrives(app, &message(author, Some(muted), closed, &[app.me()]));
   assert!(app.opened().is_empty(), "kept the settings it could not read");
   arrives(app, &message(author, Some(server), channel, &[app.me()]));
   assert_eq!(app.opened(), [link(Some(server), channel)]);
});

scenario!(settings_of_the_last_account_are_not_kept, |app| {
   always(app);
   let author = app.user();
   let server = app.server();
   let channel = server.channel();
   app.switch_on_read("guilds", app.me());
   app.gateway_json(
      Event::UserGuildSettingsUpdate,
      &format!(r#"{{"guild_id":"{}","muted":true}}"#, server.id()),
   );
   arrives(app, &message(author, Some(server), channel, &[app.me()]));
   assert_eq!(app.opened(), [link(Some(server), channel)]);
});
