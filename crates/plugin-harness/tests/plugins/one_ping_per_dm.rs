use std::time::Duration;

use phoenix_runtime::{
   SoundSource,
   discord,
   gateway,
};
use plugin_harness::{
   App,
   Channel,
   Event,
   Server,
   Surface,
   User,
   scenario,
};

/// Longer than a held back ping keeps the sounds silent.
const PLAYED: Duration = Duration::from_millis(1_300);

const OTHER: u64 = 4_000_000_000_000_000_001;
/// Longer than an account must be in front to count as switched to.
const SWITCHED: Duration = Duration::from_millis(3_000);

fn arrives(app: &App, id: u64, channel: Channel, author: u64, mentions: &str) {
   app.gateway_json(
      Event::MessageCreate,
      &format!(
         r#"{{"id":"{id}","type":0,"flags":0,"channel_id":"{}","author":{{"id":"{author}","username":"a"}},"content":"hi","mention_everyone":false,"mentions":[{mentions}],"mention_roles":[]}}"#,
         channel.id()
      ),
   );
}

fn acked(app: &App, channel: Channel, message: u64, by_hand: bool) {
   let id = gateway::event("MESSAGE_ACK").expect("the build has the event");
   gateway::observe(
      id,
      &format!(
         r#"{{"channel_id":"{}","message_id":"{message}","manual":{by_hand}}}"#,
         channel.id()
      ),
   );
   app.elapse(Duration::from_millis(50));
}

fn silent(app: &App) -> bool {
   app.sound("message1") == Some(SoundSource::Silence)
}

scenario!(only_the_first_unread_message_pings, |app| {
   let friend = app.user();
   let dm = app.dm_with(friend);
   arrives(app, 900, dm, friend.id(), "");
   assert!(!silent(app));
   arrives(app, 901, dm, friend.id(), "");
   assert!(silent(app));
   app.elapse(PLAYED);
   assert!(!silent(app), "the sounds are back for other channels");
});

scenario!(answering_lets_the_next_message_ping, |app| {
   let friend = app.user();
   let dm = app.dm_with(friend);
   arrives(app, 900, dm, friend.id(), "");
   arrives(app, 901, dm, app.me(), "");
   arrives(app, 902, dm, friend.id(), "");
   assert!(!silent(app));
});

scenario!(reading_lets_the_next_message_ping, |app| {
   let friend = app.user();
   let dm = app.dm_with(friend);
   arrives(app, 900, dm, friend.id(), "");
   arrives(app, 901, dm, friend.id(), "");
   app.elapse(PLAYED);
   acked(app, dm, 901, false);
   arrives(app, 902, dm, friend.id(), "");
   assert!(!silent(app));
   arrives(app, 903, dm, friend.id(), "");
   assert!(silent(app));
});

scenario!(leaves_servers_alone, |app| {
   let someone = app.user();
   let channel = app.server().channel();
   for id in 900..903 {
      app.gateway_json(
         Event::MessageCreate,
         &format!(
            r#"{{"id":"{id}","type":0,"flags":0,"guild_id":"{}","channel_id":"{}","author":{{"id":"{}","username":"a"}},"content":"hi","mention_everyone":false,"mentions":[],"mention_roles":[]}}"#,
            channel.id() + 1,
            channel.id(),
            someone.id()
         ),
      );
      assert!(!silent(app));
   }
});

scenario!(another_account_starts_afresh, |app| {
   app.accounts(app.me(), true);
   let friend = app.user();
   let dm = app.dm_with(friend);
   arrives(app, 900, dm, friend.id(), "");
   app.accounts(OTHER, true);
   phoenix_runtime::account::nudge_now();
   app.elapse(SWITCHED);
   arrives(app, 901, dm, friend.id(), "");
   assert!(!silent(app));
});

scenario!(another_dm_pings_right_away, |app| {
   let (one, two) = (app.user(), app.user());
   let first = app.dm_with(one);
   let second = app.dm_with(two);
   arrives(app, 900, first, one.id(), "");
   arrives(app, 901, first, one.id(), "");
   assert!(silent(app));
   arrives(app, 902, second, two.id(), "");
   assert!(!silent(app));
});

scenario!(listed_people_and_mentions_always_ping, |app| {
   let friend = app.user();
   let dm = app.dm_with(friend);
   arrives(app, 900, dm, friend.id(), "");
   app.setting("ignoreUsers")
      .text(&format!("5, {}", friend.id()));
   arrives(app, 901, dm, friend.id(), "");
   assert!(!silent(app));
   app.setting("ignoreUsers").text("");
   app.setting("allowMentions").switch(true);
   let me = format!(r#"{{"id":"{}","username":"b"}}"#, app.me());
   arrives(app, 902, dm, friend.id(), &me);
   assert!(!silent(app));
   arrives(app, 903, dm, friend.id(), "");
   assert!(silent(app));
});

scenario!(leaves_the_other_kind_of_dm_alone, |app| {
   app.setting("channelToAffect").pick("group_dm");
   let friend = app.user();
   let dm = app.dm_with(friend);
   arrives(app, 900, dm, friend.id(), "");
   arrives(app, 901, dm, friend.id(), "");
   assert!(!silent(app));
});

scenario!(always_playing_takes_over_from_discord, |app| {
   app.setting("alwaysPlaySound").switch(true);
   assert!(silent(app));
   app.setting("alwaysPlaySound").switch(false);
   assert!(!silent(app));
});

/// Observes gateway event `name`.
fn observed(app: &App, name: &str, json: &str) {
   let id = gateway::event(name).unwrap_or_else(|| panic!("the build has no {name}"));
   gateway::observe(id, json);
   app.elapse(Duration::from_millis(50));
}

fn said(app: &App, id: u64, server: Server, channel: u64, author: User, mentions: &str) {
   app.gateway_json(
      Event::MessageCreate,
      &format!(
         r#"{{"id":"{id}","type":0,"flags":0,"guild_id":"{}","channel_id":"{channel}","author":{{"id":"{}","username":"a"}},"content":"hi","mention_everyone":false,"mentions":[{mentions}],"mention_roles":[]}}"#,
         server.id(),
         author.id()
      ),
   );
}

/// Has the account pick `level` for `server`.
fn picks(app: &App, server: Server, level: u8, muted: bool) {
   observed(
      app,
      "USER_GUILD_SETTINGS_UPDATE",
      &format!(
         r#"{{"guild_id":"{}","muted":{muted},"message_notifications":{level},"suppress_everyone":false,"suppress_roles":false,"channel_overrides":[]}}"#,
         server.id()
      ),
   );
}

scenario!(
   a_server_message_that_notifies_is_heard_after_a_held_back_ping,
   |app| {
      let friend = app.user();
      let dm = app.dm_with(friend);
      let server = app.server();
      let channel = server.channel().id();
      let me = format!(r#"{{"id":"{}","username":"b"}}"#, app.me());
      arrives(app, 900, dm, friend.id(), "");
      arrives(app, 901, dm, friend.id(), "");
      said(app, 902, server, channel, friend, "");
      assert!(silent(app), "one without a mention doesn't ping");
      said(app, 903, server, channel, friend, &me);
      assert!(!silent(app));

      picks(app, server, 0, false);
      arrives(app, 904, dm, friend.id(), "");
      assert!(silent(app));
      said(app, 905, server, channel, friend, "");
      assert!(!silent(app), "every message of this server pings");

      picks(app, server, 0, true);
      arrives(app, 906, dm, friend.id(), "");
      said(app, 907, server, channel, friend, &me);
      assert!(silent(app), "a muted server doesn't ping");
   }
);

scenario!(a_threads_own_settings_decide_whether_it_is_heard, |app| {
   let friend = app.user();
   let dm = app.dm_with(friend);
   let server = app.server();
   let thread = server.channel().id();
   let me = format!(r#"{{"id":"{}","username":"b"}}"#, app.me());
   let set = |user: u64, flags: u8| {
      observed(
         app,
         "THREAD_MEMBER_UPDATE",
         &format!(
            r#"{{"id":"{thread}","guild_id":"{}","user_id":"{user}","flags":{flags},"muted":false}}"#,
            server.id()
         ),
      );
   };
   picks(app, server, 1, false);
   arrives(app, 900, dm, friend.id(), "");
   arrives(app, 901, dm, friend.id(), "");
   set(friend.id(), 1 << 1);
   said(app, 902, server, thread, friend, "");
   assert!(silent(app), "someone else's settings");
   set(app.me(), 1 << 3);
   said(app, 903, server, thread, friend, &me);
   assert!(silent(app), "nothing was picked");
   set(app.me(), 1 << 1);
   said(app, 904, server, thread, friend, "");
   assert!(!silent(app), "every message was picked");
});

scenario!(a_thread_the_account_left_is_no_longer_heard, |app| {
   let friend = app.user();
   let dm = app.dm_with(friend);
   let server = app.server();
   let thread = server.channel().id();
   let of_thread =
      |rest: &str| format!(r#"{{"id":"{thread}","guild_id":"{}"{rest}}}"#, server.id());
   let joins = || {
      let rest = format!(r#","user_id":"{}","flags":2,"muted":false"#, app.me());
      observed(app, "THREAD_MEMBER_UPDATE", &of_thread(&rest));
   };
   let leaves = |user: u64| {
      let rest = format!(r#","member_count":1,"removed_member_ids":["{user}"]"#);
      observed(app, "THREAD_MEMBERS_UPDATE", &of_thread(&rest));
   };
   picks(app, server, 1, false);
   joins();
   leaves(friend.id());
   arrives(app, 900, dm, friend.id(), "");
   arrives(app, 901, dm, friend.id(), "");
   said(app, 902, server, thread, friend, "");
   assert!(!silent(app), "someone else left");

   leaves(app.me());
   arrives(app, 903, dm, friend.id(), "");
   said(app, 904, server, thread, friend, "");
   assert!(silent(app), "the account left");

   joins();
   observed(app, "THREAD_DELETE", &of_thread(""));
   said(app, 905, server, thread, friend, "");
   assert!(silent(app), "the thread is gone");
});

scenario!(only_the_held_back_sound_is_left_out, |app| {
   app.offers(Surface::Audio);
   let friend = app.user();
   let dm = app.dm_with(friend);
   arrives(app, 900, dm, friend.id(), "");
   assert_eq!(app.skipped_sounds(), 0);
   arrives(app, 901, dm, friend.id(), "");
   arrives(app, 902, dm, friend.id(), "");
   assert_eq!(app.skipped_sounds(), 2);
   assert!(!silent(app), "a server's ping right after is heard");
   assert_eq!(app.skipping_sounds(), 2);
   let other = app.user();
   arrives(app, 903, app.dm_with(other), other.id(), "");
   assert_eq!(app.skipping_sounds(), 0, "one nothing played for takes no other ping");
});

/// Has the client's own `path` request answered as Discord does.
fn confirmed(app: &App, path: &str) {
   let url = format!("https://discord.com/api/v9/{path}");
   let response = discord::watch_response("POST", &url).expect("the ACK response hook");
   let _ = discord::run_response_hooks(response, 204, Vec::new());
   app.elapse(Duration::from_millis(50));
}

scenario!(only_a_confirmed_read_of_the_newest_message_counts, |app| {
   let friend = app.user();
   let dm = app.dm_with(friend);
   arrives(app, 900, dm, friend.id(), "");
   arrives(app, 901, dm, friend.id(), "");
   app.elapse(PLAYED);
   // A bulk one with no matching read state resets nothing.
   confirmed(app, "read-states/ack-bulk");
   confirmed(app, &format!("channels/{}/messages/900/ack", dm.id()));
   arrives(app, 902, dm, friend.id(), "");
   assert!(silent(app), "an older message was read");
   app.elapse(PLAYED);
   confirmed(app, &format!("channels/{}/messages/902/ack", dm.id()));
   arrives(app, 903, dm, friend.id(), "");
   assert!(!silent(app));
});
