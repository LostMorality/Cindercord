use phoenix_runtime::{
   CommandOutcome,
   gateway::{
      SendAction,
      observe_send,
   },
};
use plugin_harness::{
   Api,
   App,
   Method,
   scenario,
};
use serde_json::{
   Value,
   json,
};

/// Discord tells its gateway what the account plays.
fn plays(activities: &Value) {
   let frame = json!({
      "op": 3,
      "d": {"status": "online", "since": 0, "afk": false, "activities": activities},
   });
   assert!(
      matches!(observe_send(&frame.to_string()), SendAction::Pass),
      "the presence update was changed"
   );
}

fn song() -> Value {
   json!({
      "name": "Spotify",
      "type": 2,
      "party": {"id": "spotify:77"},
      "sync_id": "track1",
      "metadata": {"album_id": "album1", "artist_ids": ["artist1", "artist2"]},
   })
}

fn shares(app: &App, command: &str, typed: &str, message: &str) {
   assert_eq!(
      app.command(command, typed),
      CommandOutcome::Send(message.to_owned())
   );
}

scenario!(shares_the_song_its_album_and_first_artist, |app| {
   plays(&json!([{"name": "A Game", "type": 0}, song()]));

   shares(app, "track", "", "https://open.spotify.com/track/track1");
   shares(app, "album", "", "https://open.spotify.com/album/album1");
   shares(app, "artist", "", "https://open.spotify.com/artist/artist1");
});

scenario!(puts_the_message_before_the_link, |app| {
   plays(&json!([song()]));

   shares(
      app,
      "track",
      "listen to this",
      "listen to this https://open.spotify.com/track/track1",
   );
});

scenario!(sends_nothing_when_nothing_plays, |app| {
   assert_eq!(app.command("track", "hi"), CommandOutcome::Nothing);

   plays(&json!([song()]));
   plays(&json!([{"name": "Another player", "type": 2, "sync_id": "other"}]));
   assert_eq!(app.command("track", ""), CommandOutcome::Nothing);
});

scenario!(sends_nothing_for_a_local_file, |app| {
   plays(&json!([{"name": "Spotify", "type": 2, "id": "spotify:1"}]));

   assert_eq!(app.command("track", ""), CommandOutcome::Nothing);
   assert_eq!(app.command("artist", ""), CommandOutcome::Nothing);
});

scenario!(says_so_when_the_song_names_no_album, |app| {
   plays(&json!([{"type": 2, "party": {"id": "spotify:77"}, "sync_id": "track1"}]));

   shares(app, "track", "", "https://open.spotify.com/track/track1");
   assert_eq!(app.command("album", ""), CommandOutcome::Nothing);
   assert_eq!(app.command("artist", ""), CommandOutcome::Nothing);
});

const PLAYER: &str = "https://api.spotify.com/v1/me/player";

/// Links a Spotify account whose player answers `status` and `player`.
fn connects(app: &App, status: u16, player: &Value) {
   for (path, body) in [
      (
         "/users/@me/connections",
         json!([
            {"type": "steam", "id": "1"}, {"type": "spotify", "id": "me", "revoked": false}
         ]),
      ),
      (
         "/users/@me/connections/spotify/me/access-token",
         json!({"access_token": "tok"}),
      ),
   ] {
      app.reply_with(
         Api::Other {
            method: Method::Get,
            path:   path.to_owned(),
         },
         200,
         &body,
      );
   }
   app.web(PLAYER, status, player);
}

fn player(id: &Value, playing: bool) -> Value {
   json!({
      "is_playing": playing,
      "item": {
         "type": "track",
         "id": id,
         "album": {"id": "album2"},
         "artists": [{"id": "artist3"}, {"id": "artist4"}],
      },
   })
}

scenario!(asks_spotify_before_any_status_is_sent, |app| {
   connects(app, 200, &player(&json!("track2"), true));

   shares(app, "track", "hi", "hi https://open.spotify.com/track/track2");
   shares(app, "album", "", "https://open.spotify.com/album/album2");
   shares(app, "artist", "", "https://open.spotify.com/artist/artist3");
});

scenario!(a_player_at_rest_or_a_local_file_sends_nothing, |app| {
   plays(&json!([song()]));
   connects(app, 200, &player(&json!("track2"), false));
   assert_eq!(app.command("track", ""), CommandOutcome::Nothing);

   connects(app, 200, &player(&Value::Null, true));
   assert_eq!(app.command("track", ""), CommandOutcome::Nothing);
});

scenario!(the_status_stands_in_for_a_player_that_fails, |app| {
   plays(&json!([song()]));
   connects(app, 429, &Value::Null);

   shares(app, "track", "", "https://open.spotify.com/track/track1");
   shares(app, "track", "", "https://open.spotify.com/track/track1");
   assert_eq!(app.fetched().len(), 1, "Spotify was asked again at once");
});
