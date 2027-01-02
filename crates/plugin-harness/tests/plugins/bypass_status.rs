use phoenix_runtime::Surface;
use plugin_harness::{
   App,
   Event,
   Message,
   scenario,
};
use serde_json::{
   Value,
   json,
};

/// The account the harness signs in.
const ACCOUNT: u64 = 1;

fn start(app: &App) {
   app.offers(Surface::Notices);
   app.offers(Surface::Menus);
   app.setting("notificationSound").switch(false);
   app.restart();
   app.pick_status("dnd");
}

/// The notifications there are after `message` came.
fn after(app: &App, message: &Value) -> usize {
   app.gateway_event("MESSAGE_CREATE", message);
   app.notices().len()
}

scenario!(a_chosen_user_gets_through_in_dms, |app| {
   start(app);
   let friend = app.user();
   let dm = app.dm_with(friend).id();
   let sent = |id| {
      Message::new(id)
         .by(friend.id())
         .in_channel(dm)
         .saying("hi <@5>")
   };
   app.gateway(Event::MessageCreate, &sent(10));
   assert!(app.notices().is_empty(), "nobody is chosen");

   app.setting("users").text(&format!("1 ,, {}", friend.id()));
   app.gateway(Event::MessageCreate, &sent(11).silent());
   assert!(app.notices().is_empty(), "sent with @silent");

   app.gateway(Event::MessageCreate, &sent(12));
   let shown = app.notices();
   assert_eq!(shown.len(), 1);
   assert_eq!(shown[0].args["title"], "someone");
   assert_eq!(shown[0].args["body"], "hi <@5>");
   app.press_notice(&shown[0]);
   assert_eq!(app.opened(), [format!("discord://-/channels/@me/{dm}/12")]);

   app.pick_status("online");
   let before = app.notices().len();
   app.gateway(Event::MessageCreate, &sent(13));
   assert_eq!(
      app.notices().len(),
      before,
      "only while the picked status is on"
   );
});

scenario!(servers_get_through_with_a_ping, |app| {
   start(app);
   let me = ACCOUNT;
   let (friend, server) = (app.user(), app.server());
   let channel = server.channel().id();
   let sent = |id: u64, pinged: bool| {
      let mentions = if pinged {
         json!([{ "id": me.to_string(), "username": "me", "global_name": "Me" }])
      } else {
         json!([])
      };
      json!({
         "id": id.to_string(),
         "channel_id": channel.to_string(),
         "guild_id": server.id().to_string(),
         "author": { "id": friend.id().to_string(), "username": "pal", "global_name": "Pal" },
         "content": format!("<@{me}> look"),
         "mentions": mentions,
      })
   };
   app.setting("users").text(&friend.id().to_string());
   assert_eq!(after(app, &sent(20, true)), 0, "chosen users only in DMs");
   app.setting("allowOutsideOfDms").switch(true);
   assert_eq!(after(app, &sent(21, false)), 0);
   assert_eq!(after(app, &sent(22, true)), 1);
   assert_eq!(app.notices()[0].args["body"], "@Me look");

   app.setting("users").text("");
   app.setting("guilds").text(&server.id().to_string());
   assert_eq!(after(app, &sent(23, false)), 1);
   assert_eq!(after(app, &sent(24, true)), 2);
});

scenario!(the_menu_rows_add_and_remove, |app| {
   start(app);
   let context = json!({ "guild_id": "123456789012345678" });
   let label = || app.menu_rows("guild", &context)[0]["label"].clone();
   assert_eq!(label(), "Add Status Bypass");
   app.press_menu_row("guild", &context, &["status-guild-bypass"]);
   assert_eq!(label(), "Remove Status Bypass");
   app.press_menu_row("guild", &context, &["status-guild-bypass"]);
   assert_eq!(label(), "Add Status Bypass");

   let icon = || app.menu_rows("guild", &context)[0]["icon"].to_string();
   assert!(icon().contains("status-danger") && icon().contains("#ffffff"));

   let user = json!({ "user_id": "123456789012345678" });
   let rows = app.menu_rows("user", &user);
   assert_eq!(
      (&rows[0]["id"], &rows[0]["alone"]),
      (&json!("status-user-bypass"), &json!(true))
   );
   assert_eq!(
      app.menu_rows("channel", &json!({ "channel_id": "7" }))
         .len(),
      1
   );
   assert!(
      app.menu_rows("user", &json!({ "user_id": ACCOUNT.to_string() }))
         .is_empty()
   );
   for (kind, rows) in [(0, 1), (2, 1), (4, 1), (1, 0), (3, 0), (11, 0)] {
      let context = json!({ "channel_id": "7", "type": kind });
      assert_eq!(
         app.menu_rows("channel", &context).len(),
         rows,
         "channel type {kind}"
      );
   }
   assert!(
      app.menu_rows("thread", &json!({ "channel_id": "7", "type": 11 }))
         .is_empty()
   );
});

scenario!(what_does_not_get_through, |app| {
   start(app);
   let (friend, server) = (app.user(), app.server());
   let channel = server.channel();
   let sent = |id: u64, author: u64, content: &str| {
      json!({
         "id": id.to_string(),
         "channel_id": channel.id().to_string(),
         "guild_id": server.id().to_string(),
         "author": { "id": author.to_string(), "username": "pal" },
         "content": content,
         "mentions": [{ "id": ACCOUNT.to_string(), "username": "me" }],
      })
   };
   app.setting("channels")
      .text(&format!(" {} ,", channel.id()));
   assert_eq!(after(app, &sent(30, ACCOUNT, "mine")), 0);
   assert_eq!(after(app, &sent(31, friend.id(), "")), 0, "no text");
   assert_eq!(after(app, &sent(32, friend.id(), "hey")), 1);
   assert_eq!(
      after(app, &sent(32, friend.id(), "hey")),
      1,
      "another account got it too"
   );
   let mut silent = sent(33, friend.id(), "hey");
   silent["flags"] = json!(1 << 12);
   assert_eq!(after(app, &silent), 1);
   app.setting("respectSilentPings").switch(false);
   assert_eq!(after(app, &silent), 2);
});

scenario!(a_status_read_for_another_account_is_dropped, |app| {
   start(app);
   let friend = app.user();
   let dm = app.dm_with(friend).id();
   app.setting("users").text(&friend.id().to_string());
   // The next status comes from the cache.
   app.restart();
   app.switch_on_read("user_settings_proto", 42);
   let sent = |id| Message::new(id).by(friend.id()).in_channel(dm).saying("hi");
   app.gateway(Event::MessageCreate, &sent(40));
   assert!(app.notices().is_empty(), "read before the switch");
   app.gateway(Event::MessageCreate, &sent(41));
   assert_eq!(app.notices().len(), 1);
});
