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

fn moves(app: &App, user: u64, channel: Option<u64>) {
   app.change(Change::Voice { user, channel });
}

/// Discord answers a join with a voice state and a voice server.
fn join(app: &App) {
   app.change(Change::Voice {
      user:    app.me(),
      channel: Some(500),
   });
   app.gateway_json(Event::VoiceServerUpdate, r#"{"channel_id":"500"}"#);
}

scenario!(times_a_call_from_when_i_join, |app| {
   app.change(Change::SignedIn);
   join(app);

   assert_eq!(app.panel(), None);
   let timer = app.voice_status().expect("the timer is drawn");
   // A slow run can read it a tick late.
   assert!(timer.starts_with("00:0"), "{timer}");
});

scenario!(clears_the_timer_when_i_leave, |app| {
   app.change(Change::SignedIn);
   join(app);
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
   join(app);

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
   join(app);

   let text = app.voice_status().expect("the timer is drawn");
   assert!(text.ends_with('s') && !text.contains(':'), "{text}");
});

scenario!(times_everyone_in_voice_when_asked, |app| {
   let other = app.user().id();
   app.change(Change::SignedIn);
   join(app);
   moves(app, other, Some(500));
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

   moves(app, other, None);
   assert_eq!(timer(app, Decoration::VoiceUser, other), None);
});

scenario!(says_in_the_card_how_long_someone_is_connected, |app| {
   let other = app.user().id();
   app.change(Change::SignedIn);
   moves(app, other, Some(500));

   let (text, _) = timer(app, Decoration::VoiceCard, other).expect("the time is drawn");
   assert!(text.starts_with("In voice for 00:0"), "{text}");

   app.setting("showInHoverCard").switch(false);
   assert_eq!(timer(app, Decoration::VoiceCard, other), None);
});

scenario!(times_a_call_in_a_card_where_the_status_takes_no_text, |app| {
   app.bare_voice();
   app.restart();
   app.change(Change::SignedIn);
   moves(app, app.user().id(), Some(500));
   assert_eq!(app.panel(), None);

   join(app);
   let panel = app.panel().expect("the timer is drawn");
   assert_eq!(panel.title, "In call");
   assert!(panel.subtitle.starts_with("00:0"), "{}", panel.subtitle);

   moves(app, app.me(), None);
   assert_eq!(app.panel(), None);
});

scenario!(times_no_call_that_ran_before_it_was_on, |app| {
   app.change(Change::SignedIn);
   app.change(Change::VoiceMuted {
      user:    app.me(),
      channel: 500,
   });
   app.gateway_json(Event::VoiceServerUpdate, r#"{"guild_id":"7"}"#);
   assert_eq!(app.voice_status(), None);

   app.change(Change::Voice {
      user:    app.me(),
      channel: Some(501),
   });
   let timer = app.voice_status().expect("the next call has a time");
   assert!(timer.starts_with("00:0"), "{timer}");
});

scenario!(times_a_join_whose_voice_server_came_first, |app| {
   app.change(Change::SignedIn);
   app.gateway_json(Event::VoiceServerUpdate, r#"{"channel_id":"500"}"#);
   app.gateway_json(Event::VoiceServerUpdate, r#"{"guild_id":"7"}"#);
   app.change(Change::Voice {
      user:    app.me(),
      channel: Some(500),
   });
   let timer = app.voice_status().expect("the timer is drawn");
   assert!(timer.starts_with("00:0"), "{timer}");
});
