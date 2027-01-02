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
   assert_eq!(shown.len(), 1, "one pill: {shown:?}");
   let piece = &shown[0].pieces[0];
   assert_eq!((piece.text.as_str(), piece.icons.len()), ("Admin", 1));
   assert_eq!(piece.icons[0].color, Some(0xFF12_3456));
   assert_eq!(piece.detail.tooltip.as_deref(), Some("Admin"));
   assert_eq!(piece.detail.color.as_deref(), Some("text-default"));
   assert_eq!(shown[0].detail.background.as_deref(), Some("background-mod-strong"));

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
   assert_eq!(drawn(app, user), ["Admin"]);
});

scenario!(a_hidden_role_makes_room_for_the_next, |app| {
   let (_, user) = both(app, false);
   let rows = app.menu_rows("role", &on(ADMIN));
   assert_eq!(rows[0]["label"], "Hide Role in Chat");
   app.press_menu_row("role", &on(ADMIN), &["toggle"]);
   assert_eq!(drawn(app, user), ["Member"]);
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

scenario!(the_role_menu_in_server_settings_has_the_row, |app| {
   let (_, user) = both(app, false);
   let context = json!({ "role_id": ADMIN.to_string() });
   let rows = app.menu_rows("settings-role", &context);
   assert_eq!(rows[0]["label"], "Hide Role in Chat");
   assert_eq!(rows[0]["icon"], "EyeSlash");
   app.press_menu_row("settings-role", &context, &["toggle"]);
   assert_eq!(drawn(app, user), ["Member"]);
   assert_eq!(app.menu_rows("settings-role", &context)[0]["label"], "Show Role in Chat");
});

scenario!(long_names_are_left_to_the_pill_to_cut, |app| {
   let (server, user) = both(app, false);
   role(app, server, ADMIN, "A role with quite a long name", 0, 2);
   assert_eq!(drawn(app, user), ["A role with quite a long name"]);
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
   assert_eq!(drawn(app, user), ["Member"]);
});

scenario!(roles_of_another_server_have_no_row, |app| {
   let (server, _) = both(app, false);
   let of = |guild: u64| json!({ "role_id": ADMIN.to_string(), "guild_id": guild.to_string() });
   assert_eq!(app.menu_rows("role", &of(server.id())).len(), 1);
   assert!(app.menu_rows("role", &of(server.id() + 1)).is_empty());
});

scenario!(the_pill_has_a_menu_of_its_own, |app| {
   app.offers(Surface::Decorations);
   let (_, user) = both(app, false);
   let message = 400_000_000_000_000_009;
   assert_eq!(app.header_menu(message, user.id(), None), ["Hide Role in Chat"]);
   let _ = app.header_menu(message, user.id(), Some(&format!("toggle-{ADMIN}")));
   assert_eq!(drawn(app, user), ["Member"]);
   assert_eq!(app.header_menu(message, user.id(), None), [
      "Hide Role in Chat",
      "Unhide Roles in Chat",
   ]);
   let _ = app.header_menu(message, user.id(), Some(&format!("unhide-{ADMIN}")));
   assert_eq!(drawn(app, user), ["Admin"]);
});
