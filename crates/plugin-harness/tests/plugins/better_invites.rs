use std::time::{
   Duration,
   SystemTime,
   UNIX_EPOCH,
};

use phoenix_runtime::{
   Decoration,
   Rendered,
   discord,
};
use plugin_harness::{
   Api,
   App,
   Event,
   Message,
   Method,
   scenario,
};
use serde_json::{
   Value,
   json,
};

/// The signed-in account.
const ME: &str = "1";
const GUILD: u64 = 77_000;
const CHANNEL: u64 = 77_001;

/// `days` from now as Discord writes a time.
fn days_ahead(days: u64) -> String {
   let now = SystemTime::now()
      .duration_since(UNIX_EPOCH)
      .expect("a clock past 1970")
      .as_secs();
   let at = now + days * 86_400 + 60;
   let (mut year, mut left) = (1970, at / 86_400);
   let leap = |year: u64| year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
   while left >= 365 + u64::from(leap(year)) {
      left -= 365 + u64::from(leap(year));
      year += 1;
   }
   let mut month = 1;
   let lengths = [
      31,
      28 + u64::from(leap(year)),
      31,
      30,
      31,
      30,
      31,
      31,
      30,
      31,
      30,
      31,
   ];
   for length in lengths {
      if left < length {
         break;
      }
      left -= length;
      month += 1;
   }
   let (hour, minute, second) = (at / 3600 % 24, at / 60 % 60, at % 60);
   format!(
      "{year}-{month:02}-{:02}T{hour:02}:{minute:02}:{second:02}+00:00",
      left + 1
   )
}

fn invite(inviter: Value, expires: Value, features: &[&str]) -> Value {
   json!({
      "code": "abC-1",
      "type": 0,
      "guild": { "id": GUILD.to_string(), "name": "The *Garden*", "features": features },
      "channel": { "id": CHANNEL.to_string(), "type": 0, "name": "gate" },
      "inviter": inviter,
      "expires_at": expires,
   })
}

fn person() -> Value {
   json!({ "id": "5001", "username": "ada", "global_name": "Ada", "avatar": "a1" })
}

/// Has Discord look the invite up for its own card.
fn looked_up(app: &App, invite: &Value) {
   let url = "https://discord.com/api/v9/invites/abC-1?with_counts=true";
   let watched = discord::watch_response("GET", url).expect("the plugin watches invites");
   let body = invite.to_string().into_bytes();
   let (status, left) = discord::run_response_hooks(watched, 200, body.clone());
   assert_eq!((status, left), (200, body));
   app.elapse(Duration::from_millis(100));
}

fn message(text: &str) -> Message {
   Message::new(900).decorated().saying(text)
}

fn drawn(app: &App, text: &str) -> Vec<Rendered> {
   app.draw_message(&message(text));
   app.decorations(Decoration::MessageContentMarkup, 900)
}

fn words(drawn: &[Rendered]) -> String {
   drawn
      .iter()
      .map(|drawn| drawn.text().replace('\\', ""))
      .collect()
}

const LINK: &str = "come in: https://discord.gg/abC-1 !";

scenario!(names_who_invites_with_their_picture, |app| {
   assert!(drawn(app, LINK).is_empty());
   looked_up(app, &invite(person(), json!(days_ahead(3)), &[]));

   let drawn = drawn(app, LINK);
   assert_eq!(words(&drawn), "Ada invited you to The *Garden* \n");
   let pieces = &drawn[0].pieces;
   assert_eq!(pieces[0].detail.images, [
      "https://cdn.discordapp.com/avatars/5001/a1.webp?size=80"
   ]);
   assert_eq!(pieces[0].detail.press.as_deref(), Some("user 5001"));
   let tip = pieces
      .iter()
      .find_map(|piece| piece.detail.tooltip.as_deref());
   assert_eq!(tip, Some("This invite will expire in 3 days"));
   assert!(app.requests().is_empty());
});

scenario!(says_when_the_invite_is_your_own, |app| {
   let me = json!({ "id": ME, "username": "me", "avatar": null });
   looked_up(app, &invite(me, Value::Null, &[]));

   let drawn = drawn(app, "discord.com/invite/abC-1");
   assert_eq!(words(&drawn), "You sent an invite to join The *Garden*\n");
   assert_eq!(drawn[0].pieces[0].detail.images, [
      "https://cdn.discordapp.com/embed/avatars/0.png"
   ]);
   assert!(
      drawn[0]
         .pieces
         .iter()
         .all(|piece| piece.detail.tooltip.is_none())
   );
});

scenario!(adds_nothing_to_a_bare_invite, |app| {
   looked_up(app, &invite(Value::Null, Value::Null, &["COMMUNITY"]));

   assert!(drawn(app, LINK).is_empty());
   assert!(drawn(app, "notdiscord.gg/abC-1").is_empty());
});

scenario!(looks_at_a_discoverable_server_by_its_name, |app| {
   app.gateway_json(
      Event::Ready,
      &json!({ "user": { "id": ME }, "session_id": "synthetic", "guilds": [] }).to_string(),
   );
   looked_up(app, &invite(Value::Null, Value::Null, &["DISCOVERABLE"]));
   let look = Api::Other {
      method: Method::Put,
      path:   format!("/guilds/{GUILD}/members/@me?lurker=true&session_id=synthetic"),
   };
   app.reply(look.clone(), 200);

   let drawn = drawn(app, LINK);
   assert_eq!(words(&drawn), "The *Garden*\n");
   assert!(app.requests().is_empty());
   assert!(app.click_named(
      &message(LINK),
      drawn[0].decorator,
      &format!("server {GUILD}")
   ));
   app.wait_until("the server opens", |app| !app.opened().is_empty());
   assert_eq!(app.requests(), [look]);
   assert_eq!(app.opened(), [format!(
      "discord://-/channels/{GUILD}/{CHANNEL}"
   )]);
});

scenario!(leaves_a_server_that_cannot_be_looked_at, |app| {
   app.gateway_json(
      Event::Ready,
      &json!({ "user": { "id": ME }, "session_id": "synthetic", "guilds": [] }).to_string(),
   );
   looked_up(app, &invite(Value::Null, Value::Null, &["DISCOVERABLE"]));
   app.reply(
      Api::Other {
         method: Method::Put,
         path:   format!("/guilds/{GUILD}/members/@me?lurker=true&session_id=synthetic"),
      },
      403,
   );

   let drawn = drawn(app, LINK);
   assert!(app.click_named(
      &message(LINK),
      drawn[0].decorator,
      &format!("server {GUILD}")
   ));
   app.elapse(Duration::from_millis(700));
   assert!(app.opened().is_empty());
});

scenario!(opens_a_server_you_are_in_without_asking_to_look, |app| {
   let server = app.server();
   let mut invite = invite(Value::Null, Value::Null, &["DISCOVERABLE"]);
   invite["guild"]["id"] = json!(server.id().to_string());
   looked_up(app, &invite);

   let drawn = drawn(app, LINK);
   assert!(app.click_named(
      &message(LINK),
      drawn[0].decorator,
      &format!("server {}", server.id())
   ));
   app.wait_until("the server opens", |app| !app.opened().is_empty());
   assert!(app.requests().is_empty());
   assert_eq!(app.opened(), [format!(
      "discord://-/channels/{}/{CHANNEL}",
      server.id()
   )]);
});

scenario!(asks_for_nothing_without_a_session, |app| {
   looked_up(app, &invite(Value::Null, Value::Null, &["DISCOVERABLE"]));

   let drawn = drawn(app, LINK);
   assert!(app.click_named(
      &message(LINK),
      drawn[0].decorator,
      &format!("server {GUILD}")
   ));
   app.elapse(Duration::from_millis(300));
   assert!(app.requests().is_empty() && app.opened().is_empty());
});
