use phoenix_runtime::Surface;
use plugin_harness::scenario;
use serde_json::json;

scenario!(asks_once_for_members_discord_lacks, |app| {
   app.offers(Surface::Presence);
   app.restart();
   let user = app.user();
   let server = app.server();

   assert_eq!(app.shared_server(user, server), None);
   assert_eq!(app.shared_server(user, server), None);
   let asked = app.member_requests();
   let [(nonce, args)] = &asked[..] else {
      panic!("one request: {asked:?}");
   };
   assert_eq!(
      *args,
      json!({ "guilds": [server.id().to_string()], "user_ids": [user.id().to_string()] })
   );

   app.answer_members(nonce, server, &json!([{
      "user": { "id": user.id().to_string(), "username": "someone" },
      "roles": [],
      "joined_at": "2023-04-01T12:30:00+00:00"
   }]));
   let line = app.shared_server(user, server).expect("the member's line");
   assert_eq!(line[0]["text"], "Joined Apr 1, 2023");
   assert_eq!(app.member_requests(), []);
});

scenario!(says_nothing_on_an_older_client, |app| {
   let user = app.user();
   assert_eq!(app.shared_server(user, app.server()), None);
});
