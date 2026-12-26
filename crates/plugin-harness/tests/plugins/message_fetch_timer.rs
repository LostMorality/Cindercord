use std::{
   panic::{
      AssertUnwindSafe,
      catch_unwind,
   },
   time::Duration,
};

use phoenix_runtime::{
   MountSlot,
   Surface,
};
use plugin_harness::{
   App,
   Read,
   scenario,
};
use serde_json::{
   Value,
   json,
};

/// Longer than the plugin takes to see that another channel is open.
const SEEN: Duration = Duration::from_millis(700);

fn loads(app: &App, channel: u64) {
   let _: Value = app.reads(Read::Messages { channel }, &json!([]));
}

fn label(app: &App) -> String {
   app.button(MountSlot::ComposerActions).label().to_owned()
}

fn nothing_shown(app: &App) -> bool {
   catch_unwind(AssertUnwindSafe(|| label(app))).is_err()
}

scenario!(shows_how_long_a_channel_took, |app| {
   let channel = app.dm().open();
   app.elapse(SEEN);
   loads(app, channel.id());

   let first = label(app);
   let took: u64 = first
      .strip_suffix("ms")
      .and_then(|took| took.parse().ok())
      .unwrap_or_else(|| panic!("no time in {first:?}"));
   assert!((1..10_000).contains(&took), "{took}");

   app.elapse(SEEN);
   loads(app, channel.id());
   assert_eq!(label(app), first, "only the first load of a channel counts");
});

scenario!(leaves_channels_that_are_not_open_alone, |app| {
   let other = app.dm();
   let _open = app.dm().open();
   app.elapse(SEEN);
   loads(app, other.id());
   assert!(nothing_shown(app));
});

scenario!(comes_back_with_its_channel, |app| {
   let first = app.dm().open();
   app.elapse(SEEN);
   loads(app, first.id());
   let time = label(app);

   let second = app.dm().open();
   app.elapse(Duration::from_millis(1500));
   loads(app, second.id());
   assert_ne!(label(app), time);

   let _first = first.open();
   app.elapse(SEEN);
   assert_eq!(label(app), time);
});

scenario!(says_whole_seconds_without_milliseconds, |app| {
   app.setting("showMs").switch(false);
   let quick = app.dm().open();
   app.elapse(Duration::from_millis(300));
   loads(app, quick.id());
   assert!(nothing_shown(app), "zero seconds are left out");

   let slow = app.dm().open();
   app.elapse(Duration::from_millis(1200));
   loads(app, slow.id());
   assert_eq!(label(app), "1s");
});

scenario!(the_icon_can_be_turned_off, |app| {
   app.setting("showIcon").switch(false);
   let channel = app.dm().open();
   app.elapse(SEEN);
   loads(app, channel.id());
   assert!(nothing_shown(app));

   app.setting("showIcon").switch(true);
   assert!(label(app).ends_with("ms"));
});

scenario!(the_time_sits_beside_the_icon_where_it_can, |app| {
   app.offers(Surface::Composer);
   let channel = app.dm().open();
   app.elapse(SEEN);
   loads(app, channel.id());
   let time = app.button_text().expect("the time is beside the icon");
   assert!(time.ends_with("ms"), "{time}");
   assert_ne!(label(app), time, "there is one button, with the tooltip");
});
