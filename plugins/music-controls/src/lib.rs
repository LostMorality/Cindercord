//! Port of Equicord's MusicControls by V, afn, KraXen72, Av32000, nin0dev,
//! thororen, vMohammad and Joona.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/musicControls

mod install;
mod languages;
mod lyrics;
mod options;
mod spotify;
mod tidal;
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
      UserPanel,
      add_user_panel,
      toast,
   },
};

const SESSIONS_REPLACE: &str = "SESSIONS_REPLACE";
const CONNECTIONS_UPDATE: &str = "USER_CONNECTIONS_UPDATE";
const TICK_MS: u32 = 1_000;
/// A player paused for this long is taken down.
const HIDE_MS: u64 = 5 * 60 * 1000;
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
   Sessions,
   Connections,
   Install,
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
   panel: UserPanel,
   shown: Option<Shown>,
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
   turn:  u64,
}

#[derive(Default)]
struct State {
   slots:   Vec<Slot>,
   spotify: Sung,
   tidal:   Sung,
   missing: Missing,
   /// Since when each player, Spotify's and TIDAL's, has been paused.
   paused:  [Option<u64>; 2],
   _hooks:  Vec<Subscription>,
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
         match add_user_panel(None) {
            Ok(panel) => {
               state.slots.push(Slot {
                  kind,
                  panel,
                  shown: None,
               });
            },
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

fn spotify_shown(player: &spotify::Player) -> Option<Shown> {
   let track = player.track.as_ref()?;
   Some(Shown {
      cover:    track.cover.clone(),
      title:    track.name.clone(),
      subtitle: credits(&track.artists.join(", "), &track.album, false),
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

fn draw() {
   let (spotify, tidal) = (spotify::player(), tidal::player());
   STATE.with_borrow_mut(|state| {
      let spotify_seen = seen(&mut state.paused[0], spotify.playing) && spotify.active;
      let tidal_seen = seen(&mut state.paused[1], tidal.playing);
      for slot in &mut state.slots {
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
         if slot.shown != shown {
            slot.panel.update(shown.as_ref().map(Shown::panel).as_ref());
            slot.shown = shown;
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
      state.spotify.turn += 1;
      state.spotify.turn
   });
   let current = || STATE.with_borrow(|state| state.spotify.turn == turn);
   let put = |lines: Option<Vec<Line>>| {
      STATE.with_borrow_mut(|state| {
         if state.spotify.turn == turn {
            state.spotify.lines = lines;
         }
      });
   };
   let Some(track) = spotify::player()
      .track
      .filter(|track| !track.id.is_empty() && options::on(options::SPOTIFY_LYRICS))
   else {
      return;
   };
   let missing = STATE.with_borrow(|state| state.missing.has(&track.id));
   let artist = track.artists.first().map_or("", String::as_str);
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
   put(lines.clone());
   if let Some(to) = options::conversion()
      && let Some(lines) = lyrics::converted(&track.id, lines.as_deref(), &to, current).await
   {
      put(Some(lines));
   }
   draw();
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

struct MusicControls;

#[sunbird_sdk::plugin(
   platform: "desktop",
   tags: Hook,
   grants: [gateway, discord_read, http, local_sockets],
   description: "Music Controls and Lyrics for multiple services",
   version: "1.0.1",
   min_sunbird: "2026.12.23.1730",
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
      STATE.with_borrow_mut(|state| state._hooks = hooks);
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
         options::POSITION => {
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

   async fn deferred(tag: Hook, id: u64) {
      match tag {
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

   async fn ui_event(tag: Hook, event: UiEvent, _place: Place) {
      if !matches!(event, UiEvent::Press) {
         return;
      }
      let restarts = options::on(options::RESTARTS);
      match tag {
         Hook::SpotifyShuffle => spotify::shuffle().await,
         Hook::SpotifyPrevious => spotify::previous(restarts).await,
         Hook::SpotifyPlay => spotify::toggle().await,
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

   async fn gateway_event(tag: Hook, _payload: &Payload) {
      if tag == Hook::Connections {
         spotify::linked();
      } else if uses_spotify() {
         spotify::changed();
      }
   }

   async fn account_switched(_user: u64) {
      spotify::reset();
   }
}
