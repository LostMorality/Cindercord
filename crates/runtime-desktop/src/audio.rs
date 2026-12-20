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
//! Every event leaves from one emitter thread, never from inside [`call`] or
//! [`listened`], whose JS callers hold the engine.

#[cfg(windows)] pub mod com;
#[cfg(windows)] mod engine;
#[cfg_attr(not(windows), allow(dead_code))]
mod ogg;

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
#[cfg_attr(not(windows), allow(dead_code))]
const MAX_DATA: usize = 10 << 20;

/// The kinds a plugin can listen for.
const KINDS: [&str; 3] = ["playback-ended", "playback-error", "record-level"];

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
#[cfg_attr(not(windows), expect(clippy::missing_const_for_fn, reason = "Windows runs the call on the audio engine"))]
pub fn call(call: &SurfaceCall<'_>) -> Result<String, SurfaceError> {
   #[cfg(windows)]
   {
      windows::call(call)
   }
   #[cfg(not(windows))]
   {
      let _ = call;
      Err(SurfaceError::NotOnThisPlatform)
   }
}

/// Starts `listener`'s events, refusing kinds this build does not hook.
pub fn listened(listener: &SurfaceListener) -> Result<(), SurfaceError> {
   if !KINDS.contains(&listener.kind.as_str()) {
      return Err(unhooked(Surface::Audio, &listener.kind));
   }
   if cfg!(windows) {
      Ok(())
   } else {
      Err(SurfaceError::NotOnThisPlatform)
   }
}

/// Stops what [`listened`] started. Events are looked up per send, so there
/// is nothing to undo.
pub const fn unlistened(_listener: &SurfaceListener) {}

/// `plugin` as a file name part.
#[cfg_attr(not(windows), allow(dead_code))]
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
#[cfg_attr(not(windows), allow(dead_code))]
fn data_url(url: &str) -> Option<(String, Vec<u8>)> {
   let (head, payload) = url.strip_prefix("data:")?.split_once(',')?;
   let mime = head.strip_suffix(";base64")?;
   let mime = mime.split(';').next().unwrap_or_default();
   let mime = if mime.is_empty() { "audio/mpeg" } else { mime };
   Some((mime.to_owned(), base64(payload)?))
}

/// Standard or URL-safe base64, padded or not, ignoring whitespace.
#[cfg_attr(not(windows), allow(dead_code))]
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
#[cfg_attr(not(windows), allow(dead_code))]
fn short_name(name: &str) -> &str {
   let name = name.strip_prefix("sounds/").unwrap_or(name);
   name.strip_suffix(".mp3").unwrap_or(name)
}

#[cfg(windows)]
mod windows {
   use std::{
      collections::{
         HashMap,
         VecDeque,
      },
      fs,
      io::BufWriter,
      panic::{
         AssertUnwindSafe,
         catch_unwind,
      },
      path::PathBuf,
      sync::{
         Arc,
         Mutex,
         MutexGuard,
         PoisonError,
         atomic::{
            AtomicBool,
            AtomicU64,
            Ordering,
         },
         mpsc,
      },
      thread,
      time::{
         Duration,
         Instant,
         SystemTime,
      },
   };

   use phoenix_runtime::{
      Surface,
      SurfaceCall,
      SurfaceError,
   };
   use serde::Deserialize;
   use serde_json::json;

   use super::{
      OPUS,
      Opus,
      SOUNDS,
      com,
      engine,
      file_safe,
      ogg,
      short_name,
   };
   use crate::surfaces::{
      fire_event,
      of,
      unhooked,
   };

   /// How often the playback and capture loops wake.
   const TICK: Duration = Duration::from_millis(10);
   /// More playing sounds than this from every plugin together is refused.
   const MOST_PLAYING: usize = 64;
   const MOST_RECORDING: usize = 4;
   /// Finished sounds kept for `status` before the oldest are forgotten.
   const KEEP_FINISHED: usize = 128;
   /// A recording stops taking samples after this long.
   const LONGEST_RECORDING: Duration = Duration::from_mins(20);
   /// Recordings older than this are deleted when the next one starts.
   const RECORDING_AGE: Duration = Duration::from_hours(24);
   const SLOWEST: f32 = 0.0625;
   const FASTEST: f32 = 16.0;
   /// `OPUS_APPLICATION_AUDIO`, `OPUS_SET_BITRATE_REQUEST`,
   /// `OPUS_GET_LOOKAHEAD_REQUEST`.
   const OPUS_APPLICATION_AUDIO: i32 = 2049;
   const OPUS_SET_BITRATE: i32 = 4002;
   const OPUS_GET_LOOKAHEAD: i32 = 4027;
   const BITRATE: i32 = 64_000;

   static NEXT_ID: AtomicU64 = AtomicU64::new(1);

   fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
      mutex.lock().unwrap_or_else(PoisonError::into_inner)
   }

   fn invalid(op: &str, why: impl std::fmt::Display) -> SurfaceError {
      log::warn!("audio {op}: {why}");
      SurfaceError::Invalid
   }

   fn failed(op: &str, why: impl std::fmt::Display) -> SurfaceError {
      log::warn!("audio {op}: {why}");
      SurfaceError::Failed
   }

   // Events.

   struct Event {
      plugin:  String,
      kind:    &'static str,
      payload: String,
   }

   fn events() -> &'static mpsc::Sender<Event> {
      static SENDER: OnceLock<mpsc::Sender<Event>> = OnceLock::new();
      SENDER.get_or_init(|| {
         let (sender, receiver) = mpsc::channel::<Event>();
         let spawned = thread::Builder::new()
            .name("phoenix-audio-events".to_owned())
            .spawn(move || {
               for event in receiver {
                  for listener in of(Surface::Audio, event.kind) {
                     if listener.plugin == event.plugin {
                        let sent =
                           catch_unwind(AssertUnwindSafe(|| fire_event(&listener, &event.payload)));
                        if sent.is_err() {
                           log::warn!("audio: a {} listener panicked", event.kind);
                        }
                     }
                  }
               }
            });
         if let Err(err) = spawned {
            log::warn!("audio: no event thread ({err}), audio events are dropped");
         }
         sender
      })
   }

   fn send(plugin: &str, kind: &'static str, payload: &serde_json::Value) {
      events()
         .send(Event {
            plugin: plugin.to_owned(),
            kind,
            payload: payload.to_string(),
         })
         .ok();
   }

   use std::sync::OnceLock;

   // Playback.

   #[derive(Clone, Copy)]
   struct Settings {
      volume: f32,
      looped: bool,
      speed:  f32,
   }

   #[derive(Default)]
   struct Live {
      stop:        bool,
      paused:      bool,
      seek:        Option<u64>,
      position_ms: u64,
      duration_ms: Option<u64>,
      ended:       bool,
   }

   struct Control {
      settings: Mutex<Settings>,
      live:     Mutex<Live>,
   }

   struct Playback {
      plugin:  String,
      control: Arc<Control>,
      order:   u64,
   }

   fn playbacks() -> &'static Mutex<HashMap<u64, Playback>> {
      static PLAYBACKS: OnceLock<Mutex<HashMap<u64, Playback>>> = OnceLock::new();
      PLAYBACKS.get_or_init(Default::default)
   }

   /// What `play` decodes, owned for the playback thread.
   enum Owned {
      Sound(&'static [u8]),
      Data(Vec<u8>, String),
      Path(String),
   }

   #[derive(Deserialize)]
   #[serde(deny_unknown_fields)]
   struct PlayArgs {
      sound:  Option<String>,
      file:   Option<String>,
      url:    Option<String>,
      volume: Option<f64>,
      #[serde(rename = "loop")]
      looped: Option<bool>,
      speed:  Option<f64>,
      device: Option<String>,
   }

   #[derive(Deserialize)]
   #[serde(deny_unknown_fields)]
   struct IdArgs {
      id: u64,
   }

   #[derive(Deserialize)]
   struct RecordStopArgs {
      id:   u64,
      #[serde(default)]
      data: bool,
   }

   #[derive(Deserialize)]
   #[serde(deny_unknown_fields)]
   struct SetArgs {
      id:     u64,
      volume: Option<f64>,
      #[serde(rename = "loop")]
      looped: Option<bool>,
      speed:  Option<f64>,
   }

   #[derive(Deserialize)]
   #[serde(deny_unknown_fields)]
   struct SeekArgs {
      id: u64,
      ms: u64,
   }

   #[derive(Deserialize, Default)]
   #[serde(deny_unknown_fields)]
   struct RecordArgs {
      device: Option<String>,
      format: Option<String>,
   }

   fn parse<'a, T: Deserialize<'a> + Default>(op: &str, args: &'a str) -> Result<T, SurfaceError> {
      let trimmed = args.trim();
      if trimmed.is_empty() || trimmed == "null" {
         return Ok(T::default());
      }
      serde_json::from_str(trimmed).map_err(|err| invalid(op, err))
   }

   fn no_args(op: &str, args: &str) -> Result<(), SurfaceError> {
      let trimmed = args.trim();
      if trimmed.is_empty() || trimmed == "null" {
         return Ok(());
      }
      match serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(trimmed) {
         Ok(fields) => fields.keys().next().map_or(Ok(()), |key| {
            Err(invalid(op, format!("unknown field `{key}`, expected no arguments")))
         }),
         Err(err) => Err(invalid(op, err)),
      }
   }

   fn parse_required<'a, T: Deserialize<'a>>(op: &str, args: &'a str) -> Result<T, SurfaceError> {
      serde_json::from_str(args.trim()).map_err(|err| invalid(op, err))
   }

   fn volume(op: &str, volume: Option<f64>) -> Result<Option<f32>, SurfaceError> {
      volume
         .map(|volume| {
            if volume.is_finite() && (0.0..=100.0).contains(&volume) {
               #[allow(clippy::cast_possible_truncation)]
               Ok((volume / 100.0) as f32)
            } else {
               Err(invalid(op, format!("volume {volume} is outside 0-100")))
            }
         })
         .transpose()
   }

   fn speed(op: &str, speed: Option<f64>) -> Result<Option<f32>, SurfaceError> {
      speed
         .map(|speed| {
            #[allow(clippy::cast_possible_truncation)]
            let speed = speed as f32;
            if speed.is_finite() && (SLOWEST..=FASTEST).contains(&speed) {
               Ok(speed)
            } else {
               Err(invalid(
                  op,
                  format!("speed {speed} is outside {SLOWEST}-{FASTEST}"),
               ))
            }
         })
         .transpose()
   }

   /// Discord's sounds as `(name, file)`, read from its own image.
   fn sounds() -> Vec<(&'static str, &'static [u8])> {
      let Some(table) = SOUNDS.get() else {
         return Vec::new();
      };
      let word = |at: usize| {
         // SAFETY: the locator checked every entry of the table, which sits in
         // Discord's read-only data for the life of the process.
         unsafe { (at as *const usize).read_unaligned() }
      };
      let mut found = Vec::with_capacity(table.count);
      for index in 0..table.count {
         let at = table.start + index * phoenix_sigs::locate::audio::ENTRY;
         let (name, name_len, data, data_len) =
            (word(at), word(at + 8), word(at + 16), word(at + 24));
         if name == 0 || data == 0 || name_len > 128 || data_len > 16 << 20 {
            continue;
         }
         // SAFETY: as above; the table holds pointers into the same image.
         let (name, data) = unsafe {
            (
               std::slice::from_raw_parts(name as *const u8, name_len),
               std::slice::from_raw_parts(data as *const u8, data_len),
            )
         };
         if let Ok(name) = std::str::from_utf8(name)
            && name.starts_with("sounds/")
         {
            found.push((name, data));
         }
      }
      found
   }

   fn sound(name: &str) -> Option<&'static [u8]> {
      let wanted = short_name(name);
      sounds()
         .into_iter()
         .find(|(name, _)| short_name(name) == wanted)
         .map(|(_, data)| data)
   }

   #[allow(clippy::too_many_lines)]
   fn play(plugin: &str, args: &str) -> Result<String, SurfaceError> {
      let op = "play";
      let args: PlayArgs = parse_required(op, args)?;
      let source = match (args.sound, args.file, args.url) {
         (Some(name), None, None) => {
            if SOUNDS.get().is_none() {
               return Err(unhooked(Surface::Audio, "play sound"));
            }
            Owned::Sound(
               sound(&name).ok_or_else(|| invalid(op, format!("Discord has no sound {name:?}")))?,
            )
         },
         (None, Some(file), None) => {
            if !std::path::Path::new(&file).is_file() {
               return Err(invalid(op, format!("{file:?} is not a file")));
            }
            Owned::Path(file)
         },
         (None, None, Some(url)) if url.starts_with("data:") => {
            let (mime, bytes) = super::data_url(&url)
               .ok_or_else(|| invalid(op, "the data URL is not base64 audio"))?;
            Owned::Data(bytes, mime)
         },
         (None, None, Some(url)) => {
            if !(url.starts_with("https://") || url.starts_with("http://")) {
               return Err(invalid(op, "url is not http(s) or data"));
            }
            Owned::Path(url)
         },
         _ => return Err(invalid(op, "pass exactly one of sound, file and url")),
      };
      let settings = Settings {
         volume: volume(op, args.volume)?.unwrap_or(1.0),
         looped: args.looped.unwrap_or(false),
         speed:  speed(op, args.speed)?.unwrap_or(1.0),
      };
      let control = Arc::new(Control {
         settings: Mutex::new(settings),
         live:     Mutex::new(Live::default()),
      });
      let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
      {
         let mut playbacks = lock(playbacks());
         let playing = playbacks
            .values()
            .filter(|playback| !lock(&playback.control.live).ended)
            .count();
         if playing >= MOST_PLAYING {
            return Err(failed(op, "too many sounds are playing"));
         }
         if playbacks.len() >= MOST_PLAYING + KEEP_FINISHED {
            let mut finished: Vec<(u64, u64)> = playbacks
               .iter()
               .filter(|(_, playback)| lock(&playback.control.live).ended)
               .map(|(&id, playback)| (playback.order, id))
               .collect();
            finished.sort_unstable();
            for (_, id) in finished
               .iter()
               .take(finished.len().saturating_sub(KEEP_FINISHED / 2))
            {
               playbacks.remove(id);
            }
         }
         playbacks.insert(id, Playback {
            plugin:  plugin.to_owned(),
            control: Arc::clone(&control),
            order:   id,
         });
      }
      let owner = plugin.to_owned();
      let device = args.device;
      let spawned = thread::Builder::new()
         .name(format!("phoenix-audio-{id}"))
         .spawn(move || {
            let outcome = catch_unwind(AssertUnwindSafe(|| {
               let _apartment = com::Apartment::enter();
               run(&source, device.as_deref(), &control)
            }))
            .unwrap_or_else(|_| Err("the player panicked".to_owned()));
            let stopped = {
               let mut live = lock(&control.live);
               live.ended = true;
               live.stop
            };
            match outcome {
               Ok(()) if !stopped => send(&owner, "playback-ended", &json!({ "id": id })),
               Ok(()) => {},
               Err(error) => {
                  log::warn!("audio: sound {id} of {owner}: {error}");
                  send(
                     &owner,
                     "playback-error",
                     &json!({ "id": id, "error": error }),
                  );
               },
            }
         });
      if let Err(err) = spawned {
         lock(playbacks()).remove(&id);
         return Err(failed(op, err));
      }
      Ok(json!({ "id": id }).to_string())
   }

   /// Plays `source` until it ends or is stopped.
   fn run(source: &Owned, device: Option<&str>, control: &Control) -> Result<(), String> {
      let session = com::MfSession::start()?;
      let reader = match source {
         Owned::Sound(bytes) => {
            engine::Reader::open(session.mf(), &engine::Source::Memory(bytes, "audio/mpeg"))?
         },
         Owned::Data(bytes, mime) => {
            engine::Reader::open(session.mf(), &engine::Source::Memory(bytes, mime))?
         },
         Owned::Path(path) => engine::Reader::open(session.mf(), &engine::Source::Url(path))?,
      };
      lock(&control.live).duration_ms = reader.duration;
      let channels = usize::from(reader.channels);
      let rate_of = |speed: f32| {
         #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
         let rate = (f64::from(reader.rate) * f64::from(speed)).round() as u32;
         rate.max(1_000)
      };
      let mut speed = lock(&control.settings).speed;
      let mut output = engine::Output::open(device, reader.channels, rate_of(speed))?;
      let mut queue = VecDeque::new();
      let mut more = true;
      // The source position of the first frame written since the last seek,
      // and the frames written since.
      let mut base_ms = 0u64;
      let mut written = 0u64;
      let mut paused = false;
      loop {
         let settings = *lock(&control.settings);
         let (stop, pause, seek) = {
            let mut live = lock(&control.live);
            (live.stop, live.paused, live.seek.take())
         };
         if stop {
            output.reset();
            return Ok(());
         }
         if let Some(ms) = seek {
            let ms = lock(&control.live)
               .duration_ms
               .map_or(ms, |duration| ms.min(duration));
            reader.seek(ms)?;
            output.reset();
            queue.clear();
            more = true;
            base_ms = ms;
            written = 0;
         }
         if (settings.speed - speed).abs() > f32::EPSILON {
            // The stream's rate is fixed once open: reopen it at the new one,
            // carrying on from what has been heard.
            let heard = written.saturating_sub(u64::from(output.queued()?));
            output.reset();
            output = engine::Output::open(device, reader.channels, rate_of(settings.speed))?;
            base_ms += heard * 1_000 / u64::from(reader.rate);
            written = 0;
            reader.seek(base_ms)?;
            queue.clear();
            more = true;
            speed = settings.speed;
         }
         if pause != paused {
            paused = pause;
            if paused {
               output.pause();
            } else {
               output.resume()?;
            }
         }
         let heard = written.saturating_sub(u64::from(output.queued()?));
         lock(&control.live).position_ms = base_ms + heard * 1_000 / u64::from(reader.rate);
         if paused {
            thread::sleep(TICK);
            continue;
         }
         let room = output.room()? as usize * channels;
         while more && queue.len() < room {
            more = reader.read(&mut queue)?;
         }
         written += u64::from(output.write(&mut queue, settings.volume)?);
         if !more && queue.len() < channels {
            if settings.looped {
               reader.seek(0)?;
               queue.clear();
               more = true;
               // The new pass starts at zero; the few frames of the pass
               // before still queued (under the stream's buffer) count
               // toward it.
               base_ms = 0;
               written = u64::from(output.queued()?);
            } else if output.queued()? == 0 {
               return Ok(());
            }
         }
         thread::sleep(TICK);
      }
   }

   fn owned(plugin: &str, op: &str, id: u64) -> Result<Arc<Control>, SurfaceError> {
      lock(playbacks())
         .get(&id)
         .filter(|playback| playback.plugin == plugin)
         .map(|playback| Arc::clone(&playback.control))
         .ok_or_else(|| invalid(op, format!("{plugin} plays no sound {id}")))
   }

   fn stop(plugin: &str, args: &str) -> Result<String, SurfaceError> {
      let IdArgs { id } = parse_required("stop", args)?;
      let control = owned(plugin, "stop", id)?;
      lock(&control.live).stop = true;
      Ok("null".to_owned())
   }

   fn pause(plugin: &str, args: &str, paused: bool) -> Result<String, SurfaceError> {
      let op = if paused { "pause" } else { "resume" };
      let IdArgs { id } = parse_required(op, args)?;
      lock(&owned(plugin, op, id)?.live).paused = paused;
      Ok("null".to_owned())
   }

   fn set(plugin: &str, args: &str) -> Result<String, SurfaceError> {
      let op = "set";
      let args: SetArgs = parse_required(op, args)?;
      let control = owned(plugin, op, args.id)?;
      let volume = volume(op, args.volume)?;
      let speed = speed(op, args.speed)?;
      {
         let mut settings = lock(&control.settings);
         if let Some(volume) = volume {
            settings.volume = volume;
         }
         if let Some(looped) = args.looped {
            settings.looped = looped;
         }
         if let Some(speed) = speed {
            settings.speed = speed;
         }
      }
      Ok("null".to_owned())
   }

   fn seek(plugin: &str, args: &str) -> Result<String, SurfaceError> {
      let SeekArgs { id, ms } = parse_required("seek", args)?;
      lock(&owned(plugin, "seek", id)?.live).seek = Some(ms);
      Ok("null".to_owned())
   }

   fn status(plugin: &str, args: &str) -> Result<String, SurfaceError> {
      let IdArgs { id } = parse_required("status", args)?;
      let control = owned(plugin, "status", id)?;
      let live = lock(&control.live);
      Ok(json!({
         "position_ms": live.position_ms,
         "duration_ms": live.duration_ms,
         "paused": live.paused,
         "ended": live.ended,
      })
      .to_string())
   }

   /// Runs `job` on a fresh thread with COM initialised, leaving the
   /// caller's apartment alone.
   fn on_com_thread<T: Send>(job: impl FnOnce() -> Result<T, String> + Send) -> Result<T, String> {
      thread::scope(|scope| {
         scope
            .spawn(|| {
               let _apartment = com::Apartment::enter();
               job()
            })
            .join()
            .unwrap_or_else(|_| Err("the audio thread panicked".to_owned()))
      })
   }

   fn devices(args: &str) -> Result<String, SurfaceError> {
      no_args("devices", args)?;
      let devices = on_com_thread(engine::devices).map_err(|err| failed("devices", err))?;
      Ok(serde_json::Value::Array(
         devices
            .into_iter()
            .map(|device| {
               json!({
                  "id": device.id,
                  "name": device.name,
                  "kind": if device.input { "input" } else { "output" },
                  "default": device.default,
               })
            })
            .collect(),
      )
      .to_string())
   }

   // Recording.

   #[derive(Clone, Copy, PartialEq, Eq)]
   enum Format {
      Ogg,
      Wav,
   }

   struct Recording {
      plugin: String,
      format: Format,
      stop:   Arc<AtomicBool>,
      thread: thread::JoinHandle<Result<Vec<i16>, String>>,
   }

   fn recordings() -> &'static Mutex<HashMap<u64, Recording>> {
      static RECORDINGS: OnceLock<Mutex<HashMap<u64, Recording>>> = OnceLock::new();
      RECORDINGS.get_or_init(Default::default)
   }

   fn recordings_dir() -> PathBuf {
      phoenix_runtime::state().map_or_else(
         || std::env::temp_dir().join("phoenix-recordings"),
         |state| state.plugins_dir().with_file_name("recordings"),
      )
   }

   /// Deletes recordings older than [`RECORDING_AGE`].
   fn prune(dir: &std::path::Path) {
      let Ok(entries) = fs::read_dir(dir) else {
         return;
      };
      let now = SystemTime::now();
      for entry in entries.flatten() {
         let old = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .is_ok_and(|modified| now.duration_since(modified).unwrap_or_default() > RECORDING_AGE);
         let ours = entry
            .path()
            .extension()
            .is_some_and(|ext| ext == "ogg" || ext == "wav");
         if old && ours {
            fs::remove_file(entry.path()).ok();
         }
      }
   }

   fn record_start(plugin: &str, args: &str) -> Result<String, SurfaceError> {
      let op = "record-start";
      let args: RecordArgs = parse(op, args)?;
      let format = match args.format.as_deref() {
         None | Some("ogg") => Format::Ogg,
         Some("wav") => Format::Wav,
         Some(other) => return Err(invalid(op, format!("unknown format {other:?}"))),
      };
      if lock(recordings()).len() >= MOST_RECORDING {
         return Err(failed(op, "too many recordings are running"));
      }
      let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
      let stop = Arc::new(AtomicBool::new(false));
      let (started, opened) = mpsc::sync_channel::<Result<(), String>>(1);
      let owner = plugin.to_owned();
      let device = args.device;
      let stopping = Arc::clone(&stop);
      let thread = thread::Builder::new()
         .name(format!("phoenix-mic-{id}"))
         .spawn(move || {
            catch_unwind(AssertUnwindSafe(|| {
               let _apartment = com::Apartment::enter();
               capture(id, &owner, device.as_deref(), &stopping, &started)
            }))
            .unwrap_or_else(|_| Err("the recorder panicked".to_owned()))
         })
         .map_err(|err| failed(op, err))?;
      match opened.recv() {
         Ok(Ok(())) => {},
         Ok(Err(err)) => {
            thread.join().ok();
            return Err(failed(op, err));
         },
         Err(_) => {
            let err = thread.join().map_or_else(
               |_| "the recorder panicked".to_owned(),
               |result| result.err().unwrap_or_default(),
            );
            return Err(failed(op, err));
         },
      }
      lock(recordings()).insert(id, Recording {
         plugin: plugin.to_owned(),
         format,
         stop,
         thread,
      });
      Ok(json!({ "id": id }).to_string())
   }

   /// Records mono [`ogg::OPUS_RATE`] samples until `stop`.
   fn capture(
      id: u64,
      owner: &str,
      device: Option<&str>,
      stop: &AtomicBool,
      started: &mpsc::SyncSender<Result<(), String>>,
   ) -> Result<Vec<i16>, String> {
      let input = match engine::Input::open(device, ogg::OPUS_RATE) {
         Ok(input) => {
            started.send(Ok(())).ok();
            input
         },
         Err(err) => {
            started.send(Err(err.clone())).ok();
            return Err(err);
         },
      };
      let most = usize::try_from(LONGEST_RECORDING.as_secs()).unwrap_or(usize::MAX)
         * ogg::OPUS_RATE as usize;
      let mut samples: Vec<i16> = Vec::with_capacity(ogg::OPUS_RATE as usize * 30);
      let mut peak = 0.0f32;
      let mut last_level = Instant::now();
      while !stop.load(Ordering::Acquire) {
         thread::sleep(TICK);
         input.drain(|block| {
            for &sample in block {
               let sample = if sample.is_finite() {
                  sample.clamp(-1.0, 1.0)
               } else {
                  0.0
               };
               peak = peak.max(sample.abs());
               if samples.len() < most {
                  #[allow(clippy::cast_possible_truncation)]
                  samples.push((sample * f32::from(i16::MAX)).round() as i16);
               }
            }
         })?;
         if last_level.elapsed() >= Duration::from_millis(100) {
            send(owner, "record-level", &json!({ "id": id, "level": peak }));
            peak = 0.0;
            last_level = Instant::now();
         }
      }
      Ok(samples)
   }

   /// `samples` as Ogg Opus through Discord's libopus.
   fn encode_opus(opus: &Opus, samples: &[f32], out: impl std::io::Write) -> Result<(), String> {
      type Create = unsafe extern "C" fn(i32, i32, i32, *mut i32) -> *mut std::ffi::c_void;
      type Destroy = unsafe extern "C" fn(*mut std::ffi::c_void);
      type CtlInt = unsafe extern "C" fn(*mut std::ffi::c_void, i32, i32) -> i32;
      type CtlOut = unsafe extern "C" fn(*mut std::ffi::c_void, i32, *mut i32) -> i32;
      type EncodeFloat =
         unsafe extern "C" fn(*mut std::ffi::c_void, *const f32, i32, *mut u8, i32) -> i32;

      struct Encoder(*mut std::ffi::c_void, Destroy);
      impl Drop for Encoder {
         fn drop(&mut self) {
            // SAFETY: the encoder came from `opus_encoder_create`.
            unsafe { (self.1)(self.0) };
         }
      }

      // SAFETY: the locator checked each address is the libopus function of
      // that name; these are its documented signatures, and the variadic
      // `ctl` takes its one integer or pointer argument in a register under
      // Win64 either way.
      let (create, destroy, ctl_int, ctl_out, encode) = unsafe {
         (
            std::mem::transmute::<usize, Create>(opus.create),
            std::mem::transmute::<usize, Destroy>(opus.destroy),
            std::mem::transmute::<usize, CtlInt>(opus.ctl),
            std::mem::transmute::<usize, CtlOut>(opus.ctl),
            std::mem::transmute::<usize, EncodeFloat>(opus.encode_float),
         )
      };
      let mut error = 0;
      #[allow(clippy::cast_possible_wrap)]
      // SAFETY: valid rate, one channel, a valid application.
      let state = unsafe {
         create(
            ogg::OPUS_RATE as i32,
            1,
            OPUS_APPLICATION_AUDIO,
            &raw mut error,
         )
      };
      if state.is_null() || error != 0 {
         return Err(format!("opus_encoder_create failed ({error})"));
      }
      let encoder = Encoder(state, destroy);
      let mut lookahead = 0;
      // SAFETY: documented requests on a live encoder.
      unsafe {
         ctl_int(encoder.0, OPUS_SET_BITRATE, BITRATE);
         ctl_out(encoder.0, OPUS_GET_LOOKAHEAD, &raw mut lookahead);
      }
      let pre_skip = u16::try_from(lookahead.max(0)).unwrap_or(312);
      let serial = SystemTime::now()
         .duration_since(SystemTime::UNIX_EPOCH)
         .unwrap_or_default()
         .subsec_nanos();
      let mut ogg = ogg::OggOpus::new(out, serial, pre_skip).map_err(|err| err.to_string())?;
      let mut frame = [0.0f32; ogg::OPUS_FRAME];
      let mut packet = [0u8; 4000];
      // Enough frames to carry every sample past the encoder's lookahead.
      let total = samples.len() + usize::from(pre_skip);
      for start in (0..total.max(1)).step_by(ogg::OPUS_FRAME) {
         frame.fill(0.0);
         if start < samples.len() {
            let end = (start + ogg::OPUS_FRAME).min(samples.len());
            frame[..end - start].copy_from_slice(&samples[start..end]);
         }
         #[allow(clippy::cast_possible_wrap, clippy::cast_possible_truncation)]
         // SAFETY: `frame` holds one 20 ms mono frame and `packet` is the
         // documented maximum packet size.
         let len = unsafe {
            encode(
               encoder.0,
               frame.as_ptr(),
               ogg::OPUS_FRAME as i32,
               packet.as_mut_ptr(),
               packet.len() as i32,
            )
         };
         let len = usize::try_from(len).map_err(|_| format!("opus_encode_float failed ({len})"))?;
         ogg.packet(&packet[..len]).map_err(|err| err.to_string())?;
      }
      ogg.finish().map_err(|err| err.to_string())?;
      Ok(())
   }

   fn record_stop(plugin: &str, args: &str) -> Result<String, SurfaceError> {
      let op = "record-stop";
      let RecordStopArgs { id, data } = parse_required(op, args)?;
      let recording = {
         let mut recordings = lock(recordings());
         if recordings
            .get(&id)
            .is_none_or(|recording| recording.plugin != plugin)
         {
            return Err(invalid(op, format!("{plugin} runs no recording {id}")));
         }
         recordings.remove(&id).ok_or(SurfaceError::Invalid)?
      };
      recording.stop.store(true, Ordering::Release);
      // The capture thread only sends to the event thread, so waiting here
      // cannot deadlock with a listener.
      let samples = recording
         .thread
         .join()
         .unwrap_or_else(|_| Err("the recorder panicked".to_owned()))
         .map_err(|err| failed(op, err))?;
      let samples: Vec<f32> = samples
         .into_iter()
         .map(|sample| f32::from(sample) / f32::from(i16::MAX))
         .collect();
      let dir = recordings_dir();
      fs::create_dir_all(&dir).map_err(|err| failed(op, format!("{}: {err}", dir.display())))?;
      prune(&dir);
      let opus = OPUS.get().filter(|_| recording.format == Format::Ogg);
      let (format, extension) = if opus.is_some() {
         ("ogg", "ogg")
      } else {
         ("wav", "wav")
      };
      let path = dir.join(format!("{}-{id}.{extension}", file_safe(plugin)));
      let file =
         fs::File::create(&path).map_err(|err| failed(op, format!("{}: {err}", path.display())))?;
      let written = match opus {
         Some(opus) => encode_opus(opus, &samples, BufWriter::new(file)),
         None => {
            ogg::write_wav(BufWriter::new(file), ogg::OPUS_RATE, &samples)
               .map_err(|err| err.to_string())
         },
      };
      if let Err(err) = written {
         fs::remove_file(&path).ok();
         return Err(failed(op, err));
      }
      let duration_ms = samples.len() as u64 * 1_000 / u64::from(ogg::OPUS_RATE);
      let mut answer = json!({
         "path": path.to_string_lossy(),
         "format": format,
         "duration_ms": duration_ms,
         "waveform": ogg::waveform(&samples, ogg::OPUS_RATE),
      });
      if data {
         use base64::Engine as _;
         let bytes =
            fs::read(&path).map_err(|err| failed(op, format!("{}: {err}", path.display())))?;
         // The take is already on disk: one too big to upload keeps its path
         // and drops only `data`, rather than failing the whole stop.
         if bytes.len() <= super::MAX_DATA {
            answer["data"] = json!(base64::prelude::BASE64_STANDARD.encode(bytes));
         } else {
            log::warn!("audio {op}: the recording is over {} bytes, no data", super::MAX_DATA);
         }
      }
      Ok(answer.to_string())
   }

   pub fn call(call: &SurfaceCall<'_>) -> Result<String, SurfaceError> {
      let (plugin, args) = (call.plugin, call.args);
      match call.op {
         "play" => play(plugin, args),
         "stop" => stop(plugin, args),
         "pause" => pause(plugin, args, true),
         "resume" => pause(plugin, args, false),
         "set" => set(plugin, args),
         "seek" => seek(plugin, args),
         "status" => status(plugin, args),
         "sounds" => {
            no_args("sounds", args)?;
            if SOUNDS.get().is_none() {
               return Err(unhooked(Surface::Audio, "sounds"));
            }
            let names: Vec<&str> = sounds()
               .into_iter()
               .map(|(name, _)| short_name(name))
               .collect();
            Ok(json!(names).to_string())
         },
         "devices" => devices(args),
         "record-start" => record_start(plugin, args),
         "record-stop" => record_stop(plugin, args),
         op => Err(unhooked(Surface::Audio, op)),
      }
   }

   #[cfg(test)]
   mod tests {
      use super::*;

      #[test]
      fn arguments_are_checked() {
         assert!(volume("t", Some(101.0)).is_err());
         assert!(volume("t", Some(f64::NAN)).is_err());
         assert_eq!(volume("t", Some(50.0)).ok().flatten(), Some(0.5));
         assert!(speed("t", Some(0.01)).is_err());
         assert_eq!(speed("t", Some(2.0)).ok().flatten(), Some(2.0));
         assert!(parse_required::<PlayArgs>("t", r#"{"sound":"a","bogus":1}"#).is_err());
         assert!(parse::<RecordArgs>("t", "").is_ok());
         assert!(play("p", r#"{"sound":"a","url":"https://x"}"#).is_err());
         assert!(play("p", r#"{"url":"file:///c:/x.mp3"}"#).is_err());
      }

      #[test]
      fn others_ids_are_refused() {
         let control = Arc::new(Control {
            settings: Mutex::new(Settings {
               volume: 1.0,
               looped: false,
               speed:  1.0,
            }),
            live:     Mutex::new(Live::default()),
         });
         lock(playbacks()).insert(u64::MAX, Playback {
            plugin: "owner".to_owned(),
            control,
            order: u64::MAX,
         });
         let id = format!("{{\"id\":{}}}", u64::MAX);
         assert!(stop("other", &id).is_err());
         assert!(status("owner", &id).is_ok());
         assert!(stop("owner", &id).is_ok());
         lock(playbacks()).remove(&u64::MAX);
      }

      /// The test binary has no Discord image, so Discord's sounds come from
      /// the installed client's file: names and files alternate there.
      fn discord_sound() -> Option<Vec<u8>> {
         let path = std::env::var_os("LOCALAPPDATA")?;
         let exe = PathBuf::from(path).join("DiscordPhoenix/app/DiscordDevelopment.exe");
         let bytes = fs::read(exe).ok()?;
         let name = b"sounds/message1.mp3";
         let start = memchr_find(&bytes, name)? + name.len();
         let end = start + memchr_find(&bytes[start..], b"sounds/")?;
         Some(bytes[start..end].to_vec())
      }

      fn memchr_find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
         haystack
            .windows(needle.len())
            .position(|window| window == needle)
      }

      struct Decoded {
         channels: u16,
         rate:     u32,
         duration: Option<u64>,
      }

      /// Decodes `source` whole; the reader is released before Media
      /// Foundation and COM shut down.
      fn decode(source: &engine::Source<'_>) -> Result<(Decoded, usize), String> {
         let _apartment = com::Apartment::enter();
         let session = com::MfSession::start()?;
         let reader = engine::Reader::open(session.mf(), source)?;
         let mut queue = VecDeque::new();
         while reader.read(&mut queue)? {}
         let decoded = Decoded {
            channels: reader.channels,
            rate:     reader.rate,
            duration: reader.duration,
         };
         drop(reader);
         Ok((decoded, queue.len()))
      }

      #[test]
      fn decodes_a_wav_from_memory() {
         let samples: Vec<f32> = (0..4_800u16)
            .map(|n| (f32::from(n) * 0.05).sin() * 0.5)
            .collect();
         let mut wav = Vec::new();
         ogg::write_wav(&mut wav, 48_000, &samples).unwrap();
         let (reader, floats) = decode(&engine::Source::Memory(&wav, "audio/wav")).unwrap();
         assert_eq!((reader.channels, reader.rate), (1, 48_000));
         assert_eq!(floats, samples.len());
         assert_eq!(reader.duration, Some(100));
      }

      #[test]
      fn decodes_a_discord_mp3_from_memory() {
         let Some(mp3) = discord_sound() else {
            eprintln!("no installed client to read a sound from");
            return;
         };
         let (reader, floats) = decode(&engine::Source::Memory(&mp3, "audio/mpeg")).unwrap();
         assert!(reader.rate >= 8_000 && reader.channels >= 1);
         assert!(
            floats > reader.rate as usize / 10,
            "decoded {floats} samples"
         );
      }

      #[test]
      fn decodes_a_file_by_path() {
         let samples = vec![0.25f32; 2_400];
         let path =
            std::env::temp_dir().join(format!("phoenix-audio-test-{}.wav", std::process::id()));
         ogg::write_wav(fs::File::create(&path).unwrap(), 24_000, &samples).unwrap();
         let decoded = decode(&engine::Source::Url(path.to_str().unwrap()));
         fs::remove_file(&path).ok();
         let (reader, floats) = decoded.unwrap();
         assert_eq!(reader.rate, 24_000);
         assert_eq!(floats, samples.len());
      }

      #[test]
      fn lists_devices() {
         let devices = on_com_thread(engine::devices).unwrap();
         for device in &devices {
            assert_ne!(device.id, "");
         }
         eprintln!(
            "{} outputs, {} inputs",
            devices.iter().filter(|d| !d.input).count(),
            devices.iter().filter(|d| d.input).count()
         );
      }

      #[test]
      fn opens_the_default_output_silently() {
         let opened = on_com_thread(|| {
            let mut output = engine::Output::open(None, 2, 44_100)?;
            let room = output.room()?;
            let mut silence: VecDeque<f32> = std::iter::repeat_n(0.0, 2 * 441).collect();
            let wrote = output.write(&mut silence, 0.0)?;
            output.reset();
            Ok((room, wrote))
         });
         match opened {
            Ok((room, wrote)) => assert!(room > 0 && wrote == 441),
            Err(err) => eprintln!("no output device: {err}"),
         }
      }
   }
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
