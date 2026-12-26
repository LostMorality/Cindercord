//! The `audio` surface (B12): playing Discord's sounds, files and URLs, and
//! the microphone. See `work/w2-contract.md` for its operations and events.
//!
//! Operations, JSON in and out:
//!
//! - `play {sound? | file? | url?, volume? 0-100, loop?, speed? 0.0625-16,
//!   device?}` → `{id}`. `sound` names one of Discord's own (see `sounds`);
//!   `speed` changes the rate the samples play at, so it shifts pitch.
//! - `stop {id}`, `pause {id}`, `resume {id}` → `null`.
//! - `set {id, volume?, loop?, speed?}` → `null`; `seek {id, ms}` → `null`.
//! - `status {id}` → `{position_ms, duration_ms, paused, ended}`.
//! - `sounds {}` → `[name]`.
//! - `skip-next {sounds: [name], ms}` → `null`: the next play of one of
//!   Discord's own sounds within `ms` is silent, once for each call. No `sounds`
//!   takes back those still waited for.
//! - `devices {}` → `[{id, name, kind: "input"|"output", default}]`.
//! - `record-start {device?, format? "ogg"|"wav"}` → `{id}`: mono 48 kHz from
//!   the microphone, kept until `record-stop`.
//! - `record-stop {id, data?}` → `{path, format, duration_ms, waveform: [u8],
//!   data?}`, `data` the file's bytes in base64 when asked (left out past
//!   [`MAX_DATA`] bytes, for plugins that upload it): Ogg
//!   Opus through Discord's own libopus (as Discord's voice messages are), or
//!   WAV when asked or when libopus is not found in this build.
//!
//! Events: `playback-ended {id}` when a sound finishes on its own,
//! `playback-error {id, error}`, and `record-level {id, level 0-1}` ten times
//! a second while recording. Each goes only to the plugin that started the
//! sound or recording. A plugin can only stop, change or read its own ids.
//!
//! `devices` and recording are Windows only, and so is playing on another
//! `device` than the default one.
//!
//! A plugin's sounds and recordings stop when it is turned off, see [`unload`].
//!
//! Every event leaves from one emitter thread, never from inside [`call`] or
//! [`listened`], whose JS callers hold the engine.

#[cfg(windows)] pub mod com;
#[cfg(windows)] mod engine;
#[cfg(not(windows))]
#[path = "audio/unix.rs"]
mod engine;
#[cfg(any(windows, test))] mod ogg;
mod player;
#[cfg(windows)] mod record;
#[cfg(any(not(windows), test))] mod soft;

use std::sync::OnceLock;

use phoenix_runtime::{
   Surface,
   SurfaceCall,
   SurfaceError,
   SurfaceListener,
};
use phoenix_sigs::locate::audio::{
   Opus,
   SoundTable,
};

use crate::surfaces::unhooked;

static SOUNDS: OnceLock<SoundTable> = OnceLock::new();
static OPUS: OnceLock<Opus> = OnceLock::new();

/// The most bytes `record-stop` hands back as `data`, Discord's upload limit
/// for a free account.
#[cfg(windows)]
const MAX_DATA: usize = 10 << 20;

/// The kinds a plugin can listen for.
const KINDS: [&str; 3] = ["playback-ended", "playback-error", RECORD_LEVEL];
const RECORD_LEVEL: &str = "record-level";

/// Locates Discord's sound table and libopus, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   match crate::located::get("audio::sounds", || {
      phoenix_sigs::locate::audio::sound_table(ix)
   }) {
      Ok(table) => {
         log::info!("audio: {} sounds @ {:#x}", table.count, table.start);
         SOUNDS.set(table).ok();
      },
      Err(err) => log::warn!("audio: {err}, Discord's sounds can't be played by name"),
   }
   match crate::located::get("audio::opus", || phoenix_sigs::locate::audio::opus(ix)) {
      Ok(opus) => {
         log::info!("audio: libopus encoder @ {:#x}", opus.encode_float);
         OPUS.set(opus).ok();
      },
      Err(err) => log::warn!("audio: {err}, recordings are saved as WAV"),
   }
}

/// Runs `call`, answering JSON.
pub fn call(call: &SurfaceCall<'_>) -> Result<String, SurfaceError> {
   player::call(call)
}

/// Stops what `plugin` plays and records, once it is turned off.
pub fn unload(plugin: &str) {
   player::unload(plugin);
   crate::custom_sounds::unload(plugin);
   #[cfg(windows)]
   record::unload(plugin);
}

/// Starts `listener`'s events, refusing kinds this build does not hook.
pub fn listened(listener: &SurfaceListener) -> Result<(), SurfaceError> {
   let kind = listener.kind.as_str();
   if !KINDS.contains(&kind) {
      return Err(unhooked(Surface::Audio, kind));
   }
   if cfg!(not(windows)) && kind == RECORD_LEVEL {
      return Err(SurfaceError::NotOnThisPlatform);
   }
   Ok(())
}

/// Stops what [`listened`] started. Events are looked up per send, so there
/// is nothing to undo.
pub const fn unlistened(_listener: &SurfaceListener) {}

/// `plugin` as a file name part.
#[cfg(any(windows, test))]
fn file_safe(plugin: &str) -> String {
   let safe: String = plugin
      .chars()
      .map(|c| {
         if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
            c
         } else {
            '_'
         }
      })
      .take(48)
      .collect();
   if safe.is_empty() {
      "plugin".to_owned()
   } else {
      safe
   }
}

/// The MIME type and bytes of a base64 `data:` URL.
fn data_url(url: &str) -> Option<(String, Vec<u8>)> {
   let (head, payload) = url.strip_prefix("data:")?.split_once(',')?;
   let mime = head.strip_suffix(";base64")?;
   let mime = mime.split(';').next().unwrap_or_default();
   let mime = if mime.is_empty() { "audio/mpeg" } else { mime };
   Some((mime.to_owned(), base64(payload)?))
}

/// Standard or URL-safe base64, padded or not, ignoring whitespace.
fn base64(text: &str) -> Option<Vec<u8>> {
   let mut out = Vec::with_capacity(text.len() / 4 * 3);
   let mut bits = 0u32;
   let mut count = 0;
   for byte in text.bytes() {
      let value = match byte {
         b'A'..=b'Z' => byte - b'A',
         b'a'..=b'z' => byte - b'a' + 26,
         b'0'..=b'9' => byte - b'0' + 52,
         b'+' | b'-' => 62,
         b'/' | b'_' => 63,
         b'=' => break,
         b' ' | b'\n' | b'\r' | b'\t' => continue,
         _ => return None,
      };
      bits = bits << 6 | u32::from(value);
      count += 1;
      if count == 4 {
         out.extend_from_slice(&bits.to_be_bytes()[1..]);
         bits = 0;
         count = 0;
      }
   }
   match count {
      0 => {},
      2 => out.push((bits >> 4).to_be_bytes()[3]),
      3 => out.extend_from_slice(&(bits >> 2).to_be_bytes()[2..]),
      _ => return None,
   }
   Some(out)
}

/// A sound name as plugins pass it: `message1` for `sounds/message1.mp3`.
fn short_name(name: &str) -> &str {
   let name = name.strip_prefix("sounds/").unwrap_or(name);
   name.strip_suffix(".mp3").unwrap_or(name)
}


#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn names_and_files() {
      assert_eq!(short_name("sounds/message1.mp3"), "message1");
      assert_eq!(short_name("message1"), "message1");
      assert_eq!(file_safe("voice messages/../x"), "voice_messages____x");
      assert_eq!(file_safe(""), "plugin");
   }

   #[test]
   fn data_urls() {
      assert_eq!(base64("aGVsbG8=").as_deref(), Some(&b"hello"[..]));
      assert_eq!(base64("aGVsbG8").as_deref(), Some(&b"hello"[..]));
      assert_eq!(base64("aGk=").as_deref(), Some(&b"hi"[..]));
      assert_eq!(base64("-_8=").as_deref(), Some(&[0xFB, 0xFF][..]));
      assert!(base64("a").is_none());
      assert!(base64("a$==").is_none());
      assert_eq!(
         data_url("data:audio/ogg;codecs=opus;base64,aGk="),
         Some(("audio/ogg".to_owned(), b"hi".to_vec()))
      );
      assert!(data_url("data:audio/ogg,raw").is_none());
   }
}
