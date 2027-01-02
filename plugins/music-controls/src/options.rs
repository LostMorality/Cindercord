//! The settings page, in the original's order.

use crate::{
   languages::LANGUAGES,
   sunbird::plugin::settings::{
      Choice,
      Field,
      FieldKind,
      Kind,
      Select,
      Slider,
      SwitchSpec,
      Value,
      define_page,
      get,
   },
};

pub const HOVER: &str = "hoverControls";
pub const NOTE: &str = "showMusicNoteOnNoLyrics";
pub const POSITION: &str = "lyricsPosition";
pub const LANGUAGE: &str = "translateTo";
pub const CONVERSION: &str = "lyricsConversion";
pub const TOASTS: &str = "showFailedToasts";
pub const DELAY: &str = "lyricDelay";
pub const PURGE: &str = "purgeLyricsCache";
pub const SPOTIFY: &str = "showSpotifyControls";
pub const SPOTIFY_LYRICS: &str = "showSpotifyLyrics";
pub const RESTARTS: &str = "previousButtonRestartsTrack";
pub const TIDAL: &str = "showTidalControls";
pub const TIDAL_LYRICS: &str = "showTidalLyrics";
/// How to install what TIDAL needs, which [`crate::install`] draws with its
/// link.
pub const INSTALL: &str = "installTidalWithWS";
pub const SOCKET: &str = "websocketURL";

const DEFAULT_SOCKET: &str = "ws://localhost:24123";
const DEFAULT_LANGUAGE: &str = "en";
const ON: [&str; 3] = [NOTE, TOASTS, RESTARTS];

fn field(key: &str, title: &str, description: &str, kind: FieldKind) -> Field {
   Field {
      key: key.to_owned(),
      title: title.to_owned(),
      description: (!description.is_empty()).then(|| description.to_owned()),
      kind,
   }
}

fn switch(key: &str, title: &str, description: &str) -> Field {
   field(
      key,
      title,
      description,
      FieldKind::Basic(Kind::Switch(SwitchSpec {
         default: ON.contains(&key),
         holds:   None,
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
   let options = options
      .iter()
      .map(|&(value, label)| {
         Choice {
            value: value.to_owned(),
            label: label.to_owned(),
         }
      })
      .collect();
   field(
      key,
      title,
      description,
      FieldKind::Basic(Kind::Select(Select {
         options,
         default: default.to_owned(),
      })),
   )
}

pub fn define() {
   let marks = (-10..=10)
      .map(|step| (step * 250).to_string())
      .collect::<Vec<_>>()
      .join(",");
   define_page(&[
      switch(HOVER, "Hover Controls", "Show controls on hover"),
      switch(
         NOTE,
         "Show Music Note On No Lyrics",
         "Show a music note icon when no lyrics are found",
      ),
      select(
         POSITION,
         "Lyrics Position",
         "Position of the lyrics",
         "below",
         &[("above", "Above Player(s)"), ("below", "Below  Player(s)")],
      ),
      select(
         LANGUAGE,
         "Translate To",
         "Translate lyrics to - Changing this will clear existing translations",
         DEFAULT_LANGUAGE,
         LANGUAGES,
      ),
      select(
         CONVERSION,
         "Lyrics Conversion",
         "Automatically translate or romanize lyrics",
         "None",
         &[
            ("None", "None"),
            ("Translated", "Translate"),
            ("Romanized", "Romanize"),
         ],
      ),
      switch(
         TOASTS,
         "Show Failed Toasts",
         "Hide toasts when lyrics fail to fetch",
      ),
      field("marks:lyricDelay", "", &marks, FieldKind::Notice(false)),
      field(
         DELAY,
         "Lyric Delay",
         "",
         FieldKind::Slider(Slider {
            default: 0.0,
            min:     -2500.0,
            max:     2500.0,
            step:    250.0,
         }),
      ),
      field("row:purge", "", "", FieldKind::Notice(false)),
      field(
         PURGE,
         "Purge Cache",
         "critical medium",
         FieldKind::Basic(Kind::Button(None)),
      ),
      field("heading:spotify", "Spotify", "", FieldKind::Notice(false)),
      switch(SPOTIFY, "Show Spotify Controls", "Show Spotify Controls"),
      switch(SPOTIFY_LYRICS, "Show Spotify Lyrics", "Show Spotify Lyrics"),
      switch(
         RESTARTS,
         "Previous Button Restarts Track",
         "Restart currently playing track when pressing the previous button if playtime is >3s",
      ),
      field("heading:tidal", "Tidal", "", FieldKind::Notice(false)),
      field(
         INSTALL,
         "How to install",
         "Install TidaLuna (https://github.com/Inrixia/TidaLuna#installation) from here, then go \
          to TidalLuna settings \u{2192} Plugin stores \u{2192} Install @vmohammad/api",
         FieldKind::Notice(false),
      ),
      switch(TIDAL, "Show Tidal Controls", "Show Tidal Player"),
      switch(TIDAL_LYRICS, "Show Tidal Lyrics", "Show Tidal Controls"),
      field(
         SOCKET,
         "Websocket URL",
         "Default is ws://localhost:24123",
         FieldKind::Basic(Kind::Text(DEFAULT_SOCKET.to_owned())),
      ),
   ]);
}

pub fn on(key: &str) -> bool {
   match get(key) {
      Value::Switch(on) => on,
      _ => ON.contains(&key),
   }
}

fn text(key: &str) -> Option<String> {
   match get(key) {
      Value::Text(text) => Some(text).filter(|text| !text.trim().is_empty()),
      _ => None,
   }
}

pub fn above() -> bool {
   text(POSITION).as_deref() == Some("above")
}

pub fn language() -> String {
   text(LANGUAGE).unwrap_or_else(|| DEFAULT_LANGUAGE.to_owned())
}

/// `Translated` or `Romanized`, when lyrics are to be either.
pub fn conversion() -> Option<String> {
   text(CONVERSION).filter(|to| to != "None")
}

/// Milliseconds the lyrics run ahead of the song.
pub fn delay() -> f64 {
   match get(DELAY) {
      Value::Number(delay) if delay.is_finite() => delay,
      _ => 0.0,
   }
}

pub fn socket() -> String {
   text(SOCKET).unwrap_or_else(|| DEFAULT_SOCKET.to_owned())
}
