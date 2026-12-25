//! Playback on macOS and Linux: [`super::soft`] decodes, and one output per
//! sound (an audio queue, or a `PulseAudio` or ALSA stream) plays it, so sounds
//! mix in the system's own mixer.

use std::{
   collections::VecDeque,
   path::PathBuf,
};

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod sink;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod sink;

use sink::Sink;

use super::soft::{
   self,
   Resampler,
};

/// Rates every output takes as they are; others are converted to [`USUAL`].
const TAKEN: std::ops::RangeInclusive<u32> = 8_000..=192_000;
const USUAL: u32 = 48_000;

/// What the thread needs before it can decode: nothing here.
pub struct Session;

impl Session {
   #[expect(clippy::unnecessary_wraps, reason = "starting it can fail on Windows")]
   pub const fn start() -> Result<Self, String> {
      Ok(Self)
   }
}

pub enum Source<'a> {
   /// The bytes and their MIME type.
   Memory(&'a [u8], &'a str),
   /// A path or an http(s) address.
   Url(&'a str),
}

pub struct Reader(soft::Reader);

impl std::ops::Deref for Reader {
   type Target = soft::Reader;

   fn deref(&self) -> &soft::Reader {
      &self.0
   }
}

impl Reader {
   pub fn open(_session: &Session, source: &Source<'_>) -> Result<Self, String> {
      let (input, mime) = match *source {
         Source::Memory(bytes, mime) => (soft::Input::Memory(bytes.into()), Some(mime)),
         Source::Url(url) if url.starts_with("https://") || url.starts_with("http://") => {
            let bytes = phoenix_runtime::fetch::get(url).map_err(|err| err.to_string())?;
            (soft::Input::Memory(bytes.into()), None)
         },
         Source::Url(path) => (soft::Input::File(PathBuf::from(path)), None),
      };
      soft::Reader::new(input, mime).map(Self)
   }
}

/// One sound's output. Frames are counted at the rate it was opened with,
/// whatever the system plays at.
pub struct Output {
   sink:      Sink,
   channels:  usize,
   rate:      u32,
   played:    u32,
   resampler: Option<Resampler>,
   samples:   Vec<f32>,
   converted: Vec<f32>,
}

impl Output {
   /// The default output; the caller refuses any other `device`.
   pub fn open(_device: Option<&str>, channels: u16, rate: u32) -> Result<Self, String> {
      let played = if TAKEN.contains(&rate) { rate } else { USUAL };
      Ok(Self {
         sink: Sink::open(channels, played)?,
         channels: channels.into(),
         rate,
         played,
         resampler: (played != rate).then(|| Resampler::new(channels.into(), rate, played)),
         samples: Vec::new(),
         converted: Vec::new(),
      })
   }

   #[expect(clippy::cast_possible_truncation, reason = "clamped to a u32 first")]
   fn scaled(&self, frames: u32) -> u32 {
      (u64::from(frames) * u64::from(self.rate) / u64::from(self.played)).min(u32::MAX.into())
         as u32
   }

   /// Frames written that have not been heard yet.
   pub fn queued(&self) -> Result<u32, String> {
      let queued = self.sink.queued()?;
      Ok(self.scaled(queued).max(u32::from(queued > 0)))
   }

   /// Frames [`Output::write`] takes now.
   pub fn room(&self) -> Result<u32, String> {
      let room = self.sink.room()?;
      // Converting may round a frame up on each side.
      Ok(match self.resampler {
         Some(_) => self.scaled(room.saturating_sub(2)),
         None => room,
      })
   }

   /// Writes what fits from the front of `queue` at `volume`, answering the
   /// frames taken.
   pub fn write(&mut self, queue: &mut VecDeque<f32>, volume: f32) -> Result<u32, String> {
      let frames = (queue.len() / self.channels).min(self.room()? as usize);
      if frames == 0 {
         return Ok(0);
      }
      self.samples.clear();
      self.samples.extend(
         queue
            .drain(..frames * self.channels)
            .map(|sample| (sample * volume).clamp(-1.0, 1.0)),
      );
      if let Some(resampler) = &mut self.resampler {
         self.converted.clear();
         resampler.push(&self.samples, &mut self.converted);
         self.sink.write(&self.converted)?;
      } else {
         self.sink.write(&self.samples)?;
      }
      u32::try_from(frames).map_err(|err| err.to_string())
   }

   #[cfg_attr(
      target_os = "linux",
      expect(clippy::missing_const_for_fn, reason = "macOS calls the system here")
   )]
   pub fn pause(&self) {
      self.sink.pause();
   }

   #[cfg_attr(
      target_os = "linux",
      expect(clippy::missing_const_for_fn, reason = "macOS calls the system here")
   )]
   pub fn resume(&self) -> Result<(), String> {
      self.sink.resume()
   }

   /// Drops what is queued, for a seek.
   pub fn reset(&mut self) {
      self.sink.reset();
      if self.resampler.is_some() {
         self.resampler = Some(Resampler::new(self.channels, self.rate, self.played));
      }
   }
}
