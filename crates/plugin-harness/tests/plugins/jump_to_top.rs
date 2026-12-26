use std::{
   panic::{
      AssertUnwindSafe,
      catch_unwind,
   },
   time::Duration,
};

use phoenix_runtime::MountSlot;
use plugin_harness::{
   App,
   Channel,
   scenario,
};

/// Longer than the plugin takes to see that another channel opened.
const SEEN: Duration = Duration::from_millis(900);

fn open(app: &App, channel: Channel) {
   let _open = channel.open();
   app.elapse(SEEN);
}

scenario!(jumps_to_the_start_of_a_server_channel, |app| {
   let server = app.server();
   let channel = server.channel();
   open(app, channel);
   let button = app.button(MountSlot::HeaderActions);
   assert_eq!(button.label(), "Jump To Top");
   button.press();
   let id = channel.id();
   assert_eq!(app.opened(), [format!(
      "discord://-/channels/{}/{id}/{id}",
      server.id()
   )]);
   assert_eq!(app.quiet_jumps(), 1, "the original jumps without a flash");
});

scenario!(jumps_to_the_start_of_a_dm, |app| {
   let dm = app.dm_with(app.user());
   open(app, dm);
   app.button(MountSlot::HeaderActions).press();
   let id = dm.id();
   assert_eq!(app.opened(), [format!(
      "discord://-/channels/@me/{id}/{id}"
   )]);
});

scenario!(has_no_button_outside_a_channel, |app| {
   app.elapse(SEEN);
   let found = catch_unwind(AssertUnwindSafe(|| {
      app.button(MountSlot::HeaderActions).press()
   }));
   assert!(found.is_err(), "a button with no channel open");
});
