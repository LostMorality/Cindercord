//! Playback: one thread per sound, which decodes it and feeds the system's
//! output until it ends or is stopped, so sounds play over each other.

use std::{
   collections::{
      HashMap,
      VecDeque,
   },
   panic::{
      AssertUnwindSafe,
      catch_unwind,
   },
   sync::{
      Arc,
      Mutex,
      MutexGuard,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicU64,
         Ordering,
      },
      mpsc,
   },
   thread,
   time::Duration,
};

use phoenix_runtime::{
   Surface,
   SurfaceCall,
   SurfaceError,
};
use serde::Deserialize;
use serde_json::json;

#[cfg(windows)]
use super::{
   com,
   record,
};
use super::{
   SOUNDS,
   engine,
   short_name,
};
use crate::surfaces::{
   fire_event,
   of,
   unhooked,
};

/// How often the playback and capture loops wake.
pub(super) const TICK: Duration = Duration::from_millis(10);
/// More playing sounds than this from every plugin together is refused.
const MOST_PLAYING: usize = 64;
/// Finished sounds kept for `status` before the oldest are forgotten.
const KEEP_FINISHED: usize = 128;
const SLOWEST: f32 = 0.0625;
const FASTEST: f32 = 16.0;

pub(super) static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
   mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn invalid(op: &str, why: impl std::fmt::Display) -> SurfaceError {
   log::warn!("audio {op}: {why}");
   SurfaceError::Invalid
}

pub(super) fn failed(op: &str, why: impl std::fmt::Display) -> SurfaceError {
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

pub(super) fn send(plugin: &str, kind: &'static str, payload: &serde_json::Value) {
   events()
      .send(Event {
         plugin: plugin.to_owned(),
         kind,
         payload: payload.to_string(),
      })
      .ok();
}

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
struct SkipArgs {
   sounds: Vec<String>,
   ms:     u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IdArgs {
   id: u64,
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

pub(super) fn no_args(op: &str, args: &str) -> Result<(), SurfaceError> {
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

pub(super) fn parse_required<'a, T: Deserialize<'a>>(op: &str, args: &'a str) -> Result<T, SurfaceError> {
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
   if cfg!(not(windows)) && args.device.is_some() {
      return Err(SurfaceError::NotOnThisPlatform);
   }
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
            #[cfg(windows)]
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
            // A stopped sound, or one whose plugin is off, has nothing to tell.
            _ if stopped => {},
            Ok(()) => send(&owner, "playback-ended", &json!({ "id": id })),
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
   let session = engine::Session::start()?;
   let reader = match source {
      Owned::Sound(bytes) => {
         engine::Reader::open(&session, &engine::Source::Memory(bytes, "audio/mpeg"))?
      },
      Owned::Data(bytes, mime) => {
         engine::Reader::open(&session, &engine::Source::Memory(bytes, mime))?
      },
      Owned::Path(path) => engine::Reader::open(&session, &engine::Source::Url(path))?,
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

/// Stops every sound `plugin` still plays and forgets its ids.
pub fn unload(plugin: &str) {
   lock(playbacks()).retain(|_, playback| {
      let held = playback.plugin == plugin;
      if held {
         lock(&playback.control.live).stop = true;
      }
      !held
   });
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
      "skip-next" => {
         let args: SkipArgs = parse_required("skip-next", args)?;
         crate::custom_sounds::skip_next(plugin, &args.sounds, args.ms).map_err(|err| {
            match err {
               phoenix_runtime::UiRefusal::NotFoundInThisBuild => {
                  unhooked(Surface::Audio, "skip-next")
               },
               _ => SurfaceError::Invalid,
            }
         })?;
         Ok("null".to_owned())
      },
      #[cfg(windows)]
      "devices" => record::devices(args),
      #[cfg(windows)]
      "record-start" => record::start(plugin, args),
      #[cfg(windows)]
      "record-stop" => record::stop(plugin, args),
      #[cfg(not(windows))]
      "devices" | "record-start" | "record-stop" => Err(SurfaceError::NotOnThisPlatform),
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

   #[test]
   fn a_plugin_that_goes_takes_its_sounds_along() {
      let held = |plugin: &str, id: u64| {
         let control = Arc::new(Control {
            settings: Mutex::new(Settings {
               volume: 1.0,
               looped: true,
               speed:  1.0,
            }),
            live:     Mutex::new(Live::default()),
         });
         lock(playbacks()).insert(id, Playback {
            plugin:  plugin.to_owned(),
            control: Arc::clone(&control),
            order:   id,
         });
         control
      };
      let gone = held("leaving", u64::MAX - 1);
      let kept = held("staying", u64::MAX - 2);
      unload("leaving");
      assert!(lock(&gone.live).stop);
      assert!(!lock(&kept.live).stop);
      assert!(status("leaving", &format!("{{\"id\":{}}}", u64::MAX - 1)).is_err());
      unload("staying");
      assert!(lock(&kept.live).stop);
   }
}
