//! The settings page: what the original shows about the picked scrobbler, then
//! the settings that apply to it.

use crate::{
   backend,
   lacks_instance,
   sunbird::plugin::settings::{
      Choice,
      Field,
      FieldKind,
      Kind,
      Select,
      SwitchSpec,
      define_page,
   },
};

pub const CREATE_KEY: &str = "createApiKey";

fn entry(key: &str, title: &str, description: &str, kind: FieldKind) -> Field {
   Field {
      key: key.to_owned(),
      title: title.to_owned(),
      description: (!description.is_empty()).then(|| description.to_owned()),
      kind,
   }
}

fn notice(key: &str, title: &str, description: &str) -> Field {
   entry(key, title, description, FieldKind::Notice(false))
}

fn typed(key: &str, title: &str, description: &str, default: &str) -> Field {
   entry(
      key,
      title,
      description,
      FieldKind::Basic(Kind::Text(default.to_owned())),
   )
}

fn switch(key: &str, title: &str, description: &str, default: bool) -> Field {
   entry(
      key,
      title,
      description,
      FieldKind::Basic(Kind::Switch(SwitchSpec {
         default,
         holds: None,
      })),
   )
}

fn select(
   key: &str,
   title: &str,
   description: &str,
   default: &str,
   options: &[(&str, &str)],
) -> Field {
   entry(
      key,
      title,
      description,
      FieldKind::Basic(Kind::Select(Select {
         options: options
            .iter()
            .map(|(value, label)| {
               Choice {
                  value: (*value).to_owned(),
                  label: (*label).to_owned(),
               }
            })
            .collect(),
         default: default.to_owned(),
      })),
   )
}

fn about() -> Vec<Field> {
   if backend() == "lastfm" {
      vec![
         notice(
            "card:about",
            "About Last.fm API keys",
            "To get an API key, you need a Last.fm Pro subscription ($5/month). If you have Pro, make an API key and enter it into the settings.\nFor people without Pro, Cindercord tries to scrape the data from Last.fm. This may be less reliable than using your own API key.",
         ),
         notice(
            "heading:free",
            "How to get an API key for free",
            "You can use the API key of other Last.fm apps, like Web Scrobbler, OpenScrobbler, fmbot, etc.\nStart logging into them, then look at the URL they open. And copy the value after api_key=\nThe API key looks something like this: 03552f830bf9482684402edae8553301 (this one isn't real)\nThese apps get special treatment by Last.fm, so you don't have to worry.",
         ),
         notice(
            "heading:create",
            "How to create an API key",
            "Set Application name and Application description to anything and leave the rest blank.",
         ),
         notice("row:create", "", ""),
         entry(
            CREATE_KEY,
            "Create API Key",
            "",
            FieldKind::Basic(Kind::Button(None)),
         ),
         notice("card:settings", "", ""),
      ]
   } else if lacks_instance() {
      vec![entry(
         "invalidInstance",
         "Invalid ListenBrainz compatible instance",
         "Provide both the API Base URL and the Instance Base URL for your custom ListenBrainz instance or switch back to ListenBrainz/Last.FM",
         FieldKind::Notice(true),
      )]
   } else {
      Vec::new()
   }
}

pub fn show() {
   let scrobbler = backend();
   let mut fields = about();
   fields.push(select(
      "scrobblerBackend",
      "Scrobbler Backend",
      "The scrobbler backend to use.",
      "lastfm",
      &[
         ("lastfm", "Last.FM"),
         ("listenbrainz", "ListenBrainz"),
         ("listenbrainz-compatible", "ListenBrainz Compatible (self-hosted)"),
      ],
   ));
   if scrobbler == "listenbrainz-compatible" {
      fields.extend([
         typed(
            "instanceBaseURL",
            "Instance Base URL",
            "The base url of your ListenBrainz instance. Like https://example.org",
            "",
         ),
         typed(
            "instanceAPIBaseUrl",
            "Instance API Base Url",
            "The base url of your ListenBrainz API. Like https://api.example.org",
            "",
         ),
      ]);
   }
   if scrobbler == "lastfm" {
      fields.push(entry(
         "apiKey",
         "API Key",
         "Last.fm API key. A Last.fm Pro account is required",
         FieldKind::Basic(Kind::Secret(String::new())),
      ));
   }
   fields.extend([
      typed("username", "Username", "Username", ""),
      switch(
         "shareUsername",
         "Share Username",
         "Show link to scrobbler profile",
         false,
      ),
      switch(
         "clickableLinks",
         "Clickable Links",
         "Make track, artist and album names clickable links",
         true,
      ),
      switch(
         "hideWithSpotify",
         "Hide With Spotify",
         "Hide presence if Spotify is running",
         true,
      ),
      switch(
         "hideWithActivity",
         "Hide With Activity",
         "Hide presence if you have any other presence",
         false,
      ),
      typed(
         "statusName",
         "Status Name",
         "Custom status text. You can use the following variables: {artist} | {album} | {title}",
         "some music",
      ),
      select(
         "statusDisplayType",
         "Status Display Type",
         "Show the track / artist name in the member list",
         "artist",
         &[
            ("off", "Don't show (shows generic listening message)"),
            ("artist", "Show artist name"),
            ("track", "Show track name"),
         ],
      ),
      select(
         "nameFormat",
         "Name Format",
         "Show name of song and artist in status name",
         "status-name",
         &[
            ("status-name", "Use custom status name"),
            (
               "service-name",
               "Use music service name (falls back to custom status text)",
            ),
            ("artist-first", "Use format 'artist - song'"),
            ("song-first", "Use format 'song - artist'"),
            ("artist", "Use artist name only"),
            ("song", "Use song name only"),
            (
               "album",
               "Use album name (falls back to custom status text if song has no album)",
            ),
         ],
      ),
      switch(
         "useListeningStatus",
         "Use Listening Status",
         "Show \"Listening to\" status instead of \"Playing\"",
         false,
      ),
      select(
         "missingArt",
         "Missing Art",
         "When album or album art is missing",
         "logo",
         &[
            ("logo", "Use large scrobbler logo"),
            ("placeholder", "Use generic placeholder"),
         ],
      ),
      switch(
         "showLogo",
         "Show Scrobbler Logo",
         "Show the scrobbler service logo by the album cover",
         true,
      ),
      switch(
         "showAlbumCover",
         "Show Album Cover",
         "Show album cover. Disabling this will display a placeholder. Useful if your music has inappropriate art",
         true,
      ),
   ]);
   define_page(&fields);
}
