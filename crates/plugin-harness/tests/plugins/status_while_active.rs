use phoenix_runtime::gateway;
use plugin_harness::{
   App,
   Change,
   scenario,
};

/// The account signed in.
const ME: u64 = 1;
const ROOM: u64 = 9;
const FRIEND: u64 = 77;

fn voice(app: &App, user: u64, channel: Option<u64>) {
   app.change(Change::Voice { user, channel });
}

fn channel_status(app: &App) {
   let id = gateway::event("VOICE_CHANNEL_STATUS_UPDATE").expect("the build has the event");
   gateway::observe(id, r#"{"id":"9","guild_id":"8","status":"lofi"}"#);
   app.elapse(std::time::Duration::from_millis(50));
}

scenario!(a_voice_channel_sets_do_not_disturb_until_left, |app| {
   app.pick_status("online");
   voice(app, ME, Some(ROOM));
   assert_eq!(app.status(), "dnd");
   voice(app, ME, Some(ROOM + 1));
   assert_eq!(app.status(), "dnd");
   voice(app, ME, None);
   assert_eq!(app.status(), "online");
});

scenario!(others_in_voice_change_nothing, |app| {
   app.pick_status("idle");
   voice(app, FRIEND, Some(ROOM));
   assert_eq!(app.status(), "idle");
   voice(app, FRIEND, None);
   assert_eq!(app.status(), "idle");
});

scenario!(a_status_picked_in_voice_lasts_until_the_next_voice_change, |app| {
   app.pick_status("online");
   voice(app, ME, Some(ROOM));
   app.pick_status("idle");
   assert_eq!(app.status(), "idle");
   app.change(Change::VoiceMuted {
      user:    ME,
      channel: ROOM,
   });
   assert_eq!(app.status(), "dnd");
   voice(app, ME, None);
   assert_eq!(app.status(), "idle");
});

scenario!(a_channel_status_checks_again, |app| {
   app.pick_status("online");
   channel_status(app);
   assert_eq!(app.status(), "online");
   voice(app, ME, Some(ROOM));
   app.pick_status("idle");
   channel_status(app);
   assert_eq!(app.status(), "dnd");
});

scenario!(the_picked_status_is_set_even_over_invisible, |app| {
   app.setting("statusToSet").pick("idle");
   app.pick_status("invisible");
   voice(app, ME, Some(ROOM));
   assert_eq!(app.status(), "idle");
   voice(app, ME, None);
   assert_eq!(app.status(), "invisible");
   assert!(app.raw_requests().is_empty());
});
