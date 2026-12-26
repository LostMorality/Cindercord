//! The microphone and the list of devices, on Windows.

use std::{
   collections::HashMap,
   fs,
   io::{
      BufWriter,
      ErrorKind,
   },
   panic::{
      AssertUnwindSafe,
      catch_unwind,
   },
   path::{
      Path,
      PathBuf,
   },
   sync::{
      Arc,
      Mutex,
      OnceLock,
      atomic::{
         AtomicBool,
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

use phoenix_runtime::SurfaceError;
use serde::Deserialize;
use serde_json::json;

use super::{
   OPUS,
   Opus,
   com,
   engine,
   file_safe,
   ogg,
   player::{
      NEXT_ID,
      TICK,
      failed,
      invalid,
      lock,
      no_args,
      parse_required,
      send,
   },
};

const MOST_RECORDING: usize = 4;
/// A recording stops taking samples after this long.
const LONGEST_RECORDING: Duration = Duration::from_mins(20);
/// Recordings older than this are deleted when the next one starts.
const RECORDING_AGE: Duration = Duration::from_hours(24);
/// `OPUS_APPLICATION_AUDIO`, `OPUS_SET_BITRATE_REQUEST`,
/// `OPUS_GET_LOOKAHEAD_REQUEST`.
const OPUS_APPLICATION_AUDIO: i32 = 2049;
const OPUS_SET_BITRATE: i32 = 4002;
const OPUS_GET_LOOKAHEAD: i32 = 4027;
const BITRATE: i32 = 64_000;

#[derive(Deserialize)]
struct RecordStopArgs {
   id:   u64,
   #[serde(default)]
   data: bool,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RecordArgs {
   device: Option<String>,
   format: Option<String>,
   #[serde(default)]
   noise_suppression: bool,
   #[serde(default)]
   echo_cancellation: bool,
}

fn parse<'a, T: Deserialize<'a> + Default>(op: &str, args: &'a str) -> Result<T, SurfaceError> {
   let trimmed = args.trim();
   if trimmed.is_empty() || trimmed == "null" {
      return Ok(T::default());
   }
   serde_json::from_str(trimmed).map_err(|err| invalid(op, err))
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

pub fn devices(args: &str) -> Result<String, SurfaceError> {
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
fn prune(dir: &Path) {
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

/// A new file called `name`, numbered when an earlier session left one, since
/// ids start over with each.
fn create(dir: &Path, name: &str, extension: &str) -> std::io::Result<(PathBuf, fs::File)> {
   let mut path = dir.join(format!("{name}.{extension}"));
   let mut taken = 1u32;
   loop {
      match fs::File::create_new(&path) {
         Ok(file) => return Ok((path, file)),
         Err(err) if err.kind() == ErrorKind::AlreadyExists => {
            taken += 1;
            path = dir.join(format!("{name}-{taken}.{extension}"));
         },
         Err(err) => return Err(err),
      }
   }
}

pub fn start(plugin: &str, args: &str) -> Result<String, SurfaceError> {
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
   let cleaning = engine::Cleaning {
      noise: args.noise_suppression,
      echo:  args.echo_cancellation,
   };
   let stopping = Arc::clone(&stop);
   let thread = thread::Builder::new()
      .name(format!("phoenix-mic-{id}"))
      .spawn(move || {
         catch_unwind(AssertUnwindSafe(|| {
            let _apartment = com::Apartment::enter();
            capture(id, &owner, device.as_deref(), cleaning, &stopping, &started)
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
   cleaning: engine::Cleaning,
   stop: &AtomicBool,
   started: &mpsc::SyncSender<Result<(), String>>,
) -> Result<Vec<i16>, String> {
   let input = match engine::Input::open(device, ogg::OPUS_RATE, cleaning) {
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

pub fn stop(plugin: &str, args: &str) -> Result<String, SurfaceError> {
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
   let (path, file) = create(&dir, &format!("{}-{id}", file_safe(plugin)), extension)
      .map_err(|err| failed(op, format!("{}: {err}", dir.display())))?;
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
/// Ends every recording `plugin` still runs, dropping what it took.
pub fn unload(plugin: &str) {
   lock(recordings()).retain(|_, recording| {
      let held = recording.plugin == plugin;
      if held {
         recording.stop.store(true, Ordering::Release);
      }
      !held
   });
}

#[cfg(test)]
mod tests {
   use std::collections::VecDeque;

   use super::*;

   #[test]
   fn no_arguments_are_the_defaults() {
      assert!(parse::<RecordArgs>("t", "").is_ok());
      assert!(parse::<RecordArgs>("t", "{\"bogus\":1}").is_err());
   }

   #[test]
   fn a_recording_never_replaces_an_earlier_one() {
      let dir = std::env::temp_dir().join(format!("sunbird-takes-{}", std::process::id()));
      fs::create_dir_all(&dir).unwrap();
      let paths = [b"one", b"two", b"six"].map(|take| {
         let (path, mut file) = create(&dir, "notes-1", "wav").unwrap();
         std::io::Write::write_all(&mut file, take).unwrap();
         path
      });
      let held = paths.each_ref().map(|path| fs::read(path).unwrap());
      fs::remove_dir_all(&dir).unwrap();
      assert_eq!(paths[0], dir.join("notes-1.wav"));
      assert_eq!(held, [b"one", b"two", b"six"]);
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
      let session = engine::Session::start()?;
      let reader = engine::Reader::open(&session, source)?;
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