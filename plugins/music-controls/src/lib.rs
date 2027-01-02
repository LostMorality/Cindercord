//! Port of Equicord's MusicControls by V, afn, KraXen72, Av32000, nin0dev,
//! thororen, vMohammad and Joona.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/musicControls

mod install;
mod languages;
mod lyrics;
mod options;
mod player;
mod spotify;
mod strip;
mod tidal;
mod view;
mod web;

use std::cell::{
   Cell,
   RefCell,
};

use exports::sunbird::plugin::ui_handler::Event as UiEvent;
use lyrics::{
   Line,
   Missing,
};
use player::{
   Name,
   Playing,
   Song,
};
use sunbird::plugin::{
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      defer,
      now,
      sleep,
   },
   ipc::{
      self,
      Access,
      Registration,
      Service,
   },
   log::{
      Level,
      write,
   },
   settings::Value as Setting,
   types::{
      Icon,
      Place,
   },
   ui::{
      Panel,
      PanelButton,
      PanelProgress,
      UiError,
      UserPanel,
      add_user_panel,
      copy,
      open_image,
      open_url,
      toast,
   },
};
use view::{
   Act,
   View,
};

const SESSIONS_REPLACE: &str = "SESSIONS_REPLACE";
const CONNECTIONS_UPDATE: &str = "USER_CONNECTIONS_UPDATE";
const TICK_MS: u32 = 1_000;
/// A player paused for this long is taken down.
const HIDE_MS: u64 = 5 * 60 * 1000;
/// How long a drag of a slider rests before the player is told.
const REST_MS: u32 = 300;
/// What Discord says once something is copied.
const COPIED: &str = "Copied to clipboard!";
/// How many letters of a lyric fit in the panel.
const WIDTH: usize = 30;
const NOTE: &str = "\u{266a}";

// KraXen72's pick of Google's rounded Material icons.
const PLAY: &str = "M8 6.82v10.36c0 .79.87 1.27 1.54.84l8.14-5.18c.62-.39.62-1.29 0-1.69L9.54 \
                    5.98C8.87 5.55 8 6.03 8 6.82z";
const PAUSE: &str = "M8 19c1.1 0 2-.9 2-2V7c0-1.1-.9-2-2-2s-2 .9-2 2v10c0 1.1.9 2 2 2zm6-12v10c0 \
                     1.1.9 2 2 2s2-.9 2-2V7c0-1.1-.9-2-2-2s-2 .9-2 2z";
const PREVIOUS: &str = "M7 6c.55 0 1 .45 1 1v10c0 .55-.45 1-1 1s-1-.45-1-1V7c0-.55.45-1 1-1zm3.66 \
                        6.82l5.77 4.07c.66.47 1.58-.01 \
                        1.58-.82V7.93c0-.81-.91-1.28-1.58-.82l-5.77 4.07c-.57.4-.57 1.24 0 1.64z";
const NEXT: &str = "M7.58 16.89l5.77-4.07c.56-.4.56-1.24 0-1.63L7.58 7.11C6.91 6.65 6 7.12 6 \
                    7.93v8.14c0 .81.91 1.28 1.58.82zM16 7v10c0 .55.45 1 1 1s1-.45 \
                    1-1V7c0-.55-.45-1-1-1s-1 .45-1 1z";
const REPEAT: &str = "M7 7h10v1.79c0 .45.54.67.85.35l2.79-2.79c.2-.2.2-.51 \
                      0-.71l-2.79-2.79c-.31-.31-.85-.09-.85.36V5H6c-.55 0-1 .45-1 1v4c0 .55.45 1 \
                      1 1s1-.45 1-1V7zm10 10H7v-1.79c0-.45-.54-.67-.85-.35l-2.79 2.79c-.2.2-.2.51 \
                      0 .71l2.79 2.79c.31.31.85.09.85-.36V19h11c.55 0 1-.45 \
                      1-1v-4c0-.55-.45-1-1-1s-1 .45-1 1v3z";
const SHUFFLE: &str =
   "M10.59 9.17L6.12 4.7c-.39-.39-1.02-.39-1.41 0-.39.39-.39 1.02 0 1.41l4.46 4.46 \
    1.42-1.4zm4.76-4.32l1.19 1.19L4.7 17.88c-.39.39-.39 1.02 0 1.41.39.39 1.02.39 1.41 0L17.96 \
    7.46l1.19 1.19c.31.31.85.09.85-.36V4.5c0-.28-.22-.5-.5-.5h-3.79c-.45 0-.67.54-.36.85zm-.52 \
    8.56l-1.41 1.41 3.13 3.13-1.2 1.2c-.31.31-.09.85.36.85h3.79c.28 0 \
    .5-.22.5-.5v-3.79c0-.45-.54-.67-.85-.35l-1.19 1.19-3.13-3.14z";
/// The 1 in the repeat icon while one song repeats.
const ONE: &str = "M12.75 15h-1.3v-4.3l-1.2.4v-1.1l2.3-.8h.2z";

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Tick,
   SpotifyRead,
   SpotifyLyrics,
   SpotifyShuffle,
   SpotifyPrevious,
   SpotifyPlay,
   SpotifyNext,
   SpotifyRepeat,
   TidalFollow,
   TidalLyrics,
   TidalShuffle,
   TidalPrevious,
   TidalPlay,
   TidalNext,
   TidalRepeat,
   SpotifySeek,
   TidalSeek,
   SpotifyVolume,
   TidalVolume,
   Sessions,
   Connections,
   Install,
   Service,
}

/// What handlers are told of: their own business, or something in the nodes of
/// a player.
#[derive(Clone, Copy)]
enum Told {
   Hook(Hook),
   View(bool, View),
}

impl TryFrom<u32> for Told {
   type Error = u32;

   fn try_from(tag: u32) -> Result<Self, u32> {
      match view::of(tag) {
         Some((tidal, view)) => Ok(Self::View(tidal, view)),
         None => Hook::try_from(tag).map(Self::Hook),
      }
   }
}

/// What a panel shows, to draw it only when that changes.
#[derive(Clone, PartialEq, Default)]
struct Shown {
   cover:    Option<String>,
   title:    String,
   subtitle: String,
   /// Milliseconds into the song and its length.
   progress: Option<(u64, u64)>,
   controls: Option<Controls>,
}

#[derive(Clone, Copy, PartialEq)]
struct Controls {
   tidal:   bool,
   playing: bool,
   shuffle: bool,
   repeat:  Repeat,
}

#[derive(Clone, Copy, PartialEq)]
enum Repeat {
   Off,
   All,
   One,
}

struct Slot {
   kind:  Kind,
   drawn: Drawn,
}

/// How a slot is drawn: as the original draws it, or on a client that can't in
/// a plain panel.
enum Drawn {
   Player(player::Player),
   Strip(strip::Strip),
   Panel(UserPanel, Option<Shown>),
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
   Spotify,
   SpotifyLyrics,
   Tidal,
   TidalLyrics,
}

/// The lyrics of the song that plays.
#[derive(Default)]
struct Sung {
   lines: Option<Vec<Line>>,
   /// Which version they are, and which are saved.
   using: Option<&'static str>,
   saved: Vec<&'static str>,
   turn:  u64,
}

impl Sung {
   fn now(&self, position: f64, fades: bool) -> strip::Sung<'_> {
      let lines = self.lines.as_deref();
      let (current, next) =
         lines.map_or((None, None), |lines| lyrics::indexes(lines, position, fades));
      strip::Sung {
         lines,
         current,
         next,
         using: self.using.unwrap_or(lyrics::ORIGINAL),
         saved: &self.saved,
      }
   }
}

#[derive(Default)]
struct State {
   slots:   Vec<Slot>,
   spotify: Sung,
   tidal:   Sung,
   missing: Missing,
   /// The dialog with all the lyrics.
   dialog:  Option<strip::Lyrics>,
   /// Where each slider was last dragged to: Spotify's and TIDAL's place in the
   /// song, then their volume.
   dragged: [u64; 4],
   /// Since when each player, Spotify's and TIDAL's, has been paused.
   paused:  [Option<u64>; 2],
   _hooks:  Vec<Subscription>,
   /// Tells other plugins that a pause came from here.
   service: Option<Registration>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
   static TICKING: Cell<bool> = const { Cell::new(false) };
}

fn uses_spotify() -> bool {
   options::on(options::SPOTIFY) || options::on(options::SPOTIFY_LYRICS)
}

fn uses_tidal() -> bool {
   options::on(options::TIDAL) || options::on(options::TIDAL_LYRICS)
}

/// Makes the panels wanted, which stack in the order they are made.
fn lay_out() {
   let above = options::above();
   let order = [
      (
         Kind::TidalLyrics,
         options::on(options::TIDAL_LYRICS) && above,
      ),
      (Kind::Tidal, options::on(options::TIDAL)),
      (
         Kind::TidalLyrics,
         options::on(options::TIDAL_LYRICS) && !above,
      ),
      (
         Kind::SpotifyLyrics,
         options::on(options::SPOTIFY_LYRICS) && above,
      ),
      (Kind::Spotify, options::on(options::SPOTIFY)),
      (
         Kind::SpotifyLyrics,
         options::on(options::SPOTIFY_LYRICS) && !above,
      ),
   ];
   STATE.with_borrow_mut(|state| {
      state.slots.clear();
      for (kind, _) in order.into_iter().filter(|(_, wanted)| *wanted) {
         let nodes = match kind {
            Kind::Spotify | Kind::Tidal => {
               player::Player::new(kind == Kind::Tidal).map(Drawn::Player)
            },
            Kind::SpotifyLyrics | Kind::TidalLyrics => {
               strip::Strip::new(kind == Kind::TidalLyrics).map(Drawn::Strip)
            },
         };
         match nodes.or_else(|_| add_user_panel(None).map(|panel| Drawn::Panel(panel, None))) {
            Ok(drawn) => state.slots.push(Slot { kind, drawn }),
            Err(err) => write(Level::Warn, &format!("no panel: {}", err.name())),
         }
      }
   });
}

fn icon(paths: &[&str]) -> Option<Icon> {
   let paths = paths
      .iter()
      .map(|path| format!(r#"<path d="{path}"/>"#))
      .collect::<String>();
   Some(Icon::Svg(format!(
      r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">{paths}</svg>"#
   )))
}

fn buttons(controls: Controls) -> Vec<PanelButton> {
   let tags = if controls.tidal {
      [
         Hook::TidalShuffle,
         Hook::TidalPrevious,
         Hook::TidalPlay,
         Hook::TidalNext,
         Hook::TidalRepeat,
      ]
   } else {
      [
         Hook::SpotifyShuffle,
         Hook::SpotifyPrevious,
         Hook::SpotifyPlay,
         Hook::SpotifyNext,
         Hook::SpotifyRepeat,
      ]
   };
   let (play, playing) = if controls.playing {
      ("pause", PAUSE)
   } else {
      ("play", PLAY)
   };
   let repeat: &[&str] = if controls.repeat == Repeat::One {
      &[REPEAT, ONE]
   } else {
      &[REPEAT]
   };
   let drawn: [(&str, &[&str], bool); 5] = [
      ("shuffle", &[SHUFFLE], controls.shuffle),
      ("previous", &[PREVIOUS], false),
      (play, &[playing], false),
      ("next", &[NEXT], false),
      ("repeat", repeat, controls.repeat != Repeat::Off),
   ];
   tags
      .into_iter()
      .zip(drawn)
      .map(|(tag, (label, paths, active))| {
         PanelButton {
            tag: tag.into(),
            label: label.to_owned(),
            icon: icon(paths),
            active,
         }
      })
      .collect()
}

/// `ms` as the original writes it, like `03:07`. TIDAL's minutes go past 59.
fn duration(ms: u64, tidal: bool) -> String {
   let seconds = ms / 1000;
   let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
   if tidal {
      format!("{:02}:{:02}", ms / 60_000, seconds)
   } else if hours > 0 {
      format!("{hours:02}:{minutes:02}:{seconds:02}")
   } else {
      format!("{minutes:02}:{seconds:02}")
   }
}

impl Shown {
   fn panel(&self) -> Panel {
      let tidal = self.controls.is_some_and(|controls| controls.tidal);
      Panel {
         image:    self.cover.clone(),
         title:    self.title.clone(),
         subtitle: self.subtitle.clone(),
         progress: self.progress.map(|(at, length)| {
            PanelProgress {
               value: if length == 0 {
                  0.0
               } else {
                  (at as f64 / length as f64).min(1.0) as f32
               },
               start: duration(at, tidal),
               end:   duration(length, tidal),
            }
         }),
         buttons:  self.controls.map(buttons).unwrap_or_default(),
      }
   }
}

/// What is under a song's name, the artists over the album. Only TIDAL's
/// player shows the words before them, the style of Spotify's hides them.
fn credits(artists: &str, album: &str, tidal: bool) -> String {
   [("by ", artists), ("on ", album)]
      .into_iter()
      .filter(|(_, name)| !name.is_empty())
      .map(|(word, name)| {
         if tidal {
            format!("{word}{name}")
         } else {
            name.to_owned()
         }
      })
      .collect::<Vec<_>>()
      .join("\n")
}

/// Whole seconds, so that a panel is drawn once for each.
fn progress(at: f64, length: f64) -> Option<(u64, u64)> {
   let length = length.max(0.0);
   Some((at.clamp(0.0, length) as u64 / 1000 * 1000, length as u64))
}

fn artists(track: &spotify::Track) -> String {
   track
      .artists
      .iter()
      .map(|artist| artist.name.as_str())
      .collect::<Vec<_>>()
      .join(", ")
}

/// Something of Spotify's, which files of the user's own have no page for.
fn spotify_name(kind: &'static str, id: &str, name: &str) -> Name {
   Name {
      name: name.to_owned(),
      kind,
      url: (!id.is_empty())
         .then(|| format!("https://open.spotify.com/{}/{id}", if kind == "Song" { "track" } else { kind }.to_lowercase())),
   }
}

fn spotify_song(track: &spotify::Track) -> Song {
   Song {
      cover:   track.cover.clone(),
      title:   spotify_name("Song", &track.id, &track.name),
      artists: track
         .artists
         .iter()
         .map(|artist| spotify_name("Artist", &artist.id, &artist.name))
         .collect(),
      album:   (!track.album.is_empty())
         .then(|| spotify_name("Album", &track.album_id, &track.album)),
   }
}

fn tidal_song(track: &tidal::Track) -> Song {
   let plain = |kind, name: &str| {
      Name {
         name: name.to_owned(),
         kind,
         url: None,
      }
   };
   Song {
      cover:   track.cover.clone(),
      title:   Name {
         url: (track.id != "0").then(|| {
            track
               .url
               .clone()
               .unwrap_or_else(|| format!("https://tidal.com/track/{}", track.id))
         }),
         ..plain("Song", &track.name)
      },
      artists: vec![plain("Artist", &track.artist)],
      album:   track.album.as_deref().map(|album| plain("Album", album)),
   }
}

fn spotify_shown(player: &spotify::Player) -> Option<Shown> {
   let track = player.track.as_ref()?;
   Some(Shown {
      cover:    track.cover.clone(),
      title:    track.name.clone(),
      subtitle: credits(&artists(track), &track.album, false),
      progress: progress(player.position(), track.duration),
      controls: Some(Controls {
         tidal:   false,
         playing: player.playing,
         shuffle: player.shuffle,
         repeat:  match player.repeat {
            spotify::Repeat::Off => Repeat::Off,
            spotify::Repeat::Context => Repeat::All,
            spotify::Repeat::Track => Repeat::One,
         },
      }),
   })
}

fn tidal_shown(player: &tidal::Player) -> Option<Shown> {
   let track = player.track.as_ref()?;
   Some(Shown {
      cover:    track.cover.clone(),
      title:    track.name.clone(),
      subtitle: credits(
         &track.artist,
         track.album.as_deref().unwrap_or_default(),
         true,
      ),
      progress: progress(player.position(), track.duration * 1000.0),
      controls: Some(Controls {
         tidal:   true,
         playing: player.playing,
         shuffle: player.shuffle,
         repeat:  match player.repeat {
            0 => Repeat::Off,
            1 => Repeat::All,
            _ => Repeat::One,
         },
      }),
   })
}

/// `text` broken between words into lines that fit the panel.
fn wrapped(text: &str) -> String {
   let mut lines = String::new();
   let mut length = 0;
   for word in text.split_whitespace() {
      let letters = word.chars().count();
      if length > 0 && length + 1 + letters > WIDTH {
         lines.push('\n');
         length = 0;
      } else if length > 0 {
         lines.push(' ');
         length += 1;
      }
      lines.push_str(word);
      length += letters;
   }
   lines
}

/// The line sung now over the one after it.
fn sung_shown(lines: Option<&[Line]>, position: f64, fades: bool) -> Option<Shown> {
   let Some(lines) = lines else {
      return options::on(options::NOTE).then(|| {
         Shown {
            title: NOTE.to_owned(),
            ..Shown::default()
         }
      });
   };
   let (current, next) = lyrics::indexes(lines, position, fades);
   let text = |line: usize| {
      lines
         .get(line)
         .and_then(|line| line.text.as_deref())
         .map_or_else(|| NOTE.to_owned(), wrapped)
   };
   Some(Shown {
      title: current.map_or_else(|| NOTE.to_owned(), text),
      subtitle: next.map(text).unwrap_or_default(),
      ..Shown::default()
   })
}

/// Whether a player that plays or not is still to be seen.
fn seen(paused: &mut Option<u64>, playing: bool) -> bool {
   if playing {
      *paused = None;
      return true;
   }
   now().saturating_sub(*paused.get_or_insert_with(now)) < HIDE_MS
}

fn logged(what: &str, drawn: Result<(), UiError>) {
   if let Err(err) = drawn {
      write(Level::Warn, &format!("drawing {what}: {}", err.name()));
   }
}

fn draw() {
   let (spotify, tidal) = (spotify::player(), tidal::player());
   STATE.with_borrow_mut(|state| {
      let spotify_seen = seen(&mut state.paused[0], spotify.playing) && spotify.active;
      let tidal_seen = seen(&mut state.paused[1], tidal.playing);
      let state = &mut *state;
      // What a player of nodes shows, from what a plain panel does.
      let playing = |tidal_player: bool| {
         if tidal_player {
            let track = tidal.track.as_ref().filter(|_| tidal_seen)?;
            Some(Playing {
               song:     tidal_song(track),
               position: tidal.position(),
               length:   track.duration * 1000.0,
               controls: tidal_shown(&tidal)?.controls?,
               volume:   tidal.volume.unwrap_or(100.0),
            })
         } else {
            let track = spotify.track.as_ref().filter(|_| spotify_seen)?;
            Some(Playing {
               song:     spotify_song(track),
               position: spotify.position(),
               length:   track.duration,
               controls: spotify_shown(&spotify)?.controls?,
               volume:   spotify.volume,
            })
         }
      };
      let songs = [
         spotify.track.as_ref().map(spotify_song),
         tidal.track.as_ref().map(tidal_song),
      ];
      let sung = |tidal_lyrics: bool| {
         if tidal_lyrics {
            state.tidal.now(tidal.position(), false)
         } else {
            state.spotify.now(spotify.position(), true)
         }
      };
      if let Some(dialog) = &mut state.dialog {
         let tidal_dialog = dialog.tidal;
         let song = songs[usize::from(tidal_dialog)].clone();
         logged("the lyrics", dialog.follow(song, &sung(tidal_dialog)));
      }
      for slot in &mut state.slots {
         let (panel, old) = match &mut slot.drawn {
            Drawn::Player(player) => {
               logged("the player", player.show(playing(slot.kind == Kind::Tidal)));
               continue;
            },
            Drawn::Strip(strip) => {
               let tidal_strip = slot.kind == Kind::TidalLyrics;
               let seen = if tidal_strip {
                  tidal_seen && tidal.track.is_some()
               } else {
                  spotify_seen && spotify.track.is_some()
               };
               let sung = sung(tidal_strip);
               logged("the lyrics", strip.show(seen.then_some(&sung)));
               continue;
            },
            Drawn::Panel(panel, old) => (panel, old),
         };
         let shown = match slot.kind {
            Kind::Spotify if spotify_seen => spotify_shown(&spotify),
            Kind::Tidal if tidal_seen => tidal_shown(&tidal),
            Kind::SpotifyLyrics if spotify_seen && spotify.track.is_some() => {
               sung_shown(state.spotify.lines.as_deref(), spotify.position(), true)
            },
            Kind::TidalLyrics if tidal_seen && tidal.track.is_some() => {
               sung_shown(state.tidal.lines.as_deref(), tidal.position(), false)
            },
            _ => None,
         };
         if *old != shown {
            panel.update(shown.as_ref().map(Shown::panel).as_ref());
            *old = shown;
         }
      }
   });
}

async fn tick() {
   if TICKING.replace(true) {
      return;
   }
   while uses_spotify() || uses_tidal() {
      if uses_spotify() && spotify::due() {
         defer(Hook::SpotifyRead.into(), 0);
      }
      draw();
      sleep(TICK_MS).await;
   }
   TICKING.set(false);
}

async fn sing_spotify() {
   let turn = STATE.with_borrow_mut(|state| {
      state.spotify.lines = None;
      state.spotify.using = None;
      state.spotify.saved.clear();
      state.spotify.turn += 1;
      state.spotify.turn
   });
   let current = || STATE.with_borrow(|state| state.spotify.turn == turn);
   let Some(track) = spotify::player()
      .track
      .filter(|track| !track.id.is_empty() && options::on(options::SPOTIFY_LYRICS))
   else {
      return;
   };
   let missing = STATE.with_borrow(|state| state.missing.has(&track.id));
   let artist = track.artists.first().map_or("", |artist| artist.name.as_str());
   let lines = if missing {
      None
   } else {
      match lyrics::original(&track.id, artist, &track.name).await {
         Ok(lines) => {
            if lines.is_none() {
               STATE.with_borrow_mut(|state| state.missing.add(track.id.clone()));
            }
            lines
         },
         Err(err) => {
            write(Level::Info, &format!("fetching lyrics: {err}"));
            None
         },
      }
   };
   if !current() {
      return;
   }
   put(turn, &track.id, lines.clone(), lyrics::ORIGINAL);
   let conversion = options::conversion()
      .and_then(|to| lyrics::VERSIONS.into_iter().find(|version| *version == to));
   if let Some(to) = conversion
      && let Some(lines) = lyrics::converted(&track.id, lines.as_deref(), to, current).await
   {
      put(turn, &track.id, Some(lines), to);
   }
   draw();
}

/// Has Spotify's lyrics be `lines`, unless those of turn `turn` are no longer
/// wanted.
fn put(turn: u64, song: &str, lines: Option<Vec<Line>>, version: &'static str) {
   STATE.with_borrow_mut(|state| {
      if state.spotify.turn == turn {
         state.spotify.using = lines.is_some().then_some(version);
         state.spotify.lines = lines;
         state.spotify.saved = lyrics::versions(song);
      }
   });
}

/// Shows the lyrics of the song in the version `to`, as its menu row asks.
async fn switch_lyrics(to: &'static str) {
   let Some(track) = spotify::player().track.filter(|track| !track.id.is_empty()) else {
      return;
   };
   let (turn, using) = STATE.with_borrow_mut(|state| (state.spotify.turn, state.spotify.using));
   if using == Some(to) {
      return;
   }
   let current = || STATE.with_borrow(|state| state.spotify.turn == turn);
   if let Some(lines) = lyrics::saved(&track.id, to) {
      put(turn, &track.id, Some(lines), to);
      draw();
      return;
   }
   if to == lyrics::ORIGINAL {
      let artist = track.artists.first().map_or("", |artist| artist.name.as_str());
      match lyrics::original(&track.id, artist, &track.name).await {
         Ok(Some(lines)) => put(turn, &track.id, Some(lines), to),
         _ => lyrics::failed("Lyrics fetch failed", &format!("Failed to fetch {to} lyrics")),
      }
   } else {
      let original = lyrics::saved(&track.id, lyrics::ORIGINAL);
      let made = lyrics::converted(&track.id, original.as_deref(), to, current).await;
      if made.is_some() {
         put(turn, &track.id, made, to);
      } else if to != lyrics::VERSIONS[1] && original.as_deref().is_some_and(lyrics::is_plain) {
         // Lyrics that need no romanization stay as they are.
         put(turn, &track.id, original, lyrics::ORIGINAL);
      }
   }
   draw();
}

/// Tells a player where a slider was left, once it rests.
fn drag(tidal: bool, volume: bool, value: &str) {
   let Some(value) = value.parse::<f64>().ok().filter(|value| *value >= 0.0) else {
      return;
   };
   let (value, slider) = (value.round() as u64, usize::from(volume) * 2 + usize::from(tidal));
   if !volume {
      if tidal {
         tidal::show_at(value);
      } else {
         spotify::show_at(value);
      }
      draw();
   }
   STATE.with_borrow_mut(|state| state.dragged[slider] = value);
   let hook = [
      Hook::SpotifySeek,
      Hook::TidalSeek,
      Hook::SpotifyVolume,
      Hook::TidalVolume,
   ][slider];
   defer(hook.into(), value);
}

/// Whether the slider `at` still is where it was left as `value`.
async fn rests(at: usize, value: u64) -> bool {
   sleep(REST_MS).await;
   STATE.with_borrow(|state| state.dragged[at] == value)
}

fn copied(text: &str, says: &str) {
   copy(text);
   toast(says);
}

/// Does what a press on `view` does.
async fn pressed(tidal: bool, view: View) {
   let songs = || {
      if tidal {
         tidal::player().track.as_ref().map(tidal_song)
      } else {
         spotify::player().track.as_ref().map(spotify_song)
      }
   };
   let opens = |url: &str| {
      if let Err(err) = open_url(url) {
         write(Level::Warn, &format!("opening {url}: {}", err.name()));
      }
   };
   match view {
      View::Cover => {
         STATE.with_borrow_mut(|state| {
            for slot in &mut state.slots {
               if (slot.kind == Kind::Tidal) == tidal
                  && let Drawn::Player(player) = &mut slot.drawn
               {
                  logged("the cover", player.expand());
               }
            }
         });
      },
      View::Picture => {
         if let Some(url) = songs().and_then(|song| song.cover)
            && let Err(err) = open_image(&url)
         {
            write(Level::Warn, &format!("opening the cover: {}", err.name()));
         }
      },
      View::OpenAlbum => {
         if let Some(url) = songs().and_then(|song| song.album?.url) {
            opens(&url);
         }
      },
      View::Link(at, act) => {
         let Some(song) = songs() else {
            return;
         };
         let Some(name) = song.names().get(at).copied() else {
            return;
         };
         let url = name.url.as_deref().unwrap_or_default();
         match act {
            Act::Open => opens(url),
            Act::CopyName => copied(&name.name, COPIED),
            Act::CopyLink => copied(&url.replacen("http://", "https://", 1), COPIED),
         }
      },
      View::Strip => {
         let song = songs();
         let opened = STATE.with_borrow_mut(|state| {
            drop(state.dialog.take());
            let sung = if tidal {
               state.tidal.now(tidal::player().position(), false)
            } else {
               state.spotify.now(spotify::player().position(), true)
            };
            let dialog = strip::Lyrics::open(tidal, song, &sung)?;
            state.dialog = Some(dialog);
            Ok(())
         });
         logged("the lyrics", opened);
      },
      View::CopyLyric => {
         let text = STATE.with_borrow(|state| {
            let sung = if tidal {
               state.tidal.now(tidal::player().position(), false)
            } else {
               state.spotify.now(spotify::player().position(), true)
            };
            sung.text().map(str::to_owned)
         });
         if let Some(text) = text {
            copied(&text, "Lyric copied!");
         }
      },
      View::Line(at) => {
         let time = STATE.with_borrow(|state| state.dialog.as_ref()?.time(at));
         if let Some(time) = time {
            let ms = (time.max(0.0) * 1000.0).round() as u64;
            if tidal {
               tidal::show_at(ms);
               tidal::seek(ms).await;
            } else {
               spotify::show_at(ms);
               spotify::seek(ms).await;
            }
            draw();
         }
      },
      View::Seek | View::Volume | View::Provider | View::Dialog => {},
   }
}

async fn sing_tidal() {
   let turn = STATE.with_borrow_mut(|state| {
      state.tidal.lines = None;
      state.tidal.turn += 1;
      state.tidal.turn
   });
   let Some(track) = tidal::player()
      .track
      .filter(|_| options::on(options::TIDAL_LYRICS))
   else {
      return;
   };
   for _ in 0..3 {
      let fetched = lyrics::fetch(&track.artist, &track.name).await;
      if STATE.with_borrow(|state| state.tidal.turn != turn) {
         return;
      }
      match fetched {
         Ok(lines) => {
            STATE.with_borrow_mut(|state| state.tidal.lines = lines);
            draw();
            return;
         },
         Err(err) => write(Level::Info, &format!("fetching lyrics: {err}")),
      }
   }
}

/// Starts or ends following each player, as the settings want.
fn follow_spotify() {
   STATE.with_borrow_mut(|state| state.paused[0] = None);
   spotify::reset();
   defer(Hook::Tick.into(), 0);
}

fn follow_tidal() {
   STATE.with_borrow_mut(|state| state.paused[1] = None);
   let turn = tidal::turn();
   if uses_tidal() {
      defer(Hook::TidalFollow.into(), turn);
      defer(Hook::Tick.into(), 0);
   }
}

/// Said before Spotify is, so whoever undoes pauses leaves this one alone.
fn tell_paused() {
   STATE.with_borrow(|state| {
      if let Some(service) = &state.service
         && let Err(err) = service.publish("paused", "null")
      {
         write(Level::Info, &format!("telling of the pause: {err:?}"));
      }
   });
}

struct MusicControls;

#[sunbird_sdk::plugin(
   platform: "desktop",
   tags: Told,
   grants: [gateway, discord_read, surfaces, http, local_sockets, ipc],
   id: "cindercord.music-controls",
   description: "Music Controls and Lyrics for multiple services",
   version: "1.1.1",
   min_sunbird: "2027.01.02.0130",
   author: "V, afn, KraXen72, Av32000, nin0dev, thororen, vMohammad, Joona",
)]
impl Plugin for MusicControls {
   async fn init() -> Result<(), String> {
      install::embed();
      options::define();
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let hooks = [
         (Hook::Sessions, SESSIONS_REPLACE),
         (Hook::Connections, CONNECTIONS_UPDATE),
      ]
      .into_iter()
      .filter_map(|(hook, event)| {
         subscribe(hook.into(), event, all)
            .map_err(|err| write(Level::Info, &format!("no {event}: {}", err.name())))
            .ok()
      })
      .collect();
      let service = ipc::register(Hook::Service.into(), &Service {
         name:    "spotify".to_owned(),
         version: "1.0.0".to_owned(),
         access:  Access::Public,
         methods: Vec::new(),
         events:  vec!["paused".to_owned()],
      })
      .map_err(|err| write(Level::Info, &format!("no service for other plugins: {err:?}")))
      .ok();
      STATE.with_borrow_mut(|state| {
         state._hooks = hooks;
         state.service = service;
      });
      lay_out();
      follow_spotify();
      follow_tidal();
      Ok(())
   }

   async fn setting_changed(key: String, _value: Setting) {
      let used = |key: &str| {
         STATE.with_borrow(|state| {
            state.slots.iter().any(|slot| {
               match key {
                  options::SPOTIFY | options::SPOTIFY_LYRICS => {
                     matches!(slot.kind, Kind::Spotify | Kind::SpotifyLyrics)
                  },
                  _ => matches!(slot.kind, Kind::Tidal | Kind::TidalLyrics),
               }
            })
         })
      };
      match key.as_str() {
         options::SPOTIFY | options::SPOTIFY_LYRICS => {
            let before = used(&key);
            lay_out();
            if before != uses_spotify() {
               follow_spotify();
            }
            draw();
            if key == options::SPOTIFY_LYRICS {
               sing_spotify().await;
            }
         },
         options::TIDAL | options::TIDAL_LYRICS => {
            let before = used(&key);
            lay_out();
            if before != uses_tidal() {
               follow_tidal();
            }
            draw();
            if key == options::TIDAL_LYRICS {
               sing_tidal().await;
            }
         },
         options::POSITION | options::HOVER => {
            lay_out();
            draw();
         },
         options::LANGUAGE => {
            lyrics::forget_translations();
            toast("Translations cleared");
            sing_spotify().await;
         },
         options::CONVERSION => sing_spotify().await,
         options::SOCKET => follow_tidal(),
         _ => {},
      }
   }

   async fn setting_pressed(key: String) {
      if key == options::PURGE {
         lyrics::purge();
         STATE.with_borrow_mut(|state| state.missing = Missing::default());
         toast("Lyrics cache purged");
      }
   }

   async fn deferred(tag: Told, id: u64) {
      let Told::Hook(tag) = tag else {
         return;
      };
      match tag {
         Hook::SpotifySeek if rests(0, id).await => spotify::seek(id).await,
         Hook::TidalSeek if rests(1, id).await => tidal::seek(id).await,
         Hook::SpotifyVolume if rests(2, id).await => {
            spotify::set_volume(u32::try_from(id).unwrap_or(100).min(100)).await;
         },
         Hook::TidalVolume if rests(3, id).await => {
            tidal::set_volume(u32::try_from(id).unwrap_or(100)).await;
         },
         Hook::Tick => tick().await,
         Hook::SpotifyRead => {
            if spotify::read().await {
               defer(Hook::SpotifyLyrics.into(), 0);
            }
            draw();
         },
         Hook::SpotifyLyrics => sing_spotify().await,
         Hook::TidalFollow => {
            tidal::follow(id, || defer(Hook::TidalLyrics.into(), 0)).await;
         },
         Hook::TidalLyrics => sing_tidal().await,
         _ => {},
      }
   }

   async fn ui_event(tag: Told, event: UiEvent, _place: Place) {
      let tag = match (tag, &event) {
         (Told::Hook(tag), _) => tag,
         (Told::View(tidal, view), UiEvent::Press) => {
            pressed(tidal, view).await;
            return;
         },
         (Told::View(tidal, view @ (View::Seek | View::Volume)), UiEvent::Input(value)) => {
            drag(tidal, view == View::Volume, value);
            return;
         },
         (Told::View(false, View::Provider), UiEvent::Input(value)) => {
            if let Some(to) = lyrics::VERSIONS.into_iter().find(|version| version == value) {
               switch_lyrics(to).await;
            }
            return;
         },
         (Told::View(_, View::Dialog), UiEvent::Dismissed) => {
            let closed = STATE.with_borrow_mut(|state| state.dialog.take());
            drop(closed);
            return;
         },
         (Told::View(..), _) => return,
      };
      if !matches!(event, UiEvent::Press) {
         return;
      }
      let restarts = options::on(options::RESTARTS);
      match tag {
         Hook::SpotifyShuffle => spotify::shuffle().await,
         Hook::SpotifyPrevious => spotify::previous(restarts).await,
         Hook::SpotifyPlay => {
            if spotify::player().playing {
               tell_paused();
            }
            spotify::toggle().await;
         },
         Hook::SpotifyNext => spotify::next().await,
         Hook::SpotifyRepeat => spotify::repeat().await,
         Hook::TidalShuffle => tidal::shuffle().await,
         Hook::TidalPrevious => tidal::previous(restarts).await,
         Hook::TidalPlay => tidal::toggle().await,
         Hook::TidalNext => tidal::next().await,
         Hook::TidalRepeat => tidal::repeat().await,
         Hook::Install => {
            install::open();
            return;
         },
         _ => return,
      }
      draw();
   }

   async fn gateway_event(tag: Told, _payload: &Payload) {
      if matches!(tag, Told::Hook(Hook::Connections)) {
         spotify::linked();
      } else if uses_spotify() {
         spotify::changed();
      }
   }

   async fn account_switched(_user: u64) {
      spotify::reset();
   }
}
