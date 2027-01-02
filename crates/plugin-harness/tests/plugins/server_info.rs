use phoenix_runtime::PageKind;
use plugin_harness::{
   Surface,
   scenario,
};
use serde_json::json;

scenario!(
   a_friend_shows_how_they_are_and_what_they_do,
   offers = Surface::Menus,
   |app| {
      let (server, user) = (app.server(), app.user());
      user.befriend();
      let _member = server.member(user);
      app.press_menu_row(
         "guild",
         &json!({ "guild_id": server.id().to_string() }),
         &["server-info"],
      );
      // The tab after the open one, which can't be pressed.
      app.page().press_box(0);
      let layers = || app.page().extras().iter().filter(|extras| extras.layer.is_some()).count();
      assert!(app.page().texts().contains(&user.username().as_str()), "{:?}", app.page().texts());
      assert_eq!(layers(), 2);
      app.gateway_event(
         "PRESENCE_UPDATE",
         &json!({
            "user": { "id": user.id().to_string() },
            "status": "online",
            "client_status": { "mobile": "online" },
            "activities": [{ "type": 0, "name": "Chess" }],
         }),
      );
      assert!(app.page().texts().contains(&"Playing Chess"));
      assert!(app.page().draws(|kind| {
         matches!(kind, PageKind::Icon { .. }) && format!("{kind:?}").contains("-5 -3 20 20")
      }));
      app.gateway_event(
         "PRESENCE_UPDATE",
         &json!({
            "user": { "id": user.id().to_string() },
            "status": "dnd",
            "client_status": { "desktop": "dnd" },
            "activities": [
               { "type": 0, "name": "Chess" },
               { "type": 4, "name": "Custom Status", "state": "busy", "emoji": { "name": "\u{1F3C1}" } },
            ],
         }),
      );
      assert!(app.page().texts().contains(&"\u{1F3C1} busy"));
      assert_eq!(layers(), 2);
   }
);

scenario!(
   asks_how_people_are_unless_discord_told,
   offers = Surface::Menus,
   |app| {
      let (server, user) = (app.server(), app.user());
      user.befriend();
      let _member = server.member(user);
      let id = user.id().to_string();
      app.offers(Surface::Presence);
      let open = || {
         app.press_menu_row("guild", &json!({ "guild_id": server.id().to_string() }), &[
            "server-info",
         ]);
         app.page().press_box(0);
         app.member_requests()
            .into_iter()
            .map(|(_, args)| args)
            .collect::<Vec<_>>()
      };
      assert_eq!(open(), [json!({
         "guild": server.id().to_string(), "user_ids": [id], "presences": true,
      })]);
      app.gateway_event(
         "GUILD_MEMBERS_CHUNK",
         &json!({
            "guild_id": server.id().to_string(),
            "members": [{ "user": { "id": id } }],
            "presences": [{
               "user": { "id": id }, "status": "online", "activities": [{ "type": 0, "name": "Chess" }],
            }],
         }),
      );
      assert!(app.page().texts().contains(&"Playing Chess"));

      app.gateway_event(
         "READY_SUPPLEMENTAL",
         &json!({ "merged_presences": { "friends": [], "guilds": [] } }),
      );
      assert!(open().is_empty());
   }
);

scenario!(
   asks_again_how_people_are_after_a_refusal,
   offers = Surface::Menus,
   |app| {
      let (server, user) = (app.server(), app.user());
      user.befriend();
      let _member = server.member(user);
      app.press_menu_row(
         "guild",
         &json!({ "guild_id": server.id().to_string() }),
         &["server-info"],
      );
      app.page().press_box(0);
      assert!(app.member_requests().is_empty());
      app.offers(Surface::Presence);
      // To the first tab and back.
      app.page().press_box(0);
      app.page().press_box(0);
      let asked = app.member_requests();
      assert_eq!(asked.len(), 1);
      assert_eq!(asked[0].1, json!({
         "guild": server.id().to_string(),
         "user_ids": [user.id().to_string()],
         "presences": true,
      }));
   }
);
