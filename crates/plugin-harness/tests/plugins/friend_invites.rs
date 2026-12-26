use plugin_harness::{
   Api,
   Method,
   scenario,
};
use serde_json::json;

fn invites(method: Method) -> Api {
   Api::Other {
      method,
      path: "/users/@me/invites".to_owned(),
   }
}

scenario!(creates_an_invite, |app| {
   app.reply_with(
      invites(Method::Post),
      200,
      &json!({"code": "abc", "expires_at": "2026-01-02T03:04:05.678000+00:00", "max_uses": 5, "uses": 0}),
   );

   drop(app.command("create", "friend invite"));

   assert_eq!(app.toasts(), [
      "discord.gg/abc · Expires: <t:1767323046:R> · Max uses: `5`"
   ]);
});

scenario!(lists_the_invites, |app| {
   app.reply_with(
      invites(Method::Get),
      200,
      &json!([
         {"code": "abc", "expires_at": "2026-01-02T03:04:05+00:00", "max_uses": 5, "uses": 1},
         {"code": "def", "expires_at": "2026-01-02T03:04:05+00:00", "max_uses": 5, "uses": 0},
      ]),
   );

   drop(app.command("view", "friend invites"));

   assert_eq!(app.toasts(), ["_discord.gg/abc_ · Expires: \
                              <t:1767323045:R> · Times used: \
                              `1/5`\n_discord.gg/def_ · Expires: \
                              <t:1767323045:R> · Times used: `0/5`"]);
});

scenario!(says_when_there_are_no_invites, |app| {
   app.reply_with(invites(Method::Get), 200, &json!([]));

   drop(app.command("view", "friend invites"));

   assert_eq!(app.toasts(), ["You have no active friend invites!"]);
});

scenario!(revokes_every_invite, |app| {
   app.reply_with(invites(Method::Delete), 200, &json!([]));

   drop(app.command("revoke", "friend invites"));

   assert_eq!(app.toasts(), ["All friend invites have been revoked."]);
   assert_eq!(app.requests(), [invites(Method::Delete)]);
});

scenario!(says_why_discord_refused, |app| {
   app.reply_with(
      invites(Method::Post),
      403,
      &json!({"message": "Missing Access"}),
   );

   drop(app.command("create", "friend invite"));

   assert_eq!(app.toasts(), ["An Error occurred while executing command \
                              \"create friend invite\":\n```\nHTTP 403 \
                              Missing Access\n```"]);
});
