use std::time::Duration;

use phoenix_runtime::{
   Decoration,
   Rendered,
   Surface,
};
use plugin_harness::{
   App,
   User,
   scenario,
};
use serde_json::{
   Value,
   json,
};

fn start(app: &App) {
   app.offers(Surface::Decorations);
   app.offers(Surface::Profile);
   app.restart();
}

/// Puts `user` in `channel` of `server`, or takes them out with none.
fn join(app: &App, server: u64, channel: Option<u64>, user: User, deaf: bool) {
   app.gateway_event(
      "VOICE_STATE_UPDATE",
      &json!({
         "user_id": user.id().to_string(),
         "guild_id": server.to_string(),
         "channel_id": channel.map(|channel| channel.to_string()),
         "session_id": "1",
         "self_mute": deaf,
         "self_deaf": deaf,
      }),
   );
}

/// Draws twice, since the first draw has the channel read.
fn drawn(app: &App, spot: Decoration, user: User) -> Vec<Rendered> {
   let _ = app.decorations(spot, user.id());
   app.decorations(spot, user.id())
}

fn tooltip(drawn: &[Rendered]) -> String {
   drawn[0].pieces[0]
      .detail
      .tooltip
      .clone()
      .expect("a tooltip")
}

scenario!(people_in_voice_have_an_icon, |app| {
   start(app);
   let (server, user) = (app.server(), app.user());
   user.display_name("Pal");
   let channel = server.channel().id();
   for spot in [Decoration::MemberName, Decoration::AuthorName] {
      assert!(drawn(app, spot, user).is_empty());
   }
   join(app, server.id(), Some(channel), user, false);
   let speaker = drawn(app, Decoration::MemberName, user);
   assert_eq!(tooltip(&speaker), "In Voice Chat\nPal");
   assert_eq!(drawn(app, Decoration::AuthorName, user).len(), 1);

   join(app, server.id(), Some(channel), user, true);
   let deaf = drawn(app, Decoration::MemberName, user);
   assert_ne!(speaker[0].pieces[0].icons, deaf[0].pieces[0].icons);

   let header = drawn(app, Decoration::AuthorName, user);
   let piece = &header[0].pieces[0];
   assert_eq!(piece.detail.color.as_deref(), Some("interactive-icon-default"));
   assert_eq!((piece.color, piece.icons[0].color), (None, None));
   assert!(app.press_decoration(Decoration::AuthorName, user.id()));
   app.elapse(Duration::from_millis(300));
   assert_eq!(app.opened(), [format!(
      "discord://-/channels/{}/{channel}",
      server.id()
   )]);

   app.setting("showInMessages").switch(false);
   assert!(drawn(app, Decoration::AuthorName, user).is_empty());
   join(app, server.id(), None, user, false);
   assert!(drawn(app, Decoration::MemberName, user).is_empty());
});

scenario!(profiles_have_a_button_that_opens_the_channel, |app| {
   start(app);
   let (server, user) = (app.server(), app.user());
   let channel = server.channel().id();
   join(app, server.id(), Some(channel), user, false);
   let _ = drawn(app, Decoration::MemberName, user);
   let buttons = app.profile_buttons(user);
   assert_eq!(buttons.len(), 1);
   assert_eq!(
      (&buttons[0]["place"], &buttons[0]["size"]),
      (&json!("name"), &json!(16))
   );

   app.setting("showInUserProfileModal").switch(false);
   assert!(app.profile_buttons(user).is_empty());
});

scenario!(friends_have_a_button_in_the_friends_list, |app| {
   let (friend, stranger) = (app.user(), app.user());
   friend.befriend();
   start(app);
   let server = app.server();
   let channel = server.channel().id();
   for user in [friend, stranger] {
      join(app, server.id(), Some(channel), user, false);
   }
   app.elapse(Duration::from_millis(10));
   let pins = |user: User| -> Vec<Value> { app.pins("friend", user.id()) };
   assert_eq!((pins(friend).len(), pins(stranger).len()), (1, 0));

   app.press_pin("friend", friend.id());
   app.elapse(Duration::from_millis(300));
   assert_eq!(app.opened(), [format!(
      "discord://-/channels/{}/{channel}",
      server.id()
   )]);
   app.press_pin("friend", friend.id());
   app.press_pin("friend", friend.id());
   app.elapse(Duration::from_millis(300));
   assert_eq!(app.opened().len(), 2, "a double click opens it once");

   app.setting("showInMemberList").switch(false);
   assert!(pins(friend).is_empty());
});

scenario!(moving_between_servers_keeps_the_icon, |app| {
   start(app);
   let (first, second, user) = (app.server(), app.server(), app.user());
   let (from, to) = (first.channel().id(), second.channel().id());
   join(app, first.id(), Some(from), user, false);
   join(app, second.id(), Some(to), user, false);
   join(app, first.id(), None, user, false);
   assert_eq!(
      drawn(app, Decoration::MemberName, user).len(),
      1,
      "left the first one late"
   );
   join(app, second.id(), None, user, false);
   assert!(drawn(app, Decoration::MemberName, user).is_empty());
});

scenario!(calls_in_dms_have_an_icon_until_they_end, |app| {
   start(app);
   let user = app.user();
   let dm = app.dm_with(user).id();
   app.gateway_event(
      "CALL_CREATE",
      &json!({
         "channel_id": dm.to_string(),
         "message_id": "1",
         "region": "",
         "ringing": [],
         "voice_states": [{
            "user_id": user.id().to_string(),
            "channel_id": dm.to_string(),
            "session_id": "1",
            "self_mute": true,
         }],
      }),
   );
   assert_eq!(drawn(app, Decoration::MemberName, user).len(), 1);
   app.gateway_event("CALL_DELETE", &json!({ "channel_id": dm.to_string() }));
   assert!(drawn(app, Decoration::MemberName, user).is_empty());
});
