use phoenix_runtime::Decoration;
use plugin_harness::{
   App,
   Server,
   Surface,
   User,
   scenario,
};
use serde_json::{
   Value,
   json,
};

const ADMIN: u64 = 400_000_000_000_000_001;
const MEMBER: u64 = 400_000_000_000_000_002;

fn role(app: &App, server: Server, id: u64, name: &str, color: u32, position: u32) {
   app.gateway_event(
      "GUILD_ROLE_UPDATE",
      &json!({
         "guild_id": server.id().to_string(),
         "role": { "id": id.to_string(), "name": name, "color": color, "position": position },
      }),
   );
}

fn has(app: &App, server: Server, user: User, roles: &[u64], bot: bool) {
   app.gateway_event(
      "GUILD_MEMBER_UPDATE",
      &json!({
         "guild_id": server.id().to_string(),
         "user": { "id": user.id().to_string(), "username": user.username(), "bot": bot },
         "roles": roles.iter().map(u64::to_string).collect::<Vec<_>>(),
      }),
   );
}

fn drawn(app: &App, user: User) -> Vec<String> {
   app.decorations(Decoration::AuthorName, user.id())
      .into_iter()
      .flat_map(|rendered| rendered.pieces)
      .map(|piece| piece.text)
      .collect()
}

/// A server with two roles, open, and someone who has both.
fn both(app: &App, bot: bool) -> (Server, User) {
   app.offers(Surface::Menus);
   app.restart();
   let server = app.server();
   server.channel().open();
   let user = app.user();
   assert!(drawn(app, user).is_empty());
   role(app, server, MEMBER, "Member", 0, 1);
   role(app, server, ADMIN, "Admin", 0x12_3456, 2);
   has(app, server, user, &[MEMBER, ADMIN], bot);
   (server, user)
}

fn on(role: u64) -> Value {
   json!({ "role_id": role.to_string() })
}

scenario!(shows_the_highest_role, |app| {
   let (server, user) = both(app, false);
   let shown = app.decorations(Decoration::AuthorName, user.id());
   // A header draws no text of a drawing which has an icon.
   let [shield, label] = &shown[..] else {
      panic!("the shield and the name: {shown:?}");
   };
   let (icon, name) = (&shield.pieces[0], &label.pieces[0]);
   assert!(name.icons.is_empty());
   assert_eq!(icon.detail.tooltip.as_deref(), Some("Admin"));
   assert_eq!(icon.icons[0].color, Some(0xFF12_3456));
   assert_eq!(name.text, "Admin");
   assert_eq!(name.detail.tooltip.as_deref(), Some("Admin"));

   app.setting("useRoleColor").switch(false);
   let shown = app.decorations(Decoration::AuthorName, user.id());
   assert_eq!(shown[0].pieces[0].icons[0].color, None);

   has(app, server, user, &[], false);
   assert!(drawn(app, user).is_empty());
});

scenario!(bots_show_theirs_only_when_asked, |app| {
   let (_, user) = both(app, true);
   assert!(drawn(app, user).is_empty());
   app.setting("showBots").switch(true);
   assert_eq!(drawn(app, user), ["", "Admin"]);
});

scenario!(a_hidden_role_makes_room_for_the_next, |app| {
   let (_, user) = both(app, false);
   let rows = app.menu_rows("role", &on(ADMIN));
   assert_eq!(rows[0]["label"], "Hide Role in Chat");
   app.press_menu_row("role", &on(ADMIN), &["toggle"]);
   assert_eq!(drawn(app, user), ["", "Member"]);
   assert_eq!(
      app.menu_rows("role", &on(ADMIN))[0]["label"],
      "Show Role in Chat"
   );
   app.restart();
   assert_eq!(
      app.menu_rows("role", &on(ADMIN))[0]["label"],
      "Show Role in Chat"
   );
   app.press_menu_row("role", &on(ADMIN), &["toggle"]);
   assert_eq!(
      app.menu_rows("role", &on(ADMIN))[0]["label"],
      "Hide Role in Chat"
   );
});

scenario!(long_names_are_cut, |app| {
   let (server, user) = both(app, false);
   role(app, server, ADMIN, "A role with quite a long name", 0, 2);
   assert_eq!(drawn(app, user)[1], "A role with quite a \u{2026}");
});

scenario!(compact_messages_show_the_shield_alone, |app| {
   let (_, user) = both(app, false);
   // `text_and_images { message_display_compact { value: true } }`.
   app.gateway_event(
      "USER_SETTINGS_PROTO_UPDATE",
      &json!({
         "settings": { "type": 1, "proto": "MgWKAQIIAQ==" },
         "partial": true,
      }),
   );
   assert_eq!(drawn(app, user), [""]);
});

scenario!(direct_messages_show_none, |app| {
   let (_, user) = both(app, false);
   app.dm().open();
   assert!(drawn(app, user).is_empty());
});

scenario!(someone_not_said_to_be_a_bot_is_a_person, |app| {
   let (server, _) = both(app, false);
   let user = app.user();
   assert!(drawn(app, user).is_empty());
   app.gateway_event(
      "GUILD_MEMBER_UPDATE",
      &json!({
         "guild_id": server.id().to_string(),
         "user": { "id": user.id().to_string(), "username": user.username() },
         "roles": [MEMBER.to_string()],
      }),
   );
   assert_eq!(drawn(app, user), ["", "Member"]);
});

scenario!(roles_of_another_server_have_no_row, |app| {
   let (server, _) = both(app, false);
   let of = |guild: u64| json!({ "role_id": ADMIN.to_string(), "guild_id": guild.to_string() });
   assert_eq!(app.menu_rows("role", &of(server.id())).len(), 1);
   assert!(app.menu_rows("role", &of(server.id() + 1)).is_empty());
});
