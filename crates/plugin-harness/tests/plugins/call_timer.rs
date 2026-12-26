use phoenix_runtime::Decoration;
use plugin_harness::{
   App,
   Change,
   Event,
   scenario,
};

/// The text and the tooltip of what the plugin draws at `spot` for `user`.
fn timer(app: &App, spot: Decoration, user: u64) -> Option<(String, Option<String>)> {
   let drawn = app.decorations(spot, user);
   let piece = drawn.first()?.pieces.first()?;
   Some((piece.text.clone(), piece.detail.tooltip.clone()))
}

fn join(app: &App, user: u64, channel: Option<u64>) {
   app.change(Change::Voice { user, channel });
}

scenario!(times_a_call_from_when_i_join, |app| {
   app.change(Change::SignedIn);
   app.change(Change::Voice {
      user:    app.me(),
      channel: Some(500),
   });

   assert_eq!(app.panel(), None);
   let timer = app.voice_status().expect("the timer is drawn");
   // A slow run can read it a tick late.
   assert!(timer.starts_with("00:0"), "{timer}");
});

scenario!(clears_the_timer_when_i_leave, |app| {
   app.change(Change::SignedIn);
   app.change(Change::Voice {
      user:    app.me(),
      channel: Some(500),
   });
   app.change(Change::Voice {
      user:    app.me(),
      channel: None,
   });

   assert_eq!(app.voice_status(), None);
});

scenario!(ignores_someone_else_joining, |app| {
   let other = app.user();

   app.change(Change::SignedIn);
   app.change(Change::Voice {
      user:    other.id(),
      channel: Some(500),
   });

   assert_eq!(app.voice_status(), None);
});

scenario!(keeps_timing_after_another_account_sends_ready, |app| {
   app.change(Change::SignedIn);
   app.gateway_json(
      Event::Ready,
      r#"{"user":{"id":"42"},"session_id":"other-account"}"#,
   );
   app.change(Change::Voice {
      user:    app.me(),
      channel: Some(500),
   });

   let timer = app.voice_status().expect("the timer is drawn");
   assert!(timer.starts_with("00:0"), "{timer}");

   app.gateway_json(
      Event::VoiceStateUpdate,
      &format!(
         r#"{{"user_id":"{}","channel_id":"500","session_id":"other-device"}}"#,
         app.me()
      ),
   );
   assert_eq!(app.voice_status(), None);
});

scenario!(writes_the_time_out_when_asked, |app| {
   app.change(Change::SignedIn);
   app.setting("format").pick("human");
   join(app, app.me(), Some(500));

   let text = app.voice_status().expect("the timer is drawn");
   assert!(text.ends_with('s') && !text.contains(':'), "{text}");
});

scenario!(times_everyone_in_voice_when_asked, |app| {
   let other = app.user().id();
   app.change(Change::SignedIn);
   join(app, app.me(), Some(500));
   join(app, other, Some(500));
   assert_eq!(timer(app, Decoration::VoiceUser, other), None);

   app.setting("allCallTimers").switch(true);
   assert_eq!(
      timer(app, Decoration::VoiceUser, other),
      Some((String::new(), Some("00:00".to_owned())))
   );
   assert_eq!(timer(app, Decoration::VoiceUser, app.me()), None);

   app.setting("trackSelf").switch(true);
   assert!(timer(app, Decoration::VoiceUser, app.me()).is_some());

   app.setting("showWithoutHover").switch(true);
   assert_eq!(
      timer(app, Decoration::VoiceUser, other),
      Some(("00:00".to_owned(), None))
   );

   app.setting("showSeconds").switch(true);
   let (text, _) = timer(app, Decoration::VoiceUser, other).expect("the timer is drawn");
   assert!(text.starts_with("00:0"), "{text}");

   join(app, other, None);
   assert_eq!(timer(app, Decoration::VoiceUser, other), None);
});

scenario!(says_in_the_card_how_long_someone_is_connected, |app| {
   let other = app.user().id();
   app.change(Change::SignedIn);
   join(app, other, Some(500));

   let (text, _) = timer(app, Decoration::VoiceCard, other).expect("the time is drawn");
   assert!(text.starts_with("In voice for 00:0"), "{text}");

   app.setting("showInHoverCard").switch(false);
   assert_eq!(timer(app, Decoration::VoiceCard, other), None);
});

scenario!(times_a_call_in_a_card_where_the_status_takes_no_text, |app| {
   app.bare_voice();
   app.restart();
   app.change(Change::SignedIn);
   join(app, app.user().id(), Some(500));
   assert_eq!(app.panel(), None);

   join(app, app.me(), Some(500));
   let panel = app.panel().expect("the timer is drawn");
   assert_eq!(panel.title, "In call");
   assert!(panel.subtitle.starts_with("00:0"), "{}", panel.subtitle);

   join(app, app.me(), None);
   assert_eq!(app.panel(), None);
});
