//! Brings back every call sound Discord has shipped, to pick from, shuffle, or
//! follow the year with.

mod page;
mod tunes;

use std::{
   cell::RefCell,
   collections::{
      BTreeMap,
      BTreeSet,
   },
};

use page::Set;
use sunbird::plugin::{
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      defer,
      local_offset,
      now,
      sleep,
   },
   http::{
      Method,
      Request,
      fetch,
   },
   log::{
      Level,
      write,
   },
   settings::Value,
   sounds::{
      SoundSource,
      keep_file,
      kept_files,
      names,
      preview,
      replace,
      stop_preview,
   },
   tweaks::Held,
   ui::{
      UiError,
      toast,
   },
};
use sunbird_sdk::Event;
use tunes::{
   Choice,
   Origin,
   Season,
   Tune,
   Way,
   candidates,
   date,
   pick,
   season,
};

const ASSETS: &str = "https://discord.com/assets";
const HOUR_MS: u64 = 3_600_000;
const DAY_MS: i64 = 86_400_000;
/// Between two of the downloads that fetch every tune ahead of time.
const GAP_MS: u32 = 2_000;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   CallEnded,
   /// Looks whether the date changed the season.
   Season,
   /// Fetches the tunes that aren't kept yet.
   Fetch,
}

/// What a way of calling plays now.
#[derive(Default)]
struct Playing {
   set:   Option<Set>,
   tune:  Option<&'static Tune>,
   /// Counts the picks, so a slow download can tell it is no longer wanted.
   turn:  u64,
   _held: Vec<Held>,
}

#[derive(Default)]
struct State {
   names:   Vec<String>,
   /// The kept files' ids by name.
   files:   BTreeMap<String, String>,
   /// Tunes Discord no longer serves, by file name.
   gone:    BTreeSet<String>,
   /// Files on their way.
   coming:  BTreeSet<String>,
   playing: BTreeMap<Way, Playing>,
   season:  Option<Season>,
   /// Whose tune the user is trying out.
   heard:   Option<Way>,
   /// Counts the presses, so one that waited on a download knows it is out of
   /// date.
   presses: u32,
   luck:    u64,
   _ended:  Option<Subscription>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

fn season_now() -> Option<Season> {
   let at = now();
   let local = i64::try_from(at).unwrap_or_default()
      + i64::from(local_offset(at).unwrap_or_default()) * 1000;
   let (month, day) = date(local.div_euclid(DAY_MS));
   season(month, day)
}

/// `SplitMix64`.
fn next_luck(luck: &mut u64) -> u64 {
   *luck = luck.wrapping_add(0x9E37_79B9_7F4A_7C15);
   let mut z = *luck;
   z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
   z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
   z ^ (z >> 31)
}

/// Downloads `tune` and keeps it, unless it is kept already. One download
/// serves everyone who asks meanwhile.
async fn get(way: Way, tune: &Tune) -> Result<SoundSource, String> {
   let file = way.file(tune);
   while STATE.with_borrow(|state| state.coming.contains(&file)) {
      sleep(100).await;
   }
   STATE.with_borrow_mut(|state| state.coming.insert(file.clone()));
   let got = download(way, tune).await;
   STATE.with_borrow_mut(|state| state.coming.remove(&file));
   got
}

async fn download(way: Way, tune: &Tune) -> Result<SoundSource, String> {
   let asset = match tune.from {
      Origin::Discord(name) => return Ok(SoundSource::Bundled(name.to_owned())),
      Origin::Web(asset) => asset,
   };
   let file = way.file(tune);
   if let Some(id) = STATE.with_borrow(|state| state.files.get(&file).cloned()) {
      return Ok(SoundSource::File(id));
   }
   let answer = fetch(Request {
      method:  Method::Get,
      url:     format!("{ASSETS}/{asset}.mp3"),
      headers: vec![],
      body:    None,
   })
   .await
   .map_err(|err| format!("{err:?}"))?;
   if answer.status != 200 {
      if answer.status == 404 {
         STATE.with_borrow_mut(|state| state.gone.insert(file));
      }
      return Err(format!("Discord answered {}", answer.status));
   }
   let kept = keep_file(file.clone(), answer.body)
      .await
      .map_err(|err| err.name().to_owned())?;
   STATE.with_borrow_mut(|state| state.files.insert(file, kept.id.clone()));
   Ok(SoundSource::File(kept.id))
}

/// Picks the next tune for `way` and has Discord play it.
async fn settle(way: Way) {
   let set = page::read(way);
   let (tune, turn) = STATE.with_borrow_mut(|state| {
      let State {
         names,
         gone,
         playing,
         season,
         luck,
         ..
      } = state;
      let tunes = candidates(way, &set.choice, &set.shuffled, *season, |tune| {
         page::has(names, tune) && !gone.contains(&way.file(tune))
      });
      let playing = playing.entry(way).or_default();
      playing.turn += 1;
      playing.set = Some(set.clone());
      let last = playing.tune.map(|tune| tune.id);
      (pick(&tunes, last, next_luck(luck)), playing.turn)
   });
   let source = match tune {
      Some(tune) => {
         match get(way, tune).await {
            Ok(source) => Some(source),
            Err(why) => {
               write(Level::Warn, &format!("{}: {why}", way.file(tune)));
               if matches!(set.choice, Choice::Tune(_)) {
                  toast(&format!("Couldn't get the {} ringtone.", tune.label));
               }
               None
            },
         }
      },
      None => None,
   };
   STATE.with_borrow_mut(|state| {
      let State { names, playing, .. } = state;
      let playing = playing.entry(way).or_default();
      if playing.turn != turn {
         return;
      }
      let Some((tune, source)) = tune.zip(source) else {
         // Discord's own sounds, until a call brings another pick.
         playing.tune = None;
         playing._held.clear();
         return;
      };
      let held = way
         .played()
         .iter()
         .filter(|&&name| names.iter().any(|known| known == name))
         .filter_map(|name| {
            replace(name, &source, set.volume)
               .map_err(|err| write(Level::Warn, &format!("{name}: {}", err.name())))
               .ok()
         })
         .collect();
      playing.tune = Some(tune);
      playing._held = held;
   });
}

fn show() {
   let (names, heard) = STATE.with_borrow(|state| (state.names.clone(), state.heard));
   page::define(&names, heard, false);
}

/// Plays what `way` is set to until it ends or the user presses again.
async fn try_out(way: Way) {
   let (press, stop) = STATE.with_borrow_mut(|state| {
      state.presses = state.presses.wrapping_add(1);
      let stop = state.heard.take_if(|heard| *heard == way).is_some();
      if !stop {
         state.heard = Some(way);
      }
      (state.presses, stop)
   });
   show();
   if stop {
      stop_preview();
      return;
   }
   let current = || STATE.with_borrow(|state| state.presses == press);
   let set = page::read(way);
   // Every press lets another one be heard, and one just chosen may still be on
   // its way.
   settle(way).await;
   let tune = STATE.with_borrow(|state| {
      let playing = state.playing.get(&way);
      playing.and_then(|playing| playing.tune).or_else(|| {
         // A chosen one that is missing said so.
         (!matches!(set.choice, Choice::Tune(_)))
            .then(|| way.tune(tunes::CLASSIC))
            .flatten()
      })
   });
   if let Some(tune) = tune {
      let played = match get(way, tune).await {
         Ok(_) if !current() => Ok(()),
         Ok(source) => {
            preview(source, set.volume)
               .await
               .map_err(|err| err.name().to_owned())
         },
         Err(why) => Err(why),
      };
      if let Err(why) = played {
         write(Level::Warn, &format!("previewing {}: {why}", tune.id));
         toast(&format!("Couldn't play the {} ringtone.", tune.label));
      }
   }
   // Another press may have taken over by now.
   if current() {
      STATE.with_borrow_mut(|state| state.heard = None);
      show();
   }
}

/// The first tune that is neither kept nor known to be gone.
fn missing() -> Option<(Way, &'static Tune)> {
   STATE.with_borrow(|state| {
      Way::BOTH
         .into_iter()
         .flat_map(|way| way.tunes().iter().map(move |tune| (way, tune)))
         .find(|(way, tune)| {
            let file = way.file(tune);
            matches!(tune.from, Origin::Web(_))
               && !state.files.contains_key(&file)
               && !state.gone.contains(&file)
         })
   })
}

struct AllDiscordRingtones;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [gateway, http],
   tags: Hook,
   description: "Brings back every call sound Discord ever released: pick one, shuffle them, or let the season decide (Desktop)",
   version: "1.0.0",
   min_sunbird: "2026.12.23.1730",
   author: "Cindercord",
)]
impl Plugin for AllDiscordRingtones {
   async fn init() -> Result<(), String> {
      let found = match names() {
         Ok(names) => names,
         Err(UiError::NotFoundInThisBuild) => {
            write(Level::Warn, "This Discord build has no replaceable sounds.");
            return Ok(());
         },
         Err(err) => return Err(format!("sounds: {}", err.name())),
      };
      let kept = kept_files().map_err(|err| format!("sound files: {}", err.name()))?;
      // Saved values only show for settings already on the page.
      page::define(&found, None, true);
      page::define(&found, None, false);
      let ended = subscribe(Hook::CallEnded.into(), Event::CallDelete.name(), Filter {
         channel: None,
         guild:   None,
         author:  None,
      })
      .map_err(|err| {
         write(
            Level::Warn,
            &format!("one tune until a restart: {}", err.name()),
         );
      });
      STATE.with_borrow_mut(|state| {
         state.names = found;
         state.files = kept.into_iter().map(|file| (file.name, file.id)).collect();
         state.season = season_now();
         state.luck = now();
         state._ended = ended.ok();
      });
      for way in Way::BOTH {
         settle(way).await;
      }
      defer(Hook::Season.into(), 0);
      defer(Hook::Fetch.into(), 0);
      Ok(())
   }

   async fn gateway_event(_tag: Hook, _payload: &Payload) {
      for way in Way::BOTH {
         if matches!(page::read(way).choice, Choice::Shuffle | Choice::Season) {
            settle(way).await;
         }
      }
   }

   async fn deferred(tag: Hook, _id: u64) {
      match tag {
         Hook::Season => {
            sleep(u32::try_from(HOUR_MS - now() % HOUR_MS).unwrap_or(GAP_MS)).await;
            let today = season_now();
            let turned =
               STATE.with_borrow_mut(|state| std::mem::replace(&mut state.season, today) != today);
            for way in Way::BOTH {
               if turned && page::read(way).choice == Choice::Season {
                  settle(way).await;
               }
            }
            defer(Hook::Season.into(), 0);
         },
         Hook::Fetch => {
            sleep(GAP_MS).await;
            let Some((way, tune)) = missing() else {
               return;
            };
            match get(way, tune).await {
               Ok(_) => defer(Hook::Fetch.into(), 0),
               // Offline, or Discord has had enough: the next start goes on.
               Err(why) => {
                  write(Level::Info, &format!("{}: {why}", way.file(tune)));
                  if missing().is_some_and(|next| next != (way, tune)) {
                     defer(Hook::Fetch.into(), 0);
                  }
               },
            }
         },
         Hook::CallEnded => {},
      }
   }

   async fn setting_changed(key: String, _value: Value) {
      let Some((way, part)) = page::split(&key) else {
         return;
      };
      if part == page::TUNE {
         show();
      }
      // A slider sends every step, and a list what it had.
      let changed = STATE.with_borrow(|state| {
         state
            .playing
            .get(&way)
            .and_then(|playing| playing.set.clone())
            != Some(page::read(way))
      });
      if changed {
         settle(way).await;
      }
   }

   async fn setting_pressed(key: String) {
      if let Some((way, page::PREVIEW)) = page::split(&key) {
         try_out(way).await;
      }
   }
}
