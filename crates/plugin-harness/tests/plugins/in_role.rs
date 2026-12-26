use std::time::Duration;

use phoenix_runtime::{
   CommandOutcome,
   arguments::{
      Argument,
      Value,
   },
};
use plugin_harness::{
   App,
   Message,
   Server,
   Surface,
   User,
   scenario,
};
use serde_json::json;

const ROLE: u64 = 400_000_000_000_000_001;
const OTHER_ROLE: u64 = 400_000_000_000_000_002;
const LABEL: &str = "View Members in Role";

fn give(app: &App, server: Server, user: User, roles: &[u64]) {
   app.gateway_event(
      "GUILD_MEMBER_UPDATE",
      &json!({
         "guild_id": server.id().to_string(),
         "user": { "id": user.id().to_string(), "username": user.username() },
         "roles": roles.iter().map(u64::to_string).collect::<Vec<_>>(),
      }),
   );
}

fn run(app: &App, role: u64) -> CommandOutcome {
   app.command_with("inrole", vec![Argument {
      name:  "role".to_owned(),
      value: Value::Role(role),
   }])
}

scenario!(the_command_lists_who_has_a_role, |app| {
   let server = app.server();
   server.channel().open();
   let (has, lacks) = (app.user(), app.user());
   give(app, server, has, &[OTHER_ROLE, ROLE]);
   give(app, server, lacks, &[OTHER_ROLE]);
   assert_eq!(run(app, ROLE), CommandOutcome::Nothing);
   let page = app.page();
   assert_eq!(page.markups(), [
      format!("Members of role <@&{ROLE}> (1)"),
      format!("<@{}>", has.id())
   ]);
});

scenario!(says_when_nobody_known_has_it, |app| {
   let server = app.server();
   server.channel().open();
   let _ = run(app, ROLE);
   let page = app.page();
   assert_eq!(page.markups(), [format!("Members of role <@&{ROLE}> (0)")]);
   assert!(page.texts().iter().any(|text| {
      text.starts_with("Looks like no online cached members with that role were found.")
   }));
});

scenario!(needs_a_server, |app| {
   app.dm().open();
   assert_eq!(run(app, ROLE), CommandOutcome::Nothing);
   let said = app.added().expect("the answer shows in the chat");
   assert_eq!(said.content(), "Make sure that you are in a server.");
});

scenario!(a_message_with_one_role_mention_has_the_row, |app| {
   let server = app.server();
   server.channel().open();
   let saying = |text: &str| Message::new(900).in_server(server).saying(text);
   let one = saying(&format!("hello <@&{ROLE}>"));
   let row = app.action_labeled(LABEL);
   assert!(row.shown_on(&one));
   assert!(!row.shown_on(&saying("hello")));
   assert!(!row.shown_on(&saying("<@&> <@&12a>")));
   assert!(!row.shown_on(&saying(&format!("<@&{ROLE}> <@&{OTHER_ROLE}>"))));
   row.press(&one);
   assert_eq!(
      app.page().markups()[0],
      format!("Members of role <@&{ROLE}> (0)")
   );
});

scenario!(the_menu_on_a_role_has_the_row, |app| {
   app.offers(Surface::Menus);
   app.restart();
   let server = app.server();
   server.channel().open();
   let on = json!({ "role_id": ROLE.to_string() });
   let rows = app.menu_rows("role", &on);
   assert_eq!(rows.len(), 1);
   assert_eq!(rows[0]["label"], LABEL);
   let elsewhere = json!({ "role_id": ROLE.to_string(), "guild_id": "5" });
   assert!(app.menu_rows("role", &elsewhere).is_empty());
   app.press_menu_row("role", &on, &["vc-view-inrole"]);
   assert_eq!(
      app.page().markups()[0],
      format!("Members of role <@&{ROLE}> (0)")
   );
});

scenario!(an_old_change_gives_way_to_the_cache, |app| {
   let server = app.server();
   server.channel().open();
   give(app, server, app.user(), &[ROLE]);
   app.elapse(Duration::from_millis(10_100));
   let _ = run(app, ROLE);
   assert_eq!(app.page().markups(), [format!(
      "Members of role <@&{ROLE}> (0)"
   )]);
});
