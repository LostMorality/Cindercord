use phoenix_runtime::Surface;
use plugin_harness::{
   Api,
   Method,
   User,
   scenario,
};
use serde_json::json;

const ROLE: u64 = 400_000_000_000_000_001;
const STRANGER: u64 = 100_000_000_000_000_002;

fn holders(server: u64) -> Api {
   Api::Other {
      method: Method::Get,
      path:   format!("/guilds/{server}/roles/{ROLE}/member-ids"),
   }
}

/// The names in the last popout drawn.
fn names(app: &plugin_harness::App) -> Vec<String> {
   let popouts = app.popouts();
   let last = popouts.last().expect("the role's popout is up");
   last["rows"]
      .as_array()
      .into_iter()
      .flatten()
      .filter_map(|row| Some(row["label"].as_str()?.to_owned()))
      .collect()
}

scenario!(asks_for_the_members_discord_lacks_in_one_go, |app| {
   app.offers(Surface::Presence);
   app.restart();
   let server = app.server();
   server.channel().open();
   let known = app.user();
   known.display_name("Known");
   let _ = server.member(known);
   app.reply_with(holders(server.id()), 200, &json!([
      known.id().to_string(),
      STRANGER.to_string()
   ]));

   app.press_role(ROLE, known);
   let asked = app.member_requests();
   let [(nonce, args)] = &asked[..] else {
      panic!("one request for everyone: {asked:?}");
   };
   assert_eq!(args["guild"], server.id().to_string());
   assert_eq!(args["user_ids"], json!([STRANGER.to_string()]));

   app.answer_members(nonce, server, &json!([{
      "user": { "id": STRANGER.to_string(), "username": "stranger", "global_name": "Stranger" },
      "roles": [ROLE.to_string()]
   }]));
   assert_eq!(names(app), ["Known", "Stranger"]);
   let one_by_one = |request: &Api| {
      matches!(request, Api::Other { path, .. }
         if path.contains("/members/") || path.starts_with("/users/"))
   };
   assert!(!app.requests().iter().any(one_by_one));
});

scenario!(reads_them_one_by_one_on_an_older_client, |app| {
   let server = app.server();
   server.channel().open();
   let member = Api::Other {
      method: Method::Get,
      path:   format!("/guilds/{}/members/{STRANGER}", server.id()),
   };
   app.reply_with(holders(server.id()), 200, &json!([STRANGER.to_string()]));
   app.reply_with(member.clone(), 200, &json!({
      "user": { "id": STRANGER.to_string(), "username": "stranger" }
   }));

   let reader: User = app.user();
   app.press_role(ROLE, reader);
   assert_eq!(names(app), ["stranger"]);
   assert_eq!(app.member_requests(), []);
   assert!(app.requests().contains(&member));
});
