use std::{
   panic::{
      AssertUnwindSafe,
      catch_unwind,
   },
   time::{
      Duration,
      SystemTime,
      UNIX_EPOCH,
   },
};

use phoenix_runtime::{
   Chosen,
   Control,
   gateway::{
      SendAction,
      observe_send,
   },
};
use plugin_harness::{
   App,
   Change,
   Event,
   scenario,
};

const HOURS_AGO: Duration = Duration::from_secs(2 * 3600);

/// Whether the plugin restarted Discord. The harness lists what a plugin
/// called only when asked for a page that is not open.
fn restarted(app: &App) -> bool {
   let calls = catch_unwind(AssertUnwindSafe(|| {
      let _ = app.page();
   }))
   .expect_err("the plugin opens no page");
   calls
      .downcast_ref::<String>()
      .expect("a formatted panic")
      .lines()
      .any(|call| call == "restart")
}

/// Has Discord tell it is idle since `ago`, or back with `None`.
fn presence(app: &App, ago: Option<Duration>) {
   let since = ago.map_or(0, |ago| {
      (SystemTime::now() - ago)
         .duration_since(UNIX_EPOCH)
         .expect("after 1970")
         .as_millis()
   });
   let (status, afk) = if ago.is_some() { ("idle", true) } else { ("online", false) };
   let frame = format!(
      r#"{{"op":3,"d":{{"status":"{status}","since":{since},"activities":[],"afk":{afk}}}}}"#
   );
   assert!(
      matches!(observe_send(&frame), SendAction::Pass),
      "the presence update was changed"
   );
   app.elapse(Duration::from_millis(300));
}

fn value(app: &App, key: &str) -> Control {
   phoenix_runtime::plugins()
      .into_iter()
      .flat_map(|plugin| plugin.settings)
      .find(|setting| setting.key == key)
      .unwrap_or_else(|| panic!("no setting {key} as {}", app.host()))
      .control
}

fn minutes(app: &App) -> f64 {
   match value(app, "idleMinutes") {
      Control::Slider {
         value, min, max, ..
      } => {
         assert_eq!((min, max), (5.0, 120.0));
         value
      },
      _ => panic!("the minutes are no slider"),
   }
}

scenario!(has_the_original_settings, |app| {
   assert!(matches!(value(app, "isEnabled"), Control::Switch(true)));
   assert_eq!(minutes(app), 30.0);
   app.setting("idleMinutes").number(1.0);
   assert_eq!(minutes(app), 5.0);
   app.setting("idleMinutes").number(500.0);
   assert_eq!(minutes(app), 120.0);
});

scenario!(
   keeps_the_saved_settings,
   storage = None,
   settings = &[
      ("isEnabled", Chosen::Switch(false)),
      ("idleMinutes", Chosen::Number(45.0)),
   ],
   |app| {
      assert!(matches!(value(app, "isEnabled"), Control::Switch(false)));
      assert_eq!(minutes(app), 45.0);
   }
);

// Otherwise it would restart over and over while the user is away.
scenario!(time_away_before_the_start_does_not_count, |app| {
   app.change(Change::SignedIn);
   presence(app, Some(HOURS_AGO));
   assert!(!restarted(app), "restarted right after starting");
   presence(app, None);
   presence(app, Some(Duration::ZERO));
   assert!(!restarted(app), "restarted as Discord went idle");
});

scenario!(stays_through_calls_and_setting_changes, |app| {
   app.change(Change::SignedIn);
   presence(app, Some(HOURS_AGO));
   app.change(Change::Voice {
      user:    app.me(),
      channel: Some(5),
   });
   app.setting("idleMinutes").number(5.0);
   app.change(Change::Voice {
      user:    app.me(),
      channel: None,
   });
   app.setting("isEnabled").switch(false);
   app.setting("isEnabled").switch(true);
   assert!(!restarted(app), "restarted before the time ran out");
});

// None of these may stop the plugin, so it still saves settings after them.
scenario!(survives_odd_frames, |app| {
   for json in [
      "{}",
      r#"{"user":null,"session_id":"session"}"#,
      r#"{"user":{"id":"x"},"session_id":4}"#,
   ] {
      app.gateway_json(Event::Ready, json);
   }
   for d in ["null", "[]", r#"{"since":"soon","afk":3}"#, r#"{"since":-1}"#] {
      let frame = format!(r#"{{"op":3,"d":{d}}}"#);
      assert!(
         matches!(observe_send(&frame), SendAction::Pass),
         "the presence update {d} was changed"
      );
   }
   app.elapse(Duration::from_millis(300));
   assert!(!restarted(app), "restarted over a frame that says nothing");
   app.setting("idleMinutes").number(7.25);
   assert_eq!(minutes(app), 7.25);
});
