//! `Animalese`, a port of Equicord's.

#![allow(
   unreachable_patterns,
   reason = "Low and Lowest share a value, as in the original"
)]

mod audio;
mod synth;

use std::cell::{
   Cell,
   RefCell,
};

use sunbird::plugin::{
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      current_user,
      defer,
      now,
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
   sounds::{
      delete_file,
      kept_files,
   },
   ui::current_place,
};
use sunbird_sdk::Event;

const SOUNDS: &str = "https://raw.githubusercontent.com/Equicord/Equibored/main/sounds/animalese";
const LOAD: u32 = 0;
/// What a length limit of 0 stands for.
const NO_LIMIT_SET: f64 = 100.0;

#[derive(Clone, Copy, sunbird_sdk::Choice)]
enum Quality {
   #[choice(value = "high", label = "High")]
   High,
   #[choice(value = "med", label = "Medium")]
   Medium,
   #[choice(value = "low", label = "Low")]
   Low,
   #[choice(value = "low", label = "Lowest")]
   Lowest,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(key = "marks:volume", title = "", description = "0,0.1,0.25,0.5,0.6,0.75,1")]
   _volume_marks:        (),
   #[setting(
      key = "volume",
      title = "Volume",
      description = "Volume of the animalese sound",
      min = 0.0,
      max = 1.0,
      step = 0.01,
      default = 0.5
   )]
   volume:               f64,
   #[setting(key = "marks:speed", title = "", description = "0.5,0.75,1,1.25,1.5")]
   _speed_marks:         (),
   #[setting(
      key = "speed",
      title = "Speed",
      description = "Speed of the animalese sound",
      min = 0.5,
      max = 1.5,
      step = 0.01,
      default = 1.0
   )]
   speed:                f64,
   #[setting(
      key = "marks:pitch",
      title = "",
      description = "0.75,0.8,0.85,1,1.15,1.25,1.35,1.5"
   )]
   _pitch_marks:         (),
   #[setting(
      key = "pitch",
      title = "Pitch",
      description = "Pitch multiplier",
      min = 0.75,
      max = 1.5,
      step = 0.01,
      default = 1.0
   )]
   pitch:                f64,
   #[setting(
      key = "messageLengthLimit",
      title = "Message Length Limit",
      description = "Maximum length of message to process",
      default = 50.0
   )]
   message_length_limit: f64,
   #[setting(
      key = "processOwnMessages",
      title = "Process Own Messages",
      description = "Enable to yap your own messages too",
      default = true
   )]
   process_own_messages: bool,
   #[setting(
      key = "soundQuality",
      title = "Sound Quality",
      description = "Quality of sound to use",
      default = Quality::High
   )]
   sound_quality:        Quality,
}

thread_local! {
   /// The clips loaded so far, in order.
   static CLIPS: RefCell<Vec<Vec<i16>>> = const { RefCell::new(Vec::new()) };
   static SEED: Cell<u64> = const { Cell::new(0) };
   static HOOK: RefCell<Option<Subscription>> = const { RefCell::new(None) };
}

/// 0 to 1, from SplitMix64.
#[expect(
   clippy::cast_precision_loss,
   reason = "53 bits, which a float holds exactly"
)]
fn random() -> f64 {
   let seed = SEED.get().wrapping_add(0x9E37_79B9_7F4A_7C15);
   SEED.set(seed);
   let mut mixed = (seed ^ (seed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
   mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
   ((mixed ^ (mixed >> 31)) >> 11) as f64 / (1u64 << 53) as f64
}

async fn load() -> Result<(), String> {
   let quality = Options::load().sound_quality.as_str();
   for number in 1..=synth::CLIPS {
      let url = format!("{SOUNDS}/{quality}/sound{number:02}.wav");
      let response = fetch(Request {
         method:  Method::Get,
         url:     url.clone(),
         headers: Vec::new(),
         body:    None,
      })
      .await?;
      if !(200..300).contains(&response.status) {
         return Err("Network response was not OK".to_owned());
      }
      let clip = synth::samples(&response.body).ok_or_else(|| format!("Unable to decode {url}"))?;
      CLIPS.with_borrow_mut(|clips| clips.push(clip));
   }
   Ok(())
}

/// Whether `/https?:\/\/[^\s]+/` finds something in `text`.
fn has_link(text: &str) -> bool {
   ["http://", "https://"].iter().any(|scheme| {
      text.match_indices(scheme).any(|(at, _)| {
         text[at + scheme.len()..]
            .chars()
            .next()
            .is_some_and(|next| !next.is_whitespace() && next != '\u{feff}')
      })
   })
}

#[expect(clippy::cast_precision_loss, reason = "a message's length")]
fn wanted(content: &str, author: Option<u64>, options: &Options) -> bool {
   let limit = if options.message_length_limit == 0.0 || options.message_length_limit.is_nan() {
      NO_LIMIT_SET
   } else {
      options.message_length_limit
   };
   !has_link(content)
      && content.encode_utf16().count() as f64 <= limit
      && (options.process_own_messages || author.is_none() || author != current_user())
}

struct Animalese;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [gateway, http, surfaces],
   description: "Plays animal crossing animalese for every message sent (they yap a lot)",
   version: "1.0.0",
   min_sunbird: "2026.12.19.2012",
   author: "ryanamay, Mocha",
)]
impl Plugin for Animalese {
   async fn init() -> Result<(), String> {
      SEED.set(now());
      // A sound that was playing when the plugin last stopped.
      for file in kept_files().unwrap_or_default() {
         let _ = delete_file(&file.id);
      }
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      HOOK.set(Some(subscribe(0, Event::MessageCreate.name(), all)?));
      defer(LOAD, 0);
      Ok(())
   }

   async fn deferred(_tag: u32, _id: u64) {
      if let Err(err) = load().await {
         write(Level::Error, &err);
      }
   }

   async fn gateway_event(_tag: u32, payload: &Payload) {
      let channel = payload.channel();
      if channel.is_none() || channel != current_place().channel {
         return;
      }
      let Some(message) = payload.message() else {
         return;
      };
      let author = message.author();
      if author.as_ref().is_some_and(|author| author.bot()) {
         return;
      }
      let Some(content) = message.content().filter(|content| !content.is_empty()) else {
         return;
      };
      let options = Options::load();
      if !wanted(&content, author.and_then(|author| author.id()), &options) {
         return;
      }
      let lower = content.to_lowercase();
      let letters = synth::letters(&lower);
      if letters.is_empty() {
         return;
      }
      let sound = CLIPS.with_borrow(|clips| {
         synth::speak(
            clips,
            &letters,
            lower.ends_with('?'),
            options.speed,
            options.pitch,
            random,
         )
      });
      if let Some(sound) = sound
         && let Err(err) = audio::play(sound, options.volume).await
      {
         write(Level::Error, &format!("playing: {}", err.name()));
      }
   }
}
