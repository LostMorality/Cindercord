use std::time::Duration;

use phoenix_runtime::Decoration;
use plugin_harness::{
   App,
   Change,
   Event,
   scenario,
};

const FRIEND: u64 = 77;

fn voice(app: &App, user: u64, channel: Option<u64>) {
   app.change(Change::Voice { user, channel });
}

/// The lines on `user`'s profile, top first.
fn profile(app: &App, user: u64) -> Vec<String> {
   app.decorations(Decoration::ProfileSection, user)
      .into_iter()
      .map(|line| line.pieces.into_iter().map(|piece| piece.text).collect())
      .collect()
}

/// The seconds on `user`'s profile, under a minute.
fn seconds(app: &App, user: u64) -> u64 {
   profile(app, user)
      .last()
      .and_then(|time| time.strip_suffix('s')?.parse().ok())
      .unwrap_or(0)
}

scenario!(strangers_have_no_voice_time, |app| {
   assert!(profile(app, FRIEND).is_empty());
});

scenario!(
   saved_times_show_as_the_original_writes_them,
   storage = Some(r#"{"VoiceStats_totals":{"77":3725,"78":65,"79":5,"80":0,"81":3600}}"#),
   |app| {
      assert_eq!(profile(app, 77), ["Voice Time", "1h 2m 5s"]);
      assert_eq!(profile(app, 78), ["Voice Time", "1m 5s"]);
      assert_eq!(profile(app, 79), ["Voice Time", "5s"]);
      assert!(profile(app, 80).is_empty());
      assert_eq!(profile(app, 81), ["Voice Time", "1h 0m 0s"]);
   }
);

scenario!(the_time_has_a_microphone, storage = Some(r#"{"VoiceStats_totals":{"77":5}}"#), |app| {
   let lines = app.decorations(Decoration::ProfileSection, FRIEND);
   let icons = lines
      .iter()
      .map(|line| line.pieces.iter().map(|piece| piece.icons.len()).sum::<usize>())
      .collect::<Vec<_>>();
   assert_eq!(icons, [0, 1]);
});

scenario!(people_already_in_the_call_count_from_your_join, |app| {
   voice(app, FRIEND, Some(500));
   app.elapse(Duration::from_millis(1200));
   assert!(profile(app, FRIEND).is_empty(), "counted before you joined");
   voice(app, app.me(), Some(500));
   app.elapse(Duration::from_millis(1200));
   assert_eq!(seconds(app, FRIEND), 1);
   assert!(profile(app, app.me()).is_empty(), "you have a voice time with yourself");
});

scenario!(leaving_stops_the_time_and_keeps_it, |app| {
   voice(app, app.me(), Some(500));
   voice(app, FRIEND, Some(500));
   app.elapse(Duration::from_millis(1200));
   voice(app, FRIEND, None);
   app.elapse(Duration::from_millis(1200));
   assert_eq!(seconds(app, FRIEND), 1);
   app.restart();
   assert_eq!(seconds(app, FRIEND), 1, "the time was not saved");
});

scenario!(your_own_leave_ends_every_session, |app| {
   voice(app, app.me(), Some(500));
   voice(app, FRIEND, Some(500));
   voice(app, 78, Some(500));
   app.elapse(Duration::from_millis(1200));
   voice(app, app.me(), None);
   app.elapse(Duration::from_millis(1200));
   assert_eq!((seconds(app, FRIEND), seconds(app, 78)), (1, 1));
});

scenario!(moving_counts_only_the_new_channel, |app| {
   voice(app, FRIEND, Some(500));
   voice(app, 78, Some(501));
   voice(app, app.me(), Some(500));
   voice(app, app.me(), Some(501));
   app.elapse(Duration::from_millis(1200));
   assert!(profile(app, FRIEND).is_empty());
   assert_eq!(seconds(app, 78), 1);
});

scenario!(other_channels_do_not_count, |app| {
   voice(app, app.me(), Some(500));
   voice(app, FRIEND, Some(501));
   app.elapse(Duration::from_millis(1200));
   assert!(profile(app, FRIEND).is_empty());
});

scenario!(muting_does_not_restart_a_session, |app| {
   voice(app, app.me(), Some(500));
   voice(app, FRIEND, Some(500));
   app.elapse(Duration::from_millis(700));
   app.change(Change::VoiceMuted {
      user:    FRIEND,
      channel: 500,
   });
   app.change(Change::VoiceMuted {
      user:    app.me(),
      channel: 500,
   });
   app.elapse(Duration::from_millis(700));
   assert_eq!(seconds(app, FRIEND), 1);
});

scenario!(callers_listed_at_login_count, |app| {
   let states = format!(
      r#"{{"guilds":[{{"id":"9","voice_states":[{{"user_id":"{}","channel_id":"500"}},{{"user_id":"77","channel_id":"500"}},{{"user_id":"78","channel_id":"501"}}]}}]}}"#,
      app.me()
   );
   app.gateway_json(Event::ReadySupplemental, &states);
   app.elapse(Duration::from_millis(1200));
   assert_eq!(seconds(app, FRIEND), 1);
   assert!(profile(app, 78).is_empty());
});

scenario!(an_open_profile_keeps_counting, |app| {
   voice(app, app.me(), Some(500));
   voice(app, FRIEND, Some(500));
   app.elapse(Duration::from_millis(1100));
   let before = seconds(app, FRIEND);
   app.elapse(Duration::from_millis(1100));
   assert!(seconds(app, FRIEND) > before);
});

scenario!(unreadable_storage_starts_empty, storage = Some(r#"{"VoiceStats_totals":[1,"x"]}"#), |app| {
   assert!(profile(app, FRIEND).is_empty());
});

scenario!(a_saved_time_grows_with_the_next_call, storage = Some(r#"{"VoiceStats_totals":{"77":40}}"#), |app| {
   voice(app, app.me(), Some(500));
   voice(app, FRIEND, Some(500));
   app.elapse(Duration::from_millis(1200));
   voice(app, app.me(), None);
   assert_eq!(seconds(app, FRIEND), 41);
   app.restart();
   assert_eq!(seconds(app, FRIEND), 41, "the total was not saved");
});

scenario!(turned_on_during_a_call_it_counts_at_once, |app| {
   app.turn(false);
   voice(app, FRIEND, Some(500));
   voice(app, 78, Some(501));
   voice(app, app.me(), Some(500));
   app.turn(true);
   app.elapse(Duration::from_millis(1200));
   assert_eq!(seconds(app, FRIEND), 1);
   assert!(profile(app, 78).is_empty());
});

scenario!(a_call_on_another_device_at_the_start_does_not_count, |app| {
   app.turn(false);
   app.change(Change::SignedIn);
   let me = app.me();
   let phone = |channel: &str| {
      let state = format!(r#"{{"user_id":"{me}","channel_id":{channel},"session_id":"phone"}}"#);
      app.gateway_json(Event::VoiceStateUpdate, &state);
   };
   phone("500");
   voice(app, FRIEND, Some(500));
   app.turn(true);
   voice(app, 78, Some(500));
   app.elapse(Duration::from_millis(1200));
   assert!(profile(app, FRIEND).is_empty());
   phone("null");
   phone("500");
   app.elapse(Duration::from_millis(1200));
   assert_eq!(seconds(app, FRIEND), 1);
});

scenario!(turning_it_off_saves_the_call_going_on, |app| {
   voice(app, app.me(), Some(500));
   voice(app, FRIEND, Some(500));
   app.elapse(Duration::from_millis(2100));
   app.turn(false);
   app.turn(true);
   assert_eq!(seconds(app, FRIEND), 2);
});

scenario!(
   the_microphone_stays_off_the_panel_by_a_direct_message,
   storage = Some(r#"{"VoiceStats_totals":{"77":65}}"#),
   |app| {
      let drawn = app.decorations(Decoration::ProfileSection, FRIEND);
      let time = drawn.last().expect("the time is drawn");
      let shape = time
         .pieces
         .iter()
         .map(|piece| (piece.text.as_str(), piece.icons.len()))
         .collect::<Vec<_>>();
      assert_eq!(shape, [("", 1), ("1m 5s", 0)]);
      let cards = |at: usize| time.pieces[at].detail.cards.as_deref();
      assert_eq!(cards(0), Some(&["popout".to_owned(), "modal".to_owned()][..]));
      assert_eq!(cards(1), None);
   }
);
