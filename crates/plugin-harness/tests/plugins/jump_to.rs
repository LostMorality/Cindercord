use phoenix_runtime::Surface;
use plugin_harness::{
   Api,
   App,
   Change,
   Channel,
   ChannelAction,
   Message,
   Method,
   Server,
   User,
   UserAction,
   scenario,
};
use serde_json::{
   Value,
   json,
};

const FIRST: &str = "Jump To First Message";
const LAST: &str = "Jump To Last Message";

fn channel_row<'app>(app: &'app App, label: &str) -> ChannelAction<'app> {
   app.channel_actions()
      .into_iter()
      .find(|row| row.label() == label)
      .expect("the channel menu has the row")
}

fn user_row<'app>(app: &'app App, label: &str) -> UserAction<'app> {
   app.user_actions()
      .into_iter()
      .find(|row| row.label() == label)
      .expect("the person menu has the row")
}

fn search(server: Server, channel: Channel, user: User, order: &str) -> Api {
   Api::Other {
      method: Method::Get,
      path:   format!(
         "/guilds/{}/messages/search?author_id={}&channel_id={}&sort_by=timestamp&sort_order={order}",
         server.id(),
         user.id(),
         channel.id()
      ),
   }
}

fn newest(channel: Channel) -> Api {
   Api::Messages {
      channel: channel.id(),
   }
}

scenario!(the_rows_are_in_order, |app| {
   let channel = app.channel_actions();
   let labels = channel.iter().map(ChannelAction::label).collect::<Vec<_>>();
   assert_eq!(labels, [FIRST, LAST]);
   let user = app.user_actions();
   let labels = user.iter().map(UserAction::label).collect::<Vec<_>>();
   assert_eq!(labels, [FIRST, LAST]);
});

scenario!(a_server_channel_opens_at_its_start, |app| {
   let server = app.server();
   let channel = server.channel();
   channel_row(app, FIRST).press(channel);
   assert_eq!(app.opened(), [format!(
      "discord://-/channels/{}/{}/0",
      server.id(),
      channel.id()
   )]);
   assert!(app.requests().is_empty());
});

scenario!(a_server_channel_opens_at_its_newest_message, |app| {
   let server = app.server();
   let channel = server.channel();
   app.reply_with(newest(channel), 200, &json!([{ "id": "900" }]));
   channel_row(app, LAST).press(channel);
   assert_eq!(app.opened(), [format!(
      "discord://-/channels/{}/{}/900",
      server.id(),
      channel.id()
   )]);
   let asked = app.raw_requests();
   assert!(
      asked
         .last()
         .is_some_and(|request| request.url.ends_with(&format!(
            "/channels/{}/messages?limit=1",
            channel.id()
         ))),
      "asked {:?}",
      asked.iter().map(|request| &request.url).collect::<Vec<_>>()
   );
});

scenario!(a_group_dm_opens_under_me, |app| {
   let group = app.group_dm(&[app.user(), app.user()]);
   channel_row(app, FIRST).press(group);
   assert_eq!(app.opened(), [format!(
      "discord://-/channels/@me/{}/0",
      group.id()
   )]);
});

scenario!(an_empty_channel_or_a_failed_read_stays_put, |app| {
   let server = app.server();
   let (empty, failing) = (server.channel(), server.channel());
   app.reply_with(newest(empty), 200, &json!([]));
   app.reply_with(newest(failing), 403, &json!({ "message": "Missing Access" }));
   channel_row(app, LAST).press(empty);
   channel_row(app, LAST).press(failing);
   assert!(app.opened().is_empty());
   assert!(app.toasts().is_empty());
});

scenario!(a_person_menu_in_a_dm_jumps_in_that_dm, |app| {
   let friend = app.user();
   let dm = app.dm_with(friend);
   app.restart();
   app.reply_with(newest(dm), 200, &json!([{ "id": "900" }]));
   assert!(user_row(app, FIRST).shown_on(friend));
   user_row(app, FIRST).press(friend);
   user_row(app, LAST).press(friend);
   let at = |message: u64| format!("discord://-/channels/@me/{}/{message}", dm.id());
   assert_eq!(app.opened(), [at(0), at(900)]);
});

scenario!(a_dm_row_opens_its_own_dm_while_another_is_open, |app| {
   let (one, other) = (app.user(), app.user());
   let dm = app.dm_with(one);
   let _here = app.dm_with(other).open();
   app.restart();
   user_row(app, FIRST).press(one);
   assert_eq!(app.opened(), [format!("discord://-/channels/@me/{}/0", dm.id())]);
});

scenario!(someone_in_the_open_group_jumps_in_the_group, |app| {
   let friend = app.user();
   let _dm = app.dm_with(friend);
   let group = app.group_dm(&[friend, app.user()]).open();
   app.restart();
   user_row(app, FIRST).press(friend);
   assert_eq!(app.opened(), [format!(
      "discord://-/channels/@me/{}/0",
      group.id()
   )]);
});

scenario!(a_person_without_a_dm_has_no_rows, |app| {
   let stranger = app.user();
   assert!(!user_row(app, FIRST).shown_on(stranger));
   assert!(!user_row(app, LAST).shown_on(stranger));
});

scenario!(a_person_menu_in_a_server_has_no_rows, |app| {
   let friend = app.user();
   let _dm = app.dm_with(friend);
   let _here = app.server().channel().open();
   app.restart();
   assert!(!user_row(app, FIRST).shown_on(friend));
   assert!(!user_row(app, LAST).shown_on(friend));
});

scenario!(dms_opened_and_closed_later_are_followed, |app| {
   let friend = app.user();
   app.change(Change::DmCreated {
      channel:   700,
      recipient: friend.id(),
   });
   assert!(user_row(app, FIRST).shown_on(friend));
   app.change(Change::ChannelDeleted { channel: 700 });
   assert!(!user_row(app, FIRST).shown_on(friend));
});

scenario!(a_message_jumps_to_its_authors_first_and_last, |app| {
   let server = app.server();
   let channel = server.channel().open();
   let author = app.user();
   let message = Message::new(500)
      .by(author.id())
      .in_server(server)
      .in_channel(channel.id());
   let found = |id: &str| json!({ "messages": [[{ "id": id }], [{ "id": "1" }]] });
   app.reply_with(search(server, channel, author, "asc"), 200, &found("100"));
   app.reply_with(search(server, channel, author, "desc"), 200, &found("900"));
   app.action_labeled(FIRST).press(&message);
   app.action_labeled(LAST).press(&message);
   let at =
      |id: u64| format!("discord://-/channels/{}/{}/{id}", server.id(), channel.id());
   assert_eq!(app.opened(), [at(100), at(900)]);
   assert!(app.toasts().is_empty());
});

scenario!(a_message_search_says_why_it_went_nowhere, |app| {
   let server = app.server();
   let channel = server.channel().open();
   let (quiet, failing) = (app.user(), app.user());
   app.reply_with(
      search(server, channel, quiet, "asc"),
      200,
      &json!({ "messages": Vec::<Value>::new() }),
   );
   app.reply(search(server, channel, failing, "asc"), 500);
   for author in [quiet, failing] {
      app.action_labeled(FIRST)
         .press(&Message::new(500).by(author.id()).in_server(server));
   }
   assert_eq!(app.toasts(), [
      "No messages found from this user in this channel.",
      "Failed to search for messages.",
   ]);
   assert!(app.opened().is_empty());
});

scenario!(messages_in_a_dm_have_no_rows, |app| {
   let _here = app.dm().open();
   let message = Message::new(500);
   assert!(!app.action_labeled(FIRST).shown_on(&message));
   assert!(!app.action_labeled(LAST).shown_on(&message));
   let _there = app.server().channel().open();
   assert!(app.action_labeled(FIRST).shown_on(&message));
});

scenario!(what_went_wrong_is_told_in_red, |app| {
   app.offers(Surface::Notices);
   let server = app.server();
   let channel = server.channel().open();
   let failing = app.user();
   app.reply(search(server, channel, failing, "asc"), 500);
   app.action_labeled(FIRST)
      .press(&Message::new(500).by(failing.id()).in_server(server));

   let told = app.notices();
   assert_eq!((told.len(), told[0].op.as_str()), (1, "toast"));
   assert_eq!(told[0].args, json!({
      "text": "Failed to search for messages.",
      "kind": "critical",
   }));
   assert!(app.toasts().is_empty());
});
