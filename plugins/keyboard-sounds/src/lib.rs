//! `KeyboardSounds`, a port of Equicord's.

mod audio;
mod packs;

use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::HashSet,
};

use exports::sunbird::plugin::ui_handler::Event;
use packs::Pack;
use sunbird::plugin::{
   host::{
      defer,
      now,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   surfaces::{
      Listener,
      listen,
   },
   types::Place,
   ui::{
      Mounted,
      Shortcut,
      UiError,
      add_shortcut,
   },
};
use sunbird_sdk::{
   AudioKind,
   ComposerKind,
   Surface,
};

/// How many players each file gets.
const PLAYERS: usize = 3;
/// A deferred call that loads the sounds.
const LOAD: u64 = 0;
/// A deferred call for a pressed key of the tag's kind.
const PRESS: u64 = 1;
/// A deferred call for a sound that had to load first, plus its player.
const START: u64 = 2;

/// The kinds of key with sounds of their own, which tag their shortcuts.
#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Kind {
   Backspace,
   Enter,
   Arrow,
   Other,
}

impl Kind {
   const ALL: [Self; 4] = [Self::Backspace, Self::Enter, Self::Arrow, Self::Other];
}

#[derive(Clone, Copy, sunbird_sdk::Choice)]
enum SoundPack {
   #[choice(value = "operagx", label = "OperaGX")]
   OperaGx,
   #[choice(value = "osu", label = "osu!")]
   Osu,
}

impl SoundPack {
   const fn pack(self) -> &'static Pack {
      match self {
         Self::OperaGx => &packs::OPERA_GX,
         Self::Osu => &packs::OSU,
      }
   }
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(key = "marks:volume", title = "", description = "0,25,50,75,100")]
   _volume_marks: (),
   #[setting(
      key = "volume",
      title = "Volume",
      description = "Volume of the keyboard sounds.",
      min = 0.0,
      max = 100.0,
      step = 1.0,
      default = 100.0
   )]
   volume:        f64,
   #[setting(
      key = "soundPack",
      title = "Sound Pack",
      description = "Sound pack to use.",
      default = SoundPack::OperaGx
   )]
   sound_pack:    SoundPack,
}

struct Player {
   url:     String,
   playing: bool,
   /// Whether it starts once its file is there.
   waiting: bool,
   /// What it plays now: the host's id, or a number of our own for a sound
   /// that plays alone.
   run:     Option<u64>,
}

struct Set {
   pack:    &'static Pack,
   volume:  f64,
   /// By [`Kind::ALL`].
   players: [Vec<Player>; 4],
}

thread_local! {
   static SET: RefCell<Option<Set>> = const { RefCell::new(None) };
   static SEED: Cell<u64> = const { Cell::new(0) };
   static RUNS: Cell<u64> = const { Cell::new(0) };
   static KEYS: RefCell<Vec<Mounted>> = const { RefCell::new(Vec::new()) };
   /// The keys heard as shortcuts, and whether with Shift.
   static HEARD: RefCell<HashSet<(String, bool)>> = RefCell::new(HashSet::new());
   static LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
}

/// A number below `end`, from SplitMix64.
fn random(end: usize) -> usize {
   let seed = SEED.get().wrapping_add(0x9E37_79B9_7F4A_7C15);
   SEED.set(seed);
   let mut mixed = (seed ^ (seed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
   mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
   mixed ^= mixed >> 31;
   usize::try_from(mixed % u64::try_from(end.max(1)).unwrap_or(1)).unwrap_or(0)
}

/// Stops every sound and sets up the ones of the chosen pack.
fn assign(options: &Options) {
   let before = SET.take();
   for player in before.iter().flat_map(|set| set.players.iter().flatten()) {
      if let Some(run) = player.run {
         audio::stop(run);
      }
   }
   audio::stop_alone();
   let pack = options.sound_pack.pack();
   let players = Kind::ALL.map(|kind| {
      let urls = pack.urls(kind);
      (0..PLAYERS)
         .flat_map(|_| urls.iter().cloned())
         .map(|url| {
            Player {
               url,
               playing: false,
               waiting: false,
               run: None,
            }
         })
         .collect()
   });
   SET.set(Some(Set {
      pack,
      volume: options.volume,
      players,
   }));
}

async fn load() {
   let pack = Options::load().sound_pack.pack();
   for url in Kind::ALL.into_iter().flat_map(|kind| pack.urls(kind)) {
      if let Err(err) = audio::load(&url).await {
         write(Level::Error, &err);
         continue;
      }
      SET.with_borrow(|set| {
         let players = set.iter().flat_map(|set| Kind::ALL.into_iter().zip(&set.players));
         for (kind, players) in players {
            for (id, player) in (START..).zip(players) {
               if player.waiting && player.url == url {
                  defer(kind.into(), id);
               }
            }
         }
      });
   }
}

/// Picks the player for a key of `kind`, one that isn't playing if there is
/// one, and returns whose it is and its place.
fn pick(kind: Kind) -> Option<(Kind, usize)> {
   SET.with_borrow_mut(|set| {
      let set = set.as_mut()?;
      let of = set.pack.sounds_of(kind)?;
      let players = set.players.get_mut(of as usize)?;
      let free = players
         .iter()
         .enumerate()
         .filter(|(_, player)| !player.playing)
         .map(|(at, _)| at)
         .collect::<Vec<_>>();
      let at = if free.is_empty() {
         random(players.len())
      } else {
         free[random(free.len())]
      };
      let player = players.get_mut(at)?;
      player.playing = true;
      player.waiting = true;
      if let Some(run) = player.run.take() {
         audio::stop(run);
      }
      Some((of, at))
   })
}

/// Runs `with` on player `at` of `of`, and gives the volume along.
fn player<T>(of: Kind, at: usize, with: impl FnOnce(&mut Player, f64) -> T) -> Option<T> {
   SET.with_borrow_mut(|set| {
      let set = set.as_mut()?;
      let volume = set.volume;
      Some(with(set.players.get_mut(of as usize)?.get_mut(at)?, volume))
   })
}

fn runs(of: Kind, at: usize, run: u64) {
   player(of, at, |player, _| {
      player.run = Some(run);
      player.waiting = false;
   });
}

/// Sound `run` played to its end. The original's callback always frees the last
/// player of the kind rather than the one that ended, so that one plays most.
fn ended(run: u64) {
   SET.with_borrow_mut(|set| {
      let players = set
         .iter_mut()
         .flat_map(|set| &mut set.players)
         .find(|players| players.iter().any(|player| player.run == Some(run)));
      let Some(players) = players else {
         return;
      };
      for player in players.iter_mut().filter(|player| player.run == Some(run)) {
         player.run = None;
      }
      if let Some(last) = players.last_mut() {
         last.playing = false;
      }
   });
}

/// Starts player `at` of `of` if it waits, or leaves that to [`load`] while its
/// file isn't there.
async fn start(of: Kind, at: usize) -> Result<(), UiError> {
   let waits = player(of, at, |player, volume| {
      player.waiting.then(|| (player.url.clone(), volume))
   });
   let Some((url, volume)) = waits.flatten() else {
      return Ok(());
   };
   if let Some(run) = audio::play(&url, volume)? {
      runs(of, at, run);
   } else if audio::alone(&url) {
      let run = RUNS.get() + 1;
      RUNS.set(run);
      runs(of, at, run);
      audio::play_alone(&url, volume).await?;
      ended(run);
   }
   Ok(())
}

async fn pressed(kind: Kind) -> Result<(), UiError> {
   match pick(kind) {
      Some((of, at)) => start(of, at).await,
      None => Ok(()),
   }
}

/// Watches every key, with and without Shift. One with Ctrl or Alt would be
/// taken from Discord, so those are only heard in the message box, by
/// [`unheard`].
fn watch() -> Result<Vec<Mounted>, String> {
   let mut held = Vec::new();
   let mut refused = None;
   for (kind, key) in packs::keys() {
      for shift in [false, true] {
         let shortcut = Shortcut {
            key: key.clone(),
            ctrl: false,
            shift,
            alt: false,
         };
         match add_shortcut(kind.into(), &shortcut) {
            Ok(mounted) => {
               held.push(mounted);
               HEARD.with_borrow_mut(|heard| heard.insert((key.clone(), shift)));
            },
            Err(err) => refused = Some(err),
         }
      }
   }
   match refused {
      Some(err) if held.is_empty() => Err(format!("no keys to hear: {}", err.name())),
      _ => Ok(held),
   }
}

/// The kind of a key pressed in the message box that no shortcut hears.
fn unheard(payload: &str) -> Option<Kind> {
   let press = Value::parse(payload)?;
   let on = |name: &str| press.get(name).and_then(|on| on.boolean()) == Some(true);
   if on("repeat") {
      return None;
   }
   let key = press.get("key")?.text()?;
   let combined = on("ctrl") || on("alt") || on("meta");
   if !combined && HEARD.with_borrow(|heard| heard.contains(&(key.to_ascii_lowercase(), on("shift"))))
   {
      return None;
   }
   packs::kind_of(&key)
}

fn report(played: Result<(), UiError>) {
   if let Err(err) = played {
      write(Level::Warn, &format!("playing: {}", err.name()));
   }
}

struct KeyboardSounds;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   tags: Kind,
   grants: [http, surfaces],
   description: "Adds OperaGX or osu! sound effects when typing on your keyboard.",
   version: "1.0.0",
   min_sunbird: "2026.12.19.2012",
   author: "HypedDomi, Etorix",
)]
impl Plugin for KeyboardSounds {
   async fn init() -> Result<(), String> {
      SEED.set(now());
      assign(&Options::load());
      KEYS.set(watch()?);
      let mut listeners = Vec::new();
      for (area, kind) in [
         (Surface::Audio, AudioKind::PlaybackEnded.name()),
         (Surface::Composer, ComposerKind::Key.name()),
      ] {
         match listen(0, area.name(), kind, "null") {
            Ok(listener) => listeners.push(listener),
            Err(UiError::NotOnThisPlatform) => {},
            Err(err) => write(Level::Warn, &format!("{kind}: {}", err.name())),
         }
      }
      LISTENERS.set(listeners);
      defer(0, LOAD);
      Ok(())
   }

   async fn deferred(kind: Kind, id: u64) {
      let played = match id {
         LOAD => {
            load().await;
            return;
         },
         PRESS => pressed(kind).await,
         _ => start(kind, usize::try_from(id - START).unwrap_or(usize::MAX)).await,
      };
      report(played);
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      assign(&options);
      load().await;
   }

   async fn ui_event(kind: Kind, event: Event, _place: Place) {
      if matches!(event, Event::Press) {
         report(pressed(kind).await);
      }
   }

   fn surface_filter(_tag: Kind, _area: String, _kind: String, payload: String) -> Option<String> {
      if let Some(kind) = unheard(&payload) {
         defer(kind.into(), PRESS);
      }
      None
   }

   async fn surface_event(_tag: Kind, _area: String, _kind: String, payload: String) {
      if let Some(run) = audio::id_in(&payload) {
         ended(run);
      }
   }
}
