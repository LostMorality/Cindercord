//! Sound files decoded, turned down and played for the `sounds` interface.
//!
//! Discord's own player only reads MP3, Ogg Vorbis, FLAC and WAV, and takes
//! the volume from its caller, so a clip that needs another volume or comes
//! from any other format is handed over as a WAV made here.

use std::{
   io::Cursor,
   sync::atomic::{
      AtomicU64,
      Ordering,
   },
};

use symphonia::core::{
   audio::sample::Sample,
   codecs::audio::AudioDecoderOptions,
   errors::Error,
   formats::{
      FormatOptions,
      TrackType,
      probe::Hint,
   },
   io::MediaSourceStream,
   meta::MetadataOptions,
};

/// Five minutes of 48 kHz stereo, so a long file never fills memory.
const MOST_SAMPLES: usize = 48_000 * 2 * 60 * 5;

/// `bytes` as a 16-bit WAV at `volume` percent, `None` when they don't decode.
pub fn wav(bytes: &[u8], volume: u8) -> Option<Vec<u8>> {
   let source = MediaSourceStream::new(
      Box::new(Cursor::new(bytes.to_vec())),
      symphonia::core::io::MediaSourceStreamOptions::default(),
   );
   let mut format = symphonia::default::get_probe()
      .probe(
         &Hint::new(),
         source,
         FormatOptions::default(),
         MetadataOptions::default(),
      )
      .ok()?;
   let track = format.default_track(TrackType::Audio)?;
   let id = track.id;
   let mut decoder = symphonia::default::get_codecs()
      .make_audio_decoder(
         track.codec_params.as_ref()?.audio()?,
         &AudioDecoderOptions::default(),
      )
      .ok()?;

   let mut shape = None;
   let mut samples: Vec<f32> = Vec::new();
   let mut part: Vec<f32> = Vec::new();
   while samples.len() < MOST_SAMPLES {
      let Ok(Some(packet)) = format.next_packet() else {
         break;
      };
      if packet.track_id != id {
         continue;
      }
      let audio = match decoder.decode(&packet) {
         Ok(audio) => audio,
         Err(Error::DecodeError(_)) => continue,
         Err(_) => break,
      };
      let spec = (audio.spec().rate(), audio.spec().channels().count());
      // A file that changes shape part way plays up to there.
      if *shape.get_or_insert(spec) != spec {
         break;
      }
      part.resize(audio.samples_interleaved(), f32::MID);
      audio.copy_to_slice_interleaved(&mut part);
      samples.extend_from_slice(&part);
   }
   let (rate, channels) = shape?;
   if samples.is_empty() {
      return None;
   }
   write_wav(&samples, rate, channels, volume)
}

fn write_wav(samples: &[f32], rate: u32, channels: usize, volume: u8) -> Option<Vec<u8>> {
   const HEADER: u32 = 36;
   let channels = u16::try_from(channels).ok().filter(|&count| count > 0)?;
   let frame = channels.checked_mul(2)?;
   let size = u32::try_from(samples.len().checked_mul(2)?).ok()?;
   let mut out = Vec::with_capacity(samples.len() * 2 + 44);
   out.extend_from_slice(b"RIFF");
   out.extend_from_slice(&HEADER.checked_add(size)?.to_le_bytes());
   out.extend_from_slice(b"WAVEfmt ");
   out.extend_from_slice(&16u32.to_le_bytes());
   out.extend_from_slice(&1u16.to_le_bytes());
   out.extend_from_slice(&channels.to_le_bytes());
   out.extend_from_slice(&rate.to_le_bytes());
   out.extend_from_slice(&rate.checked_mul(u32::from(frame))?.to_le_bytes());
   out.extend_from_slice(&frame.to_le_bytes());
   out.extend_from_slice(&16u16.to_le_bytes());
   out.extend_from_slice(b"data");
   out.extend_from_slice(&size.to_le_bytes());
   let gain = f32::from(volume.min(100)) / 100.0 * f32::from(i16::MAX);
   for sample in samples {
      #[expect(
         clippy::cast_possible_truncation,
         reason = "clamped to an i16's range first"
      )]
      let sample = (sample.clamp(-1.0, 1.0) * gain).round() as i16;
      out.extend_from_slice(&sample.to_le_bytes());
   }
   Some(out)
}

/// Raised by every start and stop, which ends the sound before it.
static RUN: AtomicU64 = AtomicU64::new(0);

/// What [`play`] checks, so a sound stopped while it was still being decoded
/// never starts.
pub fn ticket() -> u64 {
   RUN.load(Ordering::SeqCst)
}

/// The run a sound asked for at `ticket` starts, unless another start or stop
/// came since.
fn begin(ticket: u64) -> Option<u64> {
   let run = ticket + 1;
   RUN.compare_exchange(ticket, run, Ordering::SeqCst, Ordering::SeqCst)
      .ok()
      .map(|_| run)
}

/// How long a WAV of [`write_wav`] plays.
#[cfg(windows)]
fn length(wav: &[u8]) -> std::time::Duration {
   let word = |at: usize| {
      wav.get(at..at + 4)
         .and_then(|bytes| bytes.try_into().ok())
         .map_or(0, u32::from_le_bytes)
   };
   let (each_second, size) = (word(28), word(40));
   std::time::Duration::from_millis(u64::from(size) * 1000 / u64::from(each_second).max(1))
}

/// Plays a WAV once, in place of the one playing before it, and returns when it
/// ended or was stopped. False when it can't be played, not when a stop came
/// since `ticket`.
#[cfg(windows)]
pub fn play(wav: Vec<u8>, ticket: u64) -> bool {
   let length = length(&wav);
   let run = match start(wav, ticket) {
      Ok(Some(run)) => run,
      Ok(None) => return true,
      Err(()) => return false,
   };
   let started = std::time::Instant::now();
   while RUN.load(Ordering::SeqCst) == run && started.elapsed() < length {
      std::thread::sleep(std::time::Duration::from_millis(50));
   }
   true
}

/// The run that plays `wav`, `None` when a stop came since `ticket`.
#[cfg(windows)]
#[expect(
   clippy::significant_drop_tightening,
   reason = "the bytes must not change hands before the sound started"
)]
fn start(wav: Vec<u8>, ticket: u64) -> Result<Option<u64>, ()> {
   use std::sync::PoisonError;

   let mut playing = PLAYING.lock().unwrap_or_else(PoisonError::into_inner);
   let Some(run) = begin(ticket) else {
      return Ok(None);
   };
   stop_playing();
   let playing = playing.insert(wav);
   // SAFETY: the bytes stay in `PLAYING` until `stop_playing` returned, which
   // is what an asynchronous sound from memory asks for.
   let started = unsafe {
      PlaySoundW(
         playing.as_ptr().cast(),
         std::ptr::null_mut(),
         SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
      )
   };
   if started == 0 { Err(()) } else { Ok(Some(run)) }
}

#[cfg(windows)]
pub fn stop() {
   let mut playing = PLAYING
      .lock()
      .unwrap_or_else(std::sync::PoisonError::into_inner);
   RUN.fetch_add(1, Ordering::SeqCst);
   stop_playing();
   *playing = None;
}

#[cfg(windows)]
static PLAYING: std::sync::Mutex<Option<Vec<u8>>> = std::sync::Mutex::new(None);

#[cfg(windows)]
const SND_ASYNC: u32 = 0x1;
#[cfg(windows)]
const SND_NODEFAULT: u32 = 0x2;
#[cfg(windows)]
const SND_MEMORY: u32 = 0x4;

#[cfg(windows)]
#[link(name = "winmm")]
unsafe extern "system" {
   fn PlaySoundW(sound: *const u16, module: *mut std::ffi::c_void, flags: u32) -> std::ffi::c_int;
}

#[cfg(windows)]
fn stop_playing() {
   // SAFETY: a null sound only stops what this process plays this way.
   unsafe { PlaySoundW(std::ptr::null(), std::ptr::null_mut(), 0) };
}

/// Plays a WAV once through the system's own player, in place of the one
/// playing before it, and returns when it ends. False when it can't be played,
/// not when a stop came since `ticket`.
#[cfg(not(windows))]
pub fn play(wav: Vec<u8>, ticket: u64) -> bool {
   let Some(run) = begin(ticket) else {
      return true;
   };
   // Each run has a file of its own, so ending one never takes the next's.
   let path = std::env::temp_dir().join(format!(
      "cindercord-preview-{}-{run}.wav",
      std::process::id()
   ));
   let written = write_new(&path, &wav);
   drop(wav);
   if let Err(err) = written {
      log::warn!("sound preview: {err}");
      return false;
   }
   let mut players = PLAYERS.iter();
   let Some(first) = start(&mut players, &path) else {
      log::warn!("sound preview: none of {PLAYERS:?} starts");
      let _ = std::fs::remove_file(&path);
      return false;
   };
   let mut next = Some(first);
   while let Some(child) = next {
      next = if finished(child, run) || self::ticket() != run {
         None
      } else {
         start(&mut players, &path)
      };
   }
   let _ = std::fs::remove_file(&path);
   true
}

#[cfg(not(windows))]
const PLAYERS: &[&str] = if cfg!(target_os = "macos") {
   &["/usr/bin/afplay"]
} else {
   &["pw-play", "paplay", "aplay"]
};

/// Writes a file that wasn't there, so a link left in the shared folder is
/// never followed.
#[cfg(not(windows))]
fn write_new(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
   use std::io::Write as _;

   if let Err(err) = std::fs::remove_file(path)
      && err.kind() != std::io::ErrorKind::NotFound
   {
      return Err(err);
   }
   let written = std::fs::File::create_new(path)?.write_all(bytes);
   if written.is_err() {
      let _ = std::fs::remove_file(path);
   }
   written
}

/// The first of `players` that starts.
#[cfg(not(windows))]
fn start(
   players: &mut std::slice::Iter<'_, &str>,
   path: &std::path::Path,
) -> Option<std::process::Child> {
   players.find_map(|player| {
      std::process::Command::new(player)
         .arg(path)
         .stdin(std::process::Stdio::null())
         .stdout(std::process::Stdio::null())
         .stderr(std::process::Stdio::null())
         .spawn()
         .ok()
   })
}

/// Waits for `child` to end, ending it when `run` does. False when it failed
/// on its own, so another player may do better.
#[cfg(not(windows))]
fn finished(mut child: std::process::Child, run: u64) -> bool {
   while RUN.load(Ordering::SeqCst) == run {
      match child.try_wait() {
         Ok(None) => std::thread::sleep(std::time::Duration::from_millis(50)),
         Ok(Some(status)) => return status.success(),
         Err(_) => break,
      }
   }
   let _ = child.kill();
   let _ = child.wait();
   true
}

#[cfg(not(windows))]
pub fn stop() {
   RUN.fetch_add(1, Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
   use super::*;

   fn peak(wav: &[u8]) -> i16 {
      wav[44..]
         .as_chunks::<2>()
         .0
         .iter()
         .map(|&sample| i16::from_le_bytes(sample).saturating_abs())
         .max()
         .unwrap_or_default()
   }

   #[test]
   fn a_wav_reads_back_at_its_volume() {
      let tone = (0u8..200)
         .map(|at| if at % 20 < 10 { 0.5 } else { -0.5 })
         .collect::<Vec<f32>>();
      let full = write_wav(&tone, 48_000, 2, 100).unwrap();
      assert!((16_383..=16_384).contains(&peak(&full)));
      let half = wav(&full, 50).unwrap();
      assert_eq!(half.len(), full.len());
      assert!((8_190..=8_193).contains(&peak(&half)));
      assert_eq!(peak(&wav(&full, 0).unwrap()), 0);
   }

   #[cfg(windows)]
   #[test]
   fn a_wav_tells_its_length() {
      let second = write_wav(&vec![0.0; 96_000], 48_000, 2, 100).unwrap();
      assert_eq!(length(&second), std::time::Duration::from_secs(1));
      assert_eq!(length(b"RIFF"), std::time::Duration::ZERO);
   }

   #[test]
   fn a_stop_cancels_a_sound_still_being_decoded() {
      let before = ticket();
      stop();
      assert_eq!(begin(before), None);
      let now = ticket();
      assert_eq!(begin(now), Some(now + 1));
      assert_eq!(begin(now), None);
   }

   #[test]
   fn other_bytes_are_no_sound() {
      assert_eq!(wav(b"not a sound at all", 100), None);
      assert_eq!(wav(&[], 100), None);
   }
}
