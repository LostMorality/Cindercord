use std::time::Duration;

use phoenix_runtime::Surface;
use plugin_harness::{
   App,
   Change,
   Channel,
   scenario,
};

const OTHER: u64 = 4_000_000_000_000_000_001;
/// Long enough for the plugin to look at the open channel twice.
const SEEN: Duration = Duration::from_millis(1_600);

fn open(app: &App, channel: Channel) {
   let _open = channel.open();
   app.elapse(SEEN);
}

fn link(guild: &str, channel: Channel) -> String {
   format!("discord://-/channels/{guild}/{}", channel.id())
}

scenario!(opens_the_channel_of_the_last_run, |app| {
   app.change(Change::Presences);
   let server = app.server();
   let channel = server.channel();
   open(app, channel);
   app.turn(false);
   let _elsewhere = server.channel().open();
   app.turn(true);
   app.elapse(SEEN);
   assert_eq!(app.opened(), [link(&server.id().to_string(), channel)]);
});

scenario!(leaves_the_channel_that_is_open_already, |app| {
   app.change(Change::Presences);
   open(app, app.dm_with(app.user()));
   app.restart();
   app.elapse(SEEN);
   assert!(app.opened().is_empty());
});

scenario!(goes_back_after_an_account_switch, |app| {
   app.accounts(app.me(), true);
   app.change(Change::Presences);
   let dm = app.dm_with(app.user());
   open(app, dm);
   let _elsewhere = app.server().channel().open();
   app.accounts(OTHER, true);
   app.wait_until("going back", |app| !app.opened().is_empty());
   assert_eq!(app.opened(), [link("@me", dm)]);
});

/// The first server of a test and its channel, saved by the last run.
const FIRST: &str = r#"{"KeepCurrentChannel_previousData":{"guildId":"1125899906842624","channelId":"1125899906842625"}}"#;
/// Those of a server that comes after two people with a DM each.
const LATER: &str = r#"{"KeepCurrentChannel_previousData":{"guildId":"1125899906842628","channelId":"1125899906842629"}}"#;

scenario!(
   waits_for_a_channel_discord_has_yet_to_write_down,
   storage = Some(FIRST),
   |app| {
      app.change(Change::Presences);
      app.elapse(SEEN);
      assert!(app.opened().is_empty());
      let server = app.server();
      let channel = server.channel();
      app.wait_until("going back", |app| !app.opened().is_empty());
      assert_eq!(app.opened(), [link(&server.id().to_string(), channel)]);
   }
);

scenario!(
   stays_where_the_user_went_before_the_channel_was_known,
   storage = Some(LATER),
   |app| {
      let _first = app.dm_with(app.user()).open();
      app.change(Change::Presences);
      app.elapse(SEEN);
      open(app, app.dm_with(app.user()));
      let channel = app.server().channel();
      assert!(LATER.contains(&channel.id().to_string()));
      app.elapse(SEEN);
      assert!(app.opened().is_empty());
   }
);

scenario!(a_second_switch_takes_over_from_the_first, |app| {
   app.accounts(app.me(), true);
   app.change(Change::Presences);
   open(app, app.dm_with(app.user()));
   let _elsewhere = app.server().channel().open();
   app.switch_on_read("channels", OTHER);
   app.accounts(OTHER, true);
   app.wait_until("going back", |app| !app.opened().is_empty());
   app.elapse(SEEN);
   assert_eq!(app.opened().len(), 1);
});

scenario!(hears_of_an_opened_channel, |app| {
   app.offers(Surface::Window);
   app.change(Change::Presences);
   let server = app.server();
   open(app, server.channel());
   let channel = server.channel();
   open(app, channel);
   app.turn(false);
   let _elsewhere = server.channel().open();
   app.turn(true);
   app.elapse(SEEN);
   assert_eq!(app.opened(), [link(&server.id().to_string(), channel)]);
});
