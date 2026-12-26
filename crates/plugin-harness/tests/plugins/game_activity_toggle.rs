use phoenix_runtime::{
   MountSlot,
   Surface,
};
use plugin_harness::{
   Api,
   App,
   Change,
   Event,
   Method,
   scenario,
};
use serde_json::json;

/// Links these Spotify accounts, by id, to the account.
fn link(app: &App, accounts: &[&str]) {
   let linked = accounts
      .iter()
      .map(|id| json!({ "type": "spotify", "id": id, "name": id, "show_activity": true }))
      .collect::<Vec<_>>();
   app.reply_with(
      Api::Other {
         method: Method::Get,
         path:   "/users/@me/connections".to_owned(),
      },
      200,
      &linked,
   );
}

scenario!(a_row_of_an_unlinked_account_changes_no_other, |app| {
   app.offers(Surface::Composer);
   link(app, &["ann", "bob"]);
   app.turn(false);
   app.turn(true);
   let writes = || {
      app.raw_requests()
         .into_iter()
         .filter(|sent| sent.method == "PATCH")
         .map(|sent| sent.url)
         .collect::<Vec<_>>()
   };
   let patch = |id: &str| {
      Api::Other {
         method: Method::Patch,
         path:   format!("/users/@me/connections/spotify/{id}"),
      }
   };
   app.reply(patch("ann"), 200);
   app.reply(patch("bob"), 200);

   app.composer_event("button-context", &json!({ "mouse": "right", "place": "account" }));
   link(app, &["bob"]);
   app.gateway_json(Event::UserConnectionsUpdate, "{}");
   app.page().click_checkbox("Share Spotify Activity (ann)");
   assert_eq!(writes(), [""; 0]);

   app.page().click_checkbox("Share Spotify Activity (bob)");
   assert_eq!(writes(), ["/users/@me/connections/spotify/bob"]);
});

scenario!(shows_whether_game_activity_is_shared, |app| {
   assert_eq!(
      app.button(MountSlot::AccountActions).label(),
      "Disable Game Activity"
   );

   app.hide_game_activity();
   app.change(Change::Settings);

   assert_eq!(
      app.button(MountSlot::AccountActions).label(),
      "Enable Game Activity"
   );
});

scenario!(toggles_game_activity_through_discord_settings, |app| {
   app.button(MountSlot::AccountActions).press();
   assert!(!app.shows_game_activity());
   assert_eq!(
      app.button(MountSlot::AccountActions).label(),
      "Enable Game Activity"
   );

   app.button(MountSlot::AccountActions).press();
   assert!(app.shows_game_activity());
   assert_eq!(
      app.button(MountSlot::AccountActions).label(),
      "Disable Game Activity"
   );
   // It reads the linked accounts for its Spotify rows, and writes nothing.
   assert!(app.raw_requests().iter().all(|sent| sent.method == "GET"));
   assert!(app.toasts().is_empty());
});
