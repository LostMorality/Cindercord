//! User and stream volumes above Discord's own ceiling, kept out of the
//! settings it syncs, for the `volume-boost-<n>` tweak.
//!
//! Phoenix has one copy of each volume, in the account's synced settings
//! (`PreloadedUserSettings.audio_context_settings`). What it saves to the API
//! is capped at 200 here, and the boosted volumes are kept in [`FILE`]. The
//! settings Discord sends back would put the capped ones in their place, so
//! while the tweak is held those get the boosted ones again, as Equicord's
//! `VolumeBooster` keeps a local volume above 200 over the synced one.

use std::{
   borrow::Cow,
   collections::BTreeMap,
   ops::Range,
   path::PathBuf,
   sync::{
      Mutex,
      PoisonError,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
};

use base64::{
   Engine,
   engine::general_purpose::STANDARD,
};
use serde::{
   Deserialize,
   Serialize,
};

/// The highest volume Discord syncs, an amplitude in percent.
pub const SYNCED_MAX: f32 = 200.0;
/// Where Phoenix saves the settings the volumes are in.
const SETTINGS_PATH: &str = "/users/@me/settings-proto/1";
/// `PreloadedUserSettings`, among the kinds of settings.
const PRELOADED: u32 = 1;
const FILE: &str = "volume-boosts.json";

/// The boosted volumes, by the user or the stream's owner.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Boosts {
   user:   BTreeMap<u64, f32>,
   stream: BTreeMap<u64, f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Context {
   User,
   Stream,
}

impl Boosts {
   const fn of(&mut self, context: Context) -> &mut BTreeMap<u64, f32> {
      match context {
         Context::User => &mut self.user,
         Context::Stream => &mut self.stream,
      }
   }
}

/// One user's entry in the audio settings.
struct Entry {
   context: Context,
   id:      u64,
   /// Where its volume sits, unless it is 0 and left out.
   volume:  Option<Range<usize>>,
}

/// None until first used.
static BOOSTS: Mutex<Option<Boosts>> = Mutex::new(None);
static HELD: AtomicBool = AtomicBool::new(false);

/// Whether a plugin holds the tweak, so boosted volumes win over synced ones.
pub fn hold(on: bool) {
   HELD.store(on, Ordering::Release);
}

/// `body` of Discord's own `method path` with each volume it saves capped at
/// [`SYNCED_MAX`], or `None` when nothing changes. Remembers those above it.
#[must_use]
pub fn cap_request(method: &str, path: &str, body: &[u8]) -> Option<Vec<u8>> {
   if !method.eq_ignore_ascii_case("PATCH") || !is_settings(path) {
      return None;
   }
   let text = std::str::from_utf8(body).ok()?;
   let encoded = serde_json::from_str::<Saved>(text).ok()?.settings?;
   let mut proto = STANDARD.decode(encoded).ok()?;
   let capped = remember(|boosts| cap(&mut proto, boosts))?;
   capped.then(|| put(text, encoded, &proto).into_bytes())
}

/// Whether the answer to `method path` carries the synced volumes.
#[must_use]
pub fn answers(path: &str) -> bool {
   HELD.load(Ordering::Acquire) && is_settings(path)
}

/// The answer to a request [`answers`] picked, with the boosted volumes put
/// back.
#[must_use]
pub fn raise_answer(body: Vec<u8>) -> Vec<u8> {
   let raised = std::str::from_utf8(&body).ok().and_then(|text| {
      let encoded = serde_json::from_str::<Saved>(text).ok()?.settings?;
      raise_in(text, encoded)
   });
   raised.map_or(body, String::into_bytes)
}

/// The payload of gateway event `name` with the boosted volumes put back, or
/// `None` when it carries none.
#[must_use]
pub fn raise_event(name: &str, json: &str) -> Option<String> {
   if !matches!(name, "READY" | "USER_SETTINGS_PROTO_UPDATE") || !HELD.load(Ordering::Acquire) {
      return None;
   }
   let encoded = if name == "READY" {
      serde_json::from_str::<Ready>(json).ok()?.user_settings_proto?
   } else {
      let settings = serde_json::from_str::<Update>(json).ok()?.settings;
      (settings.kind == PRELOADED).then_some(settings.proto)?
   };
   raise_in(json, encoded)
}

// Base64 has nothing JSON escapes, so each is borrowed from the text and can be
// replaced where it sits.
#[derive(Deserialize)]
struct Saved<'a> {
   #[serde(borrow)]
   settings: Option<&'a str>,
}

#[derive(Deserialize)]
struct Ready<'a> {
   #[serde(borrow)]
   user_settings_proto: Option<&'a str>,
}

#[derive(Deserialize)]
struct Update<'a> {
   #[serde(borrow)]
   settings: Settings<'a>,
}

#[derive(Deserialize)]
struct Settings<'a> {
   #[serde(rename = "type")]
   kind:  u32,
   #[serde(borrow)]
   proto: &'a str,
}

fn is_settings(path: &str) -> bool {
   path.split('?').next() == Some(SETTINGS_PATH)
}

fn raise_in(text: &str, encoded: &str) -> Option<String> {
   let mut proto = STANDARD.decode(encoded).ok()?;
   let raised = with_boosts(|boosts| raise(&mut proto, boosts))?;
   raised.then(|| put(text, encoded, &proto))
}

/// `text` with `proto` in the place of `encoded`, a part of it.
fn put(text: &str, encoded: &str, proto: &[u8]) -> String {
   let at = encoded.as_ptr() as usize - text.as_ptr() as usize;
   [
      Cow::Borrowed(&text[..at]),
      STANDARD.encode(proto).into(),
      Cow::Borrowed(&text[at + encoded.len()..]),
   ]
   .concat()
}

/// Caps every volume in `proto`, keeps those that were above in `boosts` and
/// drops the others it names, and returns whether any was above. `None` when
/// `proto` has no audio settings, or does not parse.
fn cap(proto: &mut [u8], boosts: &mut Boosts) -> Option<bool> {
   let mut capped = false;
   for entry in entries(proto)? {
      boosts.of(entry.context).remove(&entry.id);
      let Some(bytes) = entry.volume.and_then(|at| proto.get_mut(at)) else {
         continue;
      };
      let volume = f32::from_le_bytes((&*bytes).try_into().ok()?);
      if volume > SYNCED_MAX {
         boosts.of(entry.context).insert(entry.id, volume);
         bytes.copy_from_slice(&SYNCED_MAX.to_le_bytes());
         capped = true;
      }
   }
   Some(capped)
}

/// Puts each of `boosts` back in `proto`, and returns whether any was.
fn raise(proto: &mut [u8], boosts: &mut Boosts) -> Option<bool> {
   let mut raised = false;
   for entry in entries(proto)? {
      if let Some(boost) = boosts.of(entry.context).get(&entry.id)
         && let Some(bytes) = entry.volume.and_then(|at| proto.get_mut(at))
      {
         bytes.copy_from_slice(&boost.to_le_bytes());
         raised = true;
      }
   }
   Some(raised)
}

/// `PreloadedUserSettings.audio_context_settings` (16), whose `user` (1) and
/// `stream` (2) map each id to an `AudioContextSetting { muted = 1, volume = 2,
/// modified_at = 3, soundboard_muted = 4 }`.
fn entries(proto: &[u8]) -> Option<Vec<Entry>> {
   const AUDIO: u64 = 16;
   let mut found = Vec::new();
   let mut any = false;
   for audio in fields(proto, 0..proto.len())? {
      if (audio.number, audio.wire) != (AUDIO, BYTES) {
         continue;
      }
      any = true;
      for entry in fields(proto, audio.value)? {
         let context = match (entry.number, entry.wire) {
            (1, BYTES) => Context::User,
            (2, BYTES) => Context::Stream,
            _ => continue,
         };
         let (mut id, mut volume) = (0, None);
         for part in fields(proto, entry.value)? {
            match (part.number, part.wire) {
               (1, FIXED64) => id = u64::from_le_bytes(proto[part.value].try_into().ok()?),
               (2, BYTES) => {
                  volume = fields(proto, part.value)?
                     .into_iter()
                     .rfind(|field| (field.number, field.wire) == (2, FIXED32))
                     .map(|field| field.value);
               },
               _ => {},
            }
         }
         found.push(Entry {
            context,
            id,
            volume,
         });
      }
   }
   any.then_some(found)
}

const VARINT: u8 = 0;
const FIXED64: u8 = 1;
const BYTES: u8 = 2;
const FIXED32: u8 = 5;

struct Field {
   number: u64,
   wire:   u8,
   value:  Range<usize>,
}

/// The fields of the protobuf message at `span` of `bytes`, or `None` when it
/// is cut short or uses a group, which no settings message does.
fn fields(bytes: &[u8], span: Range<usize>) -> Option<Vec<Field>> {
   let mut at = span.start;
   let bytes = bytes.get(..span.end)?;
   let varint = |at: &mut usize| {
      let mut value = 0;
      for shift in (0..64).step_by(7) {
         let byte = *bytes.get(*at)?;
         *at += 1;
         value |= u64::from(byte & 0x7F) << shift;
         if byte & 0x80 == 0 {
            return Some(value);
         }
      }
      None
   };
   let mut found = Vec::new();
   while at < bytes.len() {
      let key = varint(&mut at)?;
      let wire = u8::try_from(key & 7).ok()?;
      let start = at;
      let value = match wire {
         VARINT => {
            varint(&mut at)?;
            start..at
         },
         FIXED64 => start..start + 8,
         BYTES => {
            let len = usize::try_from(varint(&mut at)?).ok()?;
            at..at.checked_add(len)?
         },
         FIXED32 => start..start + 4,
         _ => return None,
      };
      bytes.get(value.clone())?;
      at = value.end;
      found.push(Field {
         number: key >> 3,
         wire,
         value,
      });
   }
   Some(found)
}

fn file() -> Option<PathBuf> {
   Some(crate::state()?.home.join(FILE))
}

fn with_boosts<T>(run: impl FnOnce(&mut Boosts) -> T) -> T {
   let mut boosts = BOOSTS.lock().unwrap_or_else(PoisonError::into_inner);
   run(boosts.get_or_insert_with(|| {
      file()
         .and_then(|path| std::fs::read(path).ok())
         .and_then(|saved| {
            serde_json::from_slice(&saved)
               .inspect_err(|err| log::warn!("volume boosts: {err}"))
               .ok()
         })
         .unwrap_or_default()
   }))
}

/// Runs `change` on the kept volumes and saves what it changed.
fn remember<T>(change: impl FnOnce(&mut Boosts) -> T) -> T {
   with_boosts(|boosts| {
      let before = boosts.clone();
      let answer = change(boosts);
      if *boosts != before
         && let Some(path) = file()
         && let Err(err) = crate::located::save(&path, boosts)
      {
         log::warn!("volume boosts: {err}, they last until Discord closes");
      }
      answer
   })
}

#[cfg(test)]
mod tests {
   use super::*;

   fn wrapped(number: u8, body: &[u8]) -> Vec<u8> {
      let mut out = Vec::new();
      for mut varint in [usize::from(number) << 3 | usize::from(BYTES), body.len()] {
         while varint >= 0x80 {
            out.push(u8::try_from(varint & 0x7F).unwrap() | 0x80);
            varint >>= 7;
         }
         out.push(u8::try_from(varint).unwrap());
      }
      out.extend(body);
      out
   }

   /// A map entry as Discord writes it, with the time it was changed.
   fn entry(context: u8, id: u64, volume: Option<f32>) -> Vec<u8> {
      let mut setting = vec![1 << 3, 1];
      if let Some(volume) = volume {
         setting.push(2 << 3 | FIXED32);
         setting.extend(volume.to_le_bytes());
      }
      setting.push(3 << 3 | FIXED64);
      setting.extend(7u64.to_le_bytes());
      let mut entry = vec![1 << 3 | FIXED64];
      entry.extend(id.to_le_bytes());
      entry.extend(wrapped(2, &setting));
      wrapped(context, &entry)
   }

   fn settings(entries: &[Vec<u8>]) -> Vec<u8> {
      // A number and a text around the audio settings, as a full save has.
      [
         vec![8, 150, 1],
         wrapped(16, &entries.concat()),
         wrapped(17, b"x"),
      ]
      .concat()
   }

   fn boosts(user: &[(u64, f32)], stream: &[(u64, f32)]) -> Boosts {
      Boosts {
         user:   user.iter().copied().collect(),
         stream: stream.iter().copied().collect(),
      }
   }

   #[test]
   fn caps_what_is_saved_and_raises_what_comes_back() {
      let sent = settings(&[
         entry(1, 10, Some(794.3)),
         entry(1, 11, Some(150.0)),
         entry(1, 12, None),
         entry(2, 10, Some(200.0)),
         entry(2, 13, Some(300.0)),
      ]);
      let mut proto = sent.clone();
      // 11 and 12 were turned down since, and another account knows 14.
      let mut kept = boosts(&[(11, 500.0), (12, 500.0), (14, 500.0)], &[]);
      assert_eq!(cap(&mut proto, &mut kept), Some(true));
      assert_eq!(kept, boosts(&[(10, 794.3), (14, 500.0)], &[(13, 300.0)]));
      assert_eq!(
         proto,
         settings(&[
            entry(1, 10, Some(200.0)),
            entry(1, 11, Some(150.0)),
            entry(1, 12, None),
            entry(2, 10, Some(200.0)),
            entry(2, 13, Some(200.0)),
         ])
      );
      assert_eq!(raise(&mut proto, &mut kept), Some(true));
      assert_eq!(proto, sent);
   }

   #[test]
   fn a_local_boost_wins_over_any_synced_volume() {
      let mut proto = settings(&[entry(1, 10, Some(50.0)), entry(2, 10, Some(50.0))]);
      assert_eq!(raise(&mut proto, &mut boosts(&[(10, 400.0)], &[])), Some(true));
      assert_eq!(
         proto,
         settings(&[entry(1, 10, Some(400.0)), entry(2, 10, Some(50.0))])
      );
   }

   #[test]
   fn a_save_without_audio_settings_keeps_the_boosts() {
      let mut kept = boosts(&[(10, 500.0)], &[]);
      assert!(cap(&mut wrapped(17, b"x"), &mut kept).is_none());
      assert_eq!(cap(&mut wrapped(16, b""), &mut kept), Some(false));
      // Cut short.
      let whole = settings(&[entry(1, 10, Some(794.3))]);
      assert!(cap(&mut whole[..20].to_vec(), &mut kept).is_none());
      assert_eq!(kept, boosts(&[(10, 500.0)], &[]));
   }

   #[test]
   fn replaces_the_settings_inside_their_json() {
      let above = settings(&[entry(1, 10, Some(794.3))]);
      let below = settings(&[entry(1, 10, Some(200.0))]);
      let body = |proto: &[u8]| {
         format!(
            r#"{{"settings":"{}","required_data_version":3}}"#,
            STANDARD.encode(proto)
         )
      };
      let request = body(&above);
      assert_eq!(
         cap_request("PATCH", SETTINGS_PATH, request.as_bytes()).unwrap(),
         body(&below).into_bytes()
      );
      assert_eq!(cap_request("PATCH", "/users/@me/settings-proto/2", request.as_bytes()), None);
      assert_eq!(cap_request("GET", SETTINGS_PATH, request.as_bytes()), None);

      let ready = |proto: &[u8]| {
         format!(
            r#"{{"v":9,"user_settings_proto":"{}","guilds":[]}}"#,
            STANDARD.encode(proto)
         )
      };
      let update = |kind: u32, proto: &[u8]| {
         format!(
            r#"{{"settings":{{"type":{kind},"proto":"{}"}},"partial":true}}"#,
            STANDARD.encode(proto)
         )
      };
      assert_eq!(raise_event("READY", &ready(&below)), None);
      hold(true);
      assert!(answers(SETTINGS_PATH));
      assert_eq!(raise_answer(body(&below).into_bytes()), request.into_bytes());
      assert_eq!(raise_event("READY", &ready(&below)), Some(ready(&above)));
      assert_eq!(
         raise_event("USER_SETTINGS_PROTO_UPDATE", &update(1, &below)),
         Some(update(1, &above))
      );
      assert_eq!(raise_event("USER_SETTINGS_PROTO_UPDATE", &update(2, &below)), None);
      assert_eq!(raise_event("USER_SETTINGS_PROTO_UPDATE", &update(1, b"")), None);
      hold(false);
      assert!(!answers(SETTINGS_PATH));

      // Turned back down by hand, so nothing is raised any more.
      let quiet = body(&settings(&[entry(1, 10, Some(90.0))]));
      assert_eq!(cap_request("PATCH", SETTINGS_PATH, quiet.as_bytes()), None);
      assert!(with_boosts(|boosts| boosts.user.is_empty()));
   }
}
