use std::time::Duration;

use plugin_harness::{
   Api,
   App,
   Change,
   Channel,
   ChannelAction,
   Event,
   Host,
   Method,
   Server,
   scenario,
};
use phoenix_runtime::Surface;
use serde_json::{
   Value,
   json,
};

const MENTION: u32 = 0;
const DISCONNECT: u32 = 1;
const MOVE: u32 = 6;

/// A stream's voice state is the one that names its server.
fn join(app: &App, server: Server, channel: Channel, user: u64) {
   app.change(Change::Streaming {
      user,
      server: Some(server.id()),
      channel: channel.id(),
   });
}

fn tools(app: &App) -> ChannelAction<'_> {
   let mut rows = app.channel_actions();
   assert_eq!(rows.len(), 1);
   rows.remove(0)
}

fn accept(app: &App, server: Server, user: u64, status: u16) {
   app.reply(
      Api::Other {
         method: Method::Patch,
         path:   format!("/guilds/{}/members/{user}", server.id()),
      },
      status,
   );
}

/// The members changed and how, in order.
fn patched(app: &App, server: Server) -> Vec<(u64, Value)> {
   let start = format!("/guilds/{}/members/", server.id());
   app.raw_requests()
      .into_iter()
      .filter(|request| request.method == "PATCH")
      .map(|request| {
         let user = request.url.strip_prefix(&start).expect("a member of the server");
         let body = serde_json::from_slice(&request.body).expect("a JSON body");
         (user.parse().expect("a user id"), body)
      })
      .collect()
}

/// A call with two others and the account in it.
fn call(app: &App) -> (Server, Channel) {
   let server = app.server();
   let channel = server.channel();
   for user in [90, app.me(), 80] {
      join(app, server, channel, user);
      accept(app, server, user, 204);
   }
   (server, channel)
}

fn listed(app: &App, server: Server, channels: &Value) {
   app.reply_with(
      Api::Other {
         method: Method::Get,
         path:   format!("/guilds/{}/channels", server.id()),
      },
      200,
      channels,
   );
}

scenario!(the_menu_shows_only_where_someone_is, |app| {
   let server = app.server();
   let (busy, empty) = (server.channel(), server.channel());
   join(app, server, busy, 90);
   assert_eq!(tools(app).label(), "Voice Tools");
   assert!(tools(app).shown_on(busy));
   assert!(!tools(app).shown_on(empty));
   app.change(Change::Voice {
      user:    90,
      channel: None,
   });
   assert!(!tools(app).shown_on(busy), "the menu outlived the call");
});

scenario!(callers_listed_at_login_count, |app| {
   let server = app.server();
   let channel = server.channel();
   let guilds = json!({"guilds": [{
      "id": server.id().to_string(),
      "voice_states": [{"user_id": "90", "channel_id": channel.id().to_string()}],
   }]});
   app.gateway_json(Event::ReadySupplemental, &guilds.to_string());
   assert!(tools(app).shown_on(channel));
});

scenario!(mentions_everyone_else_in_join_order, |app| {
   let (_, channel) = call(app);
   let _open = app.dm().open();
   tools(app).press_row(MENTION, channel);
   assert_eq!(app.composed(), ["<@90> <@80> "]);
});

scenario!(nobody_else_means_no_mention, |app| {
   let server = app.server();
   let channel = server.channel();
   join(app, server, channel, app.me());
   tools(app).press_row(MENTION, channel);
   assert!(app.composed().is_empty());
});

scenario!(each_tool_changes_everyone_else, |app| {
   let (server, channel) = call(app);
   let bodies = [
      json!({"channel_id": null}),
      json!({"mute": true}),
      json!({"mute": false}),
      json!({"deaf": true}),
      json!({"deaf": false}),
   ];
   for row in DISCONNECT..MOVE {
      tools(app).press_row(row, channel);
   }
   let wanted = bodies
      .into_iter()
      .flat_map(|body| [(90, body.clone()), (80, body)])
      .collect::<Vec<_>>();
   assert_eq!(patched(app, server), wanted);
});

scenario!(a_refusal_does_not_stop_the_rest, |app| {
   let (server, channel) = call(app);
   accept(app, server, 90, 403);
   tools(app).press_row(DISCONNECT, channel);
   assert_eq!(patched(app, server).len(), 2);
});

scenario!(a_limited_change_is_sent_again, |app| {
   let (server, channel) = call(app);
   app.reply_with(
      Api::Other {
         method: Method::Patch,
         path:   format!("/guilds/{}/members/90", server.id()),
      },
      429,
      &json!({"message": "You are being rate limited.", "retry_after": 1.0}),
   );
   tools(app).press_row(DISCONNECT, channel);
   assert_eq!(patched(app, server).len(), 1, "it went on before the limit ended");
   accept(app, server, 90, 204);
   app.wait_until("everyone is changed", |app| patched(app, server).len() == 3);
   let users = patched(app, server).into_iter().map(|(user, _)| user).collect::<Vec<_>>();
   assert_eq!(users, [90, 90, 80]);
});

scenario!(waits_after_the_set_amount, |app| {
   let (server, channel) = call(app);
   app.setting("waitAfter").number(1.0);
   app.setting("waitSeconds").number(1.0);
   tools(app).press_row(DISCONNECT, channel);
   assert_eq!(patched(app, server).len(), 1);
   app.elapse(Duration::from_millis(1300));
   assert_eq!(patched(app, server).len(), 2);
});

scenario!(move_all_takes_you_along, |app| {
   let (server, channel) = call(app);
   // Under two categories, with a stage, a text channel and the call itself.
   listed(app, server, &json!([
      {"id": "10", "type": 4, "position": 1, "name": "Low"},
      {"id": "11", "type": 4, "position": 0, "name": "High"},
      {"id": "20", "type": 2, "position": 0, "parent_id": "10", "name": "last"},
      {"id": "21", "type": 13, "position": 5, "parent_id": "11", "name": "stage"},
      {"id": "22", "type": 2, "position": 9, "parent_id": null, "name": "first"},
      {"id": "23", "type": 0, "position": 0, "parent_id": null, "name": "text"},
      {"id": channel.id().to_string(), "type": 2, "position": 0, "parent_id": null, "name": "here"},
   ]));
   for (at, target) in [(0, "22"), (1, "21"), (2, "20")] {
      let before = patched(app, server).len();
      app.pick(at);
      tools(app).press_row(MOVE, channel);
      let body = json!({"channel_id": target});
      assert_eq!(patched(app, server)[before..], [
         (90, body.clone()),
         (app.me(), body.clone()),
         (80, body)
      ]);
   }
});

scenario!(a_dismissed_move_changes_nothing, |app| {
   let (server, channel) = call(app);
   listed(app, server, &json!([{"id": "22", "type": 2, "position": 9, "name": "first"}]));
   tools(app).press_row(MOVE, channel);
   assert!(patched(app, server).is_empty());
});

scenario!(a_late_leave_from_another_server_keeps_the_caller, |app| {
   let (old, new) = (app.server(), app.server());
   let channel = new.channel();
   join(app, old, old.channel(), 90);
   join(app, new, channel, 90);
   let left = |server: Server| {
      json!({"guilds": [{
         "id": server.id().to_string(),
         "voice_states": [{"user_id": "90", "channel_id": null}],
      }]})
      .to_string()
   };
   app.gateway_json(Event::ReadySupplemental, &left(old));
   assert!(tools(app).shown_on(channel));
   app.gateway_json(Event::ReadySupplemental, &left(new));
   assert!(!tools(app).shown_on(channel));
});

scenario!(calls_in_dms_have_no_menu, |app| {
   let server = app.server();
   let channel = server.channel();
   app.change(Change::Voice {
      user:    90,
      channel: Some(channel.id()),
   });
   assert!(!tools(app).shown_on(channel));
});

scenario!(turned_on_during_a_call_it_knows_who_is_there, |app| {
   app.turn(false);
   let (_, channel) = call(app);
   app.turn(true);
   assert!(tools(app).shown_on(channel));
   let _open = app.dm().open();
   tools(app).press_row(MENTION, channel);
   assert_eq!(app.composed(), ["<@90> <@80> "]);
});

scenario!(move_all_opens_the_channels, |app| {
   if matches!(app.host(), Host::Android | Host::Ios) {
      return;
   }
   app.offers(Surface::Menus);
   app.restart();
   let (server, channel) = call(app);
   let menu = json!({"channel_id": channel.id().to_string()});

   let rows = app.menu_rows("channel", &menu);
   assert_eq!(rows[0]["label"], "Voice Tools");
   assert_eq!(rows[0]["children"][MOVE as usize]["label"], "Move all");
   app.press_menu_row("channel", &menu, &["voice-tools", "6", "22"]);

   let body = json!({"channel_id": "22"});
   assert_eq!(patched(app, server), [
      (90, body.clone()),
      (app.me(), body.clone()),
      (80, body)
   ]);
});
