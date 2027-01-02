use phoenix_runtime::{
   Surface,
   Tweak,
};
use plugin_harness::{
   App,
   Draft,
   Host,
   scenario,
};
use serde_json::{
   Value,
   json,
};

/// What the plugin makes of a reply to `author` opening.
fn opens(app: &App, author: u64, shift: bool) -> Value {
   app.composer_filter(
      "reply",
      &json!({
         "channel": "1",
         "message": "900",
         "author": author.to_string(),
         "shift": shift,
         "mention": !shift,
         "toggle": false,
      }),
   )
   .expect("the plugin answers for a reply")
}

scenario!(leaves_a_ping_the_user_turned_on, |app| {
   assert_eq!(app.tweaks(), [Tweak::RepliesWithoutPing]);
   let sent = app
      .post(Draft::new("on it").replying_to(900))
      .expect("the reply is sent");
   assert!(sent.pings_reply());
});

scenario!(stops_a_reply_from_pinging_without_the_switch, |app| {
   app.lack(Tweak::RepliesWithoutPing);
   app.restart();
   let sent = app
      .post(Draft::new("on it").replying_to(900))
      .expect("the reply is sent");

   assert!(!sent.pings_reply());
   assert_eq!(sent.content(), "on it");
});

scenario!(opens_replies_with_their_ping_off, |app| {
   if matches!(app.host(), Host::Android | Host::Ios) {
      return;
   }
   app.offers(Surface::Composer);
   app.turn(false);
   app.turn(true);
   assert!(app.tweaks().is_empty(), "each reply is asked about instead");

   assert_eq!(opens(app, 7, false)["mention"], false);
   app.setting("inverseShiftReply").switch(true);
   assert_eq!(opens(app, 7, false)["mention"], false);
   assert_eq!(opens(app, 7, true)["mention"], true);
   app.setting("userList").text("7");
   assert_eq!(opens(app, 7, false)["mention"], true);
   assert_eq!(opens(app, 7, true)["mention"], false);

   // Switched on in the box since, which the sent message keeps.
   app.setting("inverseShiftReply").switch(false);
   app.setting("userList").text("");
   assert_eq!(opens(app, 7, false)["mention"], false);
   let sent = app
      .post(Draft::new("on it").replying_to(900))
      .expect("the reply is sent");
   assert!(sent.pings_reply());
});
