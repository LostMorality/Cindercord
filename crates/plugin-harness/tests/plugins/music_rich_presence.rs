use std::time::Duration;

use phoenix_runtime::{
   Chosen,
   Control,
   gateway::{
      SendAction,
      observe_send,
   },
};
use plugin_harness::{
   Api,
   App,
   Event,
   Method,
   scenario,
};
use serde_json::{
   Value,
   json,
};

const APP: &str = "1108588077900898414";
const LASTFM: &str = "https://ws.audioscrobbler.com/2.0/";
const PAGE: &str = "https://www.last.fm/user/tester/partial/recenttracks";
const PLAYING_NOW: &str = "https://api.listenbrainz.org/1/user/tester/playing-now";

fn text(value: &str) -> Chosen {
   Chosen::Text(value.to_owned())
}

/// The presence update the client sends with `activities` in it, as the
/// plugin leaves it.
fn sent(activities: &Value) -> Vec<Value> {
   let frame = json!({"op": 3, "d": {"status": "online", "since": 0, "afk": false, "activities": activities}});
   let frame = match observe_send(&frame.to_string()) {
      SendAction::Pass => frame,
      SendAction::Replace(frame) => serde_json::from_str(&frame).expect("the frame is JSON"),
      SendAction::Drop => panic!("the presence update was dropped"),
   };
   assert_eq!(frame["d"]["status"], "online", "the status got lost");
   frame["d"]["activities"].as_array().expect("activities").clone()
}

fn shown() -> Option<Value> {
   sent(&json!([])).pop()
}

fn discord_assets(app: &App) {
   app.reply_with(
      Api::Other {
         method: Method::Get,
         path:   format!("/oauth2/applications/{APP}/assets"),
      },
      200,
      &json!([
         {"id": "11", "name": "lastfm-small"},
         {"id": "12", "name": "lastfm-large"},
         {"id": "13", "name": "placeholder"},
         {"id": "14", "name": "listenbrainz-small"},
         {"id": "15", "name": "listenbrainz-large"}
      ]),
   );
   app.reply_with(
      Api::Other {
         method: Method::Post,
         path:   format!("/applications/{APP}/external-assets"),
      },
      200,
      &json!([{"external_asset_path": "external/cover"}]),
   );
}

fn asked_assets(app: &App) -> Vec<String> {
   app.raw_requests()
      .into_iter()
      .filter(|request| request.url.ends_with("/external-assets"))
      .map(|request| String::from_utf8_lossy(&request.body).into_owned())
      .collect()
}

fn api_track(album: &str, image: &str) -> Value {
   json!({"recenttracks": {"track": [{
      "@attr": {"nowplaying": "true"},
      "name": "A \"Song\"",
      "artist": {"#text": "AC/DC"},
      "album": {"#text": album},
      "url": "https://www.last.fm/music/AC%2FDC/_/A",
      "image": [
         {"size": "small", "#text": "https://img.test/s.jpg"},
         {"size": "large", "#text": image}
      ]
   }]}})
}

fn plays(app: &App, album: &str, image: &str) {
   discord_assets(app);
   app.web(LASTFM, 200, &api_track(album, image));
   app.restart();
}

fn control(key: &str) -> Option<Control> {
   phoenix_runtime::plugins()
      .into_iter()
      .find(|plugin| plugin.name == "music-rich-presence")?
      .settings
      .into_iter()
      .find(|setting| setting.key == key)
      .map(|setting| setting.control)
}

scenario!(the_song_joins_the_presence, storage = None, settings = &[
   ("username", text("tester")),
   ("apiKey", text("somekey"))
], |app| {
   plays(app, "An Album", "https://img.test/l.jpg");
   let url = format!(
      "{LASTFM}?method=user.getrecenttracks&api_key=somekey&user=tester&limit=1&format=json"
   );
   assert!(app.fetched().contains(&url), "fetched {:?}", app.fetched());
   let game = json!({"name": "Game", "type": 0, "application_id": "5"});
   let activities = sent(&json!([game]));
   assert_eq!(activities.len(), 2);
   assert_eq!(activities[0], game);
   assert_eq!(activities[1], json!({
      "application_id": APP,
      "name": "some music",
      "details": "A \"Song\"",
      "state": "AC/DC",
      "status_display_type": 1,
      "assets": {
         "large_image": "mp:external/cover",
         "large_text": "An Album",
         "large_url": "https://www.last.fm/music/AC%2FDC/An%20Album",
         "small_image": "11",
         "small_text": "lastfm"
      },
      "metadata": {"button_urls": []},
      "type": 0,
      "flags": 1,
      "details_url": "https://www.last.fm/music/AC%2FDC/_/A",
      "state_url": "https://www.last.fm/music/AC%2FDC"
   }));
   assert_eq!(asked_assets(app), [r#"{"urls":["https://img.test/l.jpg"]}"#]);
});

scenario!(every_choice_shapes_the_activity, storage = None, settings = &[
   ("username", text("tester")),
   ("apiKey", text("somekey")),
   ("shareUsername", Chosen::Switch(true)),
   ("clickableLinks", Chosen::Switch(false)),
   ("statusName", text("{title} by {artist} on {album}")),
   ("statusDisplayType", text("track")),
   ("useListeningStatus", Chosen::Switch(true)),
   ("missingArt", text("placeholder")),
   ("showLogo", Chosen::Switch(false)),
   ("showAlbumCover", Chosen::Switch(false))
], |app| {
   plays(app, "An Album", "https://img.test/l.jpg");
   assert_eq!(shown().expect("the song shows"), json!({
      "application_id": APP,
      "name": "A \"Song\" by AC/DC on An Album",
      "details": "A \"Song\"",
      "state": "AC/DC",
      "status_display_type": 2,
      "assets": {"large_image": "13", "large_text": "An Album"},
      "buttons": ["Last.FM Profile"],
      "metadata": {"button_urls": ["https://www.last.fm/user/tester"]},
      "type": 2,
      "flags": 1
   }));
   assert!(asked_assets(app).is_empty(), "a hidden cover went to Discord");
   for (format, name) in [
      ("artist-first", "AC/DC - A \"Song\""),
      ("song-first", "A \"Song\" - AC/DC"),
      ("artist", "AC/DC"),
      ("song", "A \"Song\""),
      ("album", "An Album"),
      ("service-name", "A \"Song\" by AC/DC on An Album"),
   ] {
      app.setting("nameFormat").pick(format);
      app.restart();
      assert_eq!(shown().expect("the song shows")["name"], name, "{format}");
   }
});

scenario!(missing_art_shows_the_logo, storage = None, settings = &[
   ("username", text("tester")),
   ("apiKey", text("somekey")),
   ("nameFormat", text("album"))
], |app| {
   plays(app, "", "https://img.test/2a96cbd8b46e442fc41c2b86b821562f.png");
   let song = shown().expect("the song shows");
   assert_eq!(song["assets"], json!({"large_image": "12"}));
   assert_eq!(song["name"], "some music", "no album falls back to the custom text");
});

const HTML: &str = r##"<!-- <table class="chartlist"> --><table class="x chartlist"><tbody>
<tr class="chartlist-row chartlist-row--now-scrobbling" data-x='a>b'>
<td class="chartlist-image"><a href="/music/Tom+&amp;+Jerry/Al" class="cover-art"><img src="https://img.test/i/u/64s/abc.jpg" alt="Al &quot;b&quot;" loading="lazy"/></a></td>
<td class="chartlist-name"><span><a href="/music/Tom+&amp;+Jerry/_/It" title="It&#39;s">It's</a></span></td>
<td class="chartlist-artist"><a href="/music/Tom+&amp;+Jerry" title="Tom &amp; Jerry">Tom</a></td></tr>
<tr class="chartlist-row"><td class="chartlist-name"><a href="/old" title="Old">Old</a></td></tr></tbody></table>"##;

scenario!(a_refused_key_reads_the_profile_page, storage = None, settings = &[
   ("username", text("tester")),
   ("apiKey", text("somekey"))
], |app| {
   discord_assets(app);
   app.web(LASTFM, 403, &json!({"error": 10}));
   app.page_at(PAGE, HTML);
   app.restart();
   let song = shown().expect("the song shows");
   assert_eq!(song["details"], "It's");
   assert_eq!(song["state"], "Tom & Jerry");
   assert_eq!(song["details_url"], "https://www.last.fm/music/Tom+&+Jerry/_/It");
   assert_eq!(song["state_url"], "https://www.last.fm/music/Tom+&+Jerry");
   assert_eq!(song["assets"]["large_text"], "Al \"b\"");
   assert_eq!(song["assets"]["large_url"], "https://www.last.fm/music/Tom+&+Jerry/Al");
   assert_eq!(asked_assets(app), [r#"{"urls":["https://img.test/i/u/174s/abc.jpg"]}"#]);
   let page = app.raw_requests().into_iter().rfind(|request| request.url == PAGE);
   assert!(
      page.is_some_and(|page| page.headers.iter().any(|(name, _)| name == "cookie")),
      "the page was asked for without the browser headers"
   );
});

scenario!(only_a_playing_song_shows, storage = None, settings = &[
   ("username", text("tester"))
], |app| {
   discord_assets(app);
   app.page_at(PAGE, &HTML.replace("--now-scrobbling", ""));
   app.restart();
   assert_eq!(shown(), None);
   app.page_at(PAGE, "<html>503</html>");
   app.restart();
   assert_eq!(shown(), None);
});

scenario!(a_private_profile_is_not_scraped, storage = None, settings = &[
   ("username", text("tester")),
   ("apiKey", text("somekey"))
], |app| {
   app.web(LASTFM, 403, &json!({"error": 17, "message": "Login required"}));
   app.page_at(PAGE, HTML);
   app.restart();
   assert_eq!(shown(), None);
   assert!(!app.fetched().iter().any(|url| url == PAGE), "the page was scraped");
});

scenario!(other_music_hides_the_song, storage = None, settings = &[
   ("username", text("tester")),
   ("apiKey", text("somekey"))
], |app| {
   plays(app, "An Album", "https://img.test/l.jpg");
   let spotify = json!({"name": "Spotify", "type": 2, "id": "spotify:1"});
   assert_eq!(sent(&json!([spotify])), [spotify.clone()]);
   assert!(shown().is_some(), "the song stayed hidden after Spotify stopped");
   app.gateway_json(
      Event::Ready,
      &json!({"sessions": [{"session_id": "a", "activities": [spotify]}]}).to_string(),
   );
   assert_eq!(shown(), None, "Spotify on another device didn't hide the song");
   app.setting("hideWithSpotify").switch(false);
   assert!(shown().is_some());
});

scenario!(any_activity_hides_the_song_when_asked, storage = None, settings = &[
   ("username", text("tester")),
   ("apiKey", text("somekey")),
   ("hideWithActivity", Chosen::Switch(true))
], |app| {
   plays(app, "An Album", "https://img.test/l.jpg");
   let custom = json!({"name": "Custom Status", "type": 4, "state": "hi"});
   assert_eq!(sent(&json!([custom])).len(), 2, "a custom status hid the song");
   let ours = json!({"name": "x", "type": 0, "application_id": APP});
   assert_eq!(sent(&json!([ours])).len(), 2, "its own activity hid the song");
   let game = json!({"name": "Game", "type": 0, "application_id": "5"});
   assert_eq!(sent(&json!([game])), [game]);
});

scenario!(the_refresh_marker_never_goes_out, |app| {
   let marker = json!({"name": "x", "type": 0, "details": "presence-refresh"});
   let game = json!({"name": "Game", "type": 0});
   assert_eq!(sent(&json!([marker, game])), [game]);
   assert!(app.fetched().is_empty(), "it fetched without a username");
});

scenario!(the_song_follows_the_scrobbler, storage = None, settings = &[
   ("username", text("tester")),
   ("apiKey", text("somekey"))
], |app| {
   plays(app, "An Album", "https://img.test/l.jpg");
   assert!(shown().is_some());
   app.web(LASTFM, 200, &json!({"recenttracks": {"track": [{"name": "Old"}]}}));
   app.elapse(Duration::from_secs(17));
   assert_eq!(shown(), None, "the song outlived its end");
});

scenario!(an_answer_without_sense_keeps_the_song, storage = None, settings = &[
   ("username", text("tester")),
   ("apiKey", text("somekey"))
], |app| {
   plays(app, "An Album", "https://img.test/l.jpg");
   let song = shown();
   assert!(song.is_some());
   let asked = app.fetched().len();
   app.page_at(LASTFM, "<html>oops</html>");
   app.elapse(Duration::from_secs(17));
   assert!(app.fetched().len() > asked, "it stopped asking");
   assert_eq!(shown(), song, "a garbled answer took the song down");
   app.web(LASTFM, 200, &json!({"error": 6, "message": "User not found"}));
   app.elapse(Duration::from_secs(17));
   assert_eq!(shown(), None, "the song outlived an error from Last.fm");
});

scenario!(the_song_ends_without_a_username, storage = None, settings = &[
   ("username", text("tester")),
   ("apiKey", text("somekey"))
], |app| {
   plays(app, "An Album", "https://img.test/l.jpg");
   assert!(shown().is_some());
   app.setting("username").text("");
   app.elapse(Duration::from_secs(17));
   assert_eq!(shown(), None, "the song outlived its username");
});

scenario!(a_presence_that_failed_to_send_is_asked_for_again, storage = None, settings = &[
   ("username", text("tester")),
   ("apiKey", text("somekey"))
], |app| {
   plays(app, "An Album", "https://img.test/l.jpg");
   let asked = app.presence_asks();
   assert!(asked > 0, "it never asked");
   app.elapse(Duration::from_secs(17));
   assert!(app.presence_asks() > asked, "it gave up");
});

fn listen(app: &App, info: &Value) {
   app.web(PLAYING_NOW, 200, &json!({"payload": {"listens": [{
      "playing_now": true,
      "track_metadata": {
         "track_name": "Song!",
         "artist_name": "Band",
         "release_name": "Second",
         "additional_info": info
      }
   }]}}));
}

scenario!(listenbrainz_ids_link_directly, storage = None, settings = &[
   ("username", text("tester")),
   ("scrobblerBackend", text("listenbrainz")),
   ("shareUsername", Chosen::Switch(true)),
   ("nameFormat", text("service-name"))
], |app| {
   discord_assets(app);
   listen(app, &json!({
      "recording_mbid": "rec", "release_mbid": "rel", "release_group_mbid": "grp",
      "artist_mbids": ["art"], "submission_client": "Player"
   }));
   app.web("https://coverartarchive.org/release/rel", 404, &json!({}));
   app.web("https://coverartarchive.org/release-group/grp", 200, &json!({
      "images": [{"thumbnails": {"large": "https://img.test/caa.jpg"}}]
   }));
   app.restart();
   let song = shown().expect("the song shows");
   assert_eq!(song["name"], "Player");
   assert_eq!(song["details_url"], "https://listenbrainz.org/track/rec");
   assert_eq!(song["state_url"], "https://listenbrainz.org/artist/art");
   assert_eq!(song["buttons"], json!(["ListenBrainz Profile"]));
   assert_eq!(song["metadata"]["button_urls"], json!(["https://listenbrainz.org/user/tester"]));
   assert_eq!(song["assets"], json!({
      "large_image": "mp:external/cover",
      "large_text": "Second",
      "large_url": "https://listenbrainz.org/release/rel",
      "small_image": "14",
      "small_text": "listenbrainz"
   }));
   assert_eq!(asked_assets(app), [r#"{"urls":["https://img.test/caa.jpg"]}"#]);
});

scenario!(untagged_songs_are_searched, storage = None, settings = &[
   ("username", text("tester")),
   ("scrobblerBackend", text("listenbrainz"))
], |app| {
   discord_assets(app);
   listen(app, &json!({"isrc": "US1", "origin_url": "https://www.youtube.com/watch?v=abc-DEF_1"}));
   app.web("https://musicbrainz.org/ws/2/recording/", 200, &json!({"recordings": []}));
   app.restart();
   let searches = app
      .fetched()
      .into_iter()
      .filter(|url| url.contains("musicbrainz.org"))
      .collect::<Vec<_>>();
   assert_eq!(searches, [
      "https://musicbrainz.org/ws/2/recording/?fmt=json&limit=1&query=isrc%3AUS1",
      "https://musicbrainz.org/ws/2/recording/?fmt=json&limit=1&query=artist%3A%22Band%22%20AND%20recording%3A%22Song%5C!%22%20AND%20release%3A%22Second%22",
   ]);
   assert_eq!(asked_assets(app), [
      r#"{"urls":["https://i.ytimg.com/vi/abc-DEF_1/maxresdefault.jpg"]}"#
   ]);
   let song = shown().expect("the song shows");
   assert_eq!(song.get("details_url"), None);

   app.web("https://musicbrainz.org/ws/2/recording/", 200, &json!({"recordings": [{
      "id": "rec",
      "artist-credit": [{"artist": {"id": "art"}}],
      "releases": [
         {"id": "r1", "title": "First"},
         {"id": "r2", "title": "Second", "release-group": {"id": "g2"}}
      ]
   }]}));
   app.restart();
   let song = shown().expect("the song shows");
   assert_eq!(song["details_url"], "https://listenbrainz.org/track/rec/");
   assert_eq!(song["state_url"], "https://listenbrainz.org/artist/art/");
   assert_eq!(song["assets"]["large_url"], "https://listenbrainz.org/release/r2/");
   assert_eq!(song["assets"]["large_text"], "Second");
});

scenario!(links_follow_the_scrobbler, storage = None, settings = &[
   ("username", text("tester")),
   ("scrobblerBackend", text("listenbrainz-compatible")),
   ("instanceBaseURL", text("https://lb.test")),
   ("instanceAPIBaseUrl", text("https://api.lb.test"))
], |app| {
   discord_assets(app);
   let playing = json!({"payload": {"listens": [{
      "playing_now": true,
      "track_metadata": {"track_name": "S", "artist_name": "B"}
   }]}});
   app.web("https://api.lb.test/1/user/tester/playing-now", 200, &playing);
   app.web(PLAYING_NOW, 200, &playing);
   app.web("https://musicbrainz.org/ws/2/recording/", 200, &json!({"recordings": [{"id": "rec"}]}));
   app.restart();
   assert_eq!(shown().expect("the song shows")["details_url"], "https://lb.test/track/rec/");
   app.setting("scrobblerBackend").pick("listenbrainz");
   app.elapse(Duration::from_secs(17));
   assert_eq!(
      shown().expect("the song shows")["details_url"],
      "https://listenbrainz.org/track/rec/"
   );
});

scenario!(a_self_hosted_instance_needs_both_addresses, storage = None, settings = &[
   ("username", text("tester")),
   ("scrobblerBackend", text("listenbrainz-compatible"))
], |app| {
   assert!(app.fetched().is_empty(), "it asked an instance without an address");
   assert!(matches!(control("invalidInstance"), Some(Control::Notice { danger: true })));
   app.setting("instanceBaseURL").text("https://lb.test");
   assert!(control("invalidInstance").is_some());
   app.setting("instanceAPIBaseUrl").text("https://api.lb.test");
   assert!(control("invalidInstance").is_none(), "the warning stayed");
   discord_assets(app);
   app.web("https://api.lb.test/1/user/tester/playing-now", 200, &json!({"payload": {"listens": [{
      "playing_now": true,
      "track_metadata": {"track_name": "S", "artist_name": "B", "additional_info": {"recording_mbid": "rec"}}
   }]}}));
   app.restart();
   assert!(control("invalidInstance").is_none(), "the warning came back");
   let song = shown().expect("the song shows");
   assert_eq!(song["details_url"], "https://lb.test/track/rec");
   assert_eq!(song["assets"], json!({"large_image": "15", "large_text": "Unknown"}));
});

scenario!(the_page_follows_the_scrobbler, |app| {
   assert!(matches!(control("apiKey"), Some(Control::Secret(_))));
   assert!(control("instanceBaseURL").is_none());
   assert_eq!(app.setting("card:about").title(), "About Last.fm API keys");
   app.setting("createApiKey").press();
   assert_eq!(app.opened(), ["https://www.last.fm/api/account/create"]);
   app.setting("scrobblerBackend").pick("listenbrainz");
   for gone in ["apiKey", "card:about", "createApiKey", "instanceBaseURL", "invalidInstance"] {
      assert!(control(gone).is_none(), "{gone} stayed");
   }
   app.restart();
   assert!(control("apiKey").is_none(), "the page forgot the scrobbler");
   app.setting("scrobblerBackend").pick("listenbrainz-compatible");
   assert!(control("instanceAPIBaseUrl").is_some());
   assert!(control("invalidInstance").is_some());
   app.setting("instanceBaseURL").text("https://lb.test");
   app.setting("scrobblerBackend").pick("lastfm");
   app.setting("scrobblerBackend").pick("listenbrainz-compatible");
   assert!(
      matches!(control("instanceBaseURL"), Some(Control::Text(url)) if url == "https://lb.test"),
      "the address got lost while its field was hidden"
   );
});
