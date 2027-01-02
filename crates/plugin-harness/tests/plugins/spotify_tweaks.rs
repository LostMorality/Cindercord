use std::time::Duration;

use phoenix_runtime::Tweak;
use plugin_harness::{
   Api,
   App,
   Change,
   Method,
   scenario,
};
use serde_json::{
   Value,
   json,
};

const PLAYER: &str = "https://api.spotify.com/v1/me/player";
const ACCOUNT: u64 = 1;
const CALL: u64 = 77;

fn player(playing: bool, device: &str, position: u32) -> Value {
   json!({
      "device": {"id": device, "is_active": true},
      "is_playing": playing,
      "progress_ms": position,
      "item": {"type": "track", "id": "song1", "duration_ms": 187_000}
   })
}

fn connects(app: &App) {
   let discord = |path: &str, body: Value| {
      app.reply_with(
         Api::Other {
            method: Method::Get,
            path:   path.to_owned(),
         },
         200,
         &body,
      );
   };
   discord(
      "/users/@me/connections",
      json!([{"type": "spotify", "id": "me", "revoked": false}]),
   );
   discord(
      "/users/@me/connections/spotify/me/access-token",
      json!({"access_token": "tok"}),
   );
   app.web(PLAYER, 200, &player(true, "phone", 61_000));
   app.change(Change::SignedIn);
}

/// Has the phone join the call, or leave it with `None`.
fn phone(app: &App, channel: Option<u64>) {
   app.gateway_event(
      "VOICE_STATE_UPDATE",
      &json!({
         "user_id": ACCOUNT.to_string(),
         "channel_id": channel.map(|channel| channel.to_string()),
         "session_id": "phone",
         "self_mute": false,
         "self_stream": false,
      }),
   );
}

fn reads(app: &App) -> usize {
   app
      .raw_requests()
      .iter()
      .filter(|request| request.url == PLAYER)
      .count()
}

/// Where the player was told to play, oldest first.
fn resumed(app: &App) -> Vec<String> {
   app
      .raw_requests()
      .into_iter()
      .filter(|request| request.method == "PUT")
      .map(|request| request.url.trim_start_matches(PLAYER).to_owned())
      .collect()
}

/// Has the player be `now` and waits until the plugin saw it.
fn shows(app: &App, now: &Value) {
   app.web(PLAYER, 200, now);
   let before = reads(app);
   app.gateway_event("SESSIONS_REPLACE", &json!([]));
   app.wait_until("the player's read", |app| reads(app) > before);
   app.elapse(Duration::from_millis(300));
}

fn plays(app: &App) {
   shows(app, &player(true, "phone", 61_000));
}

fn pauses(app: &App) {
   shows(app, &player(false, "phone", 62_000));
}

/// A call on the phone with Spotify playing.
fn calls(app: &App) {
   connects(app);
   phone(app, Some(CALL));
   app.wait_until("the first read", |app| reads(app) > 0);
}

scenario!(holds_both_tweaks_until_one_is_switched_off, |app| {
   assert_eq!(app.tweaks(), [
      Tweak::SpotifyKeepPlayingInVoice,
      Tweak::SpotifyPremium
   ]);

   app.setting("keepActivityWhenIdle").switch(true);

   assert_eq!(app.tweaks(), [
      Tweak::SpotifyKeepActivityWhenIdle,
      Tweak::SpotifyKeepPlayingInVoice,
      Tweak::SpotifyPremium
   ]);

   app.setting("keepPlayingInVoice").switch(false);

   assert_eq!(app.tweaks(), [
      Tweak::SpotifyKeepActivityWhenIdle,
      Tweak::SpotifyPremium
   ]);

   app.setting("premium").switch(false);

   assert_eq!(app.tweaks(), [Tweak::SpotifyKeepActivityWhenIdle]);
});

scenario!(resumes_once_after_the_phone_paused, |app| {
   calls(app);
   pauses(app);
   assert_eq!(resumed(app), ["/play?device_id=phone"]);
   let told = app
      .raw_requests()
      .into_iter()
      .find(|request| request.method == "PUT")
      .expect("the player was told");
   assert!(
      told
         .headers
         .iter()
         .any(|(name, value)| name.eq_ignore_ascii_case("authorization") && value == "Bearer tok")
   );
   // Still paused, as when Spotify did not take it.
   pauses(app);
   pauses(app);
   assert_eq!(resumed(app).len(), 1);
});

scenario!(respects_a_second_pause_until_it_plays_again, |app| {
   calls(app);
   pauses(app);
   plays(app);
   pauses(app);
   pauses(app);
   assert_eq!(resumed(app).len(), 1);
   plays(app);
   pauses(app);
   assert_eq!(resumed(app).len(), 2);
});

scenario!(a_later_pause_is_the_phones_again, |app| {
   calls(app);
   pauses(app);
   plays(app);
   app.elapse(Duration::from_secs(11));
   plays(app);
   pauses(app);
   assert_eq!(resumed(app).len(), 2);
});

scenario!(asks_nothing_outside_a_call_on_another_device, |app| {
   connects(app);
   app.elapse(Duration::from_secs(2));
   assert_eq!(reads(app), 0);
   app.change(Change::Voice {
      user:    ACCOUNT,
      channel: Some(CALL),
   });
   app.change(Change::Voice {
      user:    ACCOUNT + 1,
      channel: Some(CALL),
   });
   app.elapse(Duration::from_secs(2));
   assert_eq!(reads(app), 0);
   assert!(resumed(app).is_empty());
});

scenario!(asks_nothing_with_the_switch_off, |app| {
   app.setting("resumeOnPhone").switch(false);
   connects(app);
   phone(app, Some(CALL));
   app.elapse(Duration::from_secs(2));
   assert_eq!(reads(app), 0);

   app.setting("resumeOnPhone").switch(true);
   app.wait_until("the first read", |app| reads(app) > 0);
   app.setting("resumeOnPhone").switch(false);
   app.web(PLAYER, 200, &player(false, "phone", 62_000));
   let before = reads(app);
   app.gateway_event("SESSIONS_REPLACE", &json!([]));
   app.elapse(Duration::from_secs(2));
   assert_eq!(reads(app), before);
   assert!(resumed(app).is_empty());
});

scenario!(leaves_a_pause_from_before_or_after_the_call, |app| {
   calls(app);
   phone(app, None);
   app.web(PLAYER, 200, &player(false, "phone", 62_000));
   let before = reads(app);
   app.gateway_event("SESSIONS_REPLACE", &json!([]));
   app.elapse(Duration::from_secs(2));
   assert_eq!(reads(app), before);

   phone(app, Some(CALL));
   app.wait_until("the next call's read", |app| reads(app) > before);
   pauses(app);
   assert!(resumed(app).is_empty());
});

scenario!(leaves_the_end_of_the_music_and_another_device, |app| {
   calls(app);
   shows(app, &player(false, "phone", 0));
   plays(app);
   shows(app, &player(false, "phone", 186_500));
   plays(app);
   shows(app, &player(false, "speaker", 62_000));
   plays(app);
   app.web(PLAYER, 204, &json!(null));
   let before = reads(app);
   app.gateway_event("SESSIONS_REPLACE", &json!([]));
   app.wait_until("the read without a player", |app| reads(app) > before);
   app.elapse(Duration::from_millis(300));
   assert!(resumed(app).is_empty());
});

scenario!(leaves_a_pause_music_controls_made, |app| {
   calls(app);
   phoenix_runtime::save_source(
      "controls",
      r#"// @id cindercord.music-controls
// @permissions ipc
phoenix.ipc.register({
   name: "spotify", version: "1.0.0", access: "public", methods: {}, events: ["paused"],
}).publish("paused", null);"#
         .to_owned(),
   )
   .unwrap();
   app.elapse(Duration::from_millis(300));
   pauses(app);
   assert!(resumed(app).is_empty());
   app.elapse(Duration::from_secs(2));
   plays(app);
   pauses(app);
   assert_eq!(resumed(app).len(), 1);
});
