//! Decoding in-process, for the systems without a decoder every machine has:
//! MP3, AAC, FLAC, Vorbis, WAV and the rest symphonia reads (not Opus).

use std::{
   cell::RefCell,
   collections::VecDeque,
   fs::File,
   io::Cursor,
   path::PathBuf,
   sync::Arc,
};

use symphonia::core::{
   codecs::audio::{
      AudioDecoder,
      AudioDecoderOptions,
   },
   errors::Error,
   formats::{
      FormatOptions,
      FormatReader,
      SeekMode,
      SeekTo,
      TrackType,
      probe::Hint,
   },
   io::{
      MediaSource,
      MediaSourceStream,
      MediaSourceStreamOptions,
   },
   meta::MetadataOptions,
   units::Time,
};

/// Where the bytes come from, kept so the sound can be opened again.
#[derive(Clone)]
pub enum Input {
   Memory(Arc<[u8]>),
   #[cfg_attr(windows, allow(dead_code))]
   File(PathBuf),
}

/// A sound handed out as interleaved `f32` frames.
pub struct Reader {
   pub channels: u16,
   pub rate:     u32,
   /// In milliseconds, when the container says.
   pub duration: Option<u64>,
   input:        Input,
   mime:         Option<String>,
   state:        RefCell<State>,
}

struct State {
   format:  Box<dyn FormatReader>,
   decoder: Box<dyn AudioDecoder>,
   track:   u32,
   /// The packet decoded to learn the sound's shape, not handed out yet.
   first:   Vec<f32>,
   /// Frames to drop before the next one handed out, after a seek.
   skip:    u64,
}

impl State {
   fn open(input: &Input, mime: Option<&str>) -> Result<(Self, Option<u64>), String> {
      let source: Box<dyn MediaSource> = match input {
         Input::Memory(bytes) => Box::new(Cursor::new(Arc::clone(bytes))),
         Input::File(path) => Box::new(File::open(path).map_err(|err| err.to_string())?),
      };
      let mut hint = Hint::new();
      if let Some(mime) = mime {
         hint.mime_type(mime);
      }
      let format = symphonia::default::get_probe()
         .probe(
            &hint,
            MediaSourceStream::new(source, MediaSourceStreamOptions::default()),
            FormatOptions::default(),
            MetadataOptions::default(),
         )
         .map_err(|err| format!("not a sound this can read: {err}"))?;
      let track = format
         .default_track(TrackType::Audio)
         .ok_or_else(|| "no audio in it".to_owned())?;
      let params = track
         .codec_params
         .as_ref()
         .and_then(|params| params.audio())
         .ok_or_else(|| "no audio in it".to_owned())?;
      let decoder = symphonia::default::get_codecs()
         .make_audio_decoder(params, &AudioDecoderOptions::default())
         .map_err(|err| format!("no decoder for it: {err}"))?;
      let id = track.id;
      let duration = track.time_base.zip(track.num_frames).and_then(|(base, frames)| {
         base.calc_time(i64::try_from(frames).ok()?.into()).map(millis)
      });
      Ok((
         Self {
            format,
            decoder,
            track: id,
            first: Vec::new(),
            skip: 0,
         },
         duration,
      ))
   }

   /// The next decoded packet with its channels and rate, `None` at the end.
   fn packet(&mut self, out: &mut Vec<f32>) -> Result<Option<(usize, u32)>, String> {
      loop {
         let packet = match self.format.next_packet() {
            Ok(Some(packet)) => packet,
            // A file cut short plays up to the cut.
            Ok(None) | Err(Error::IoError(_)) => return Ok(None),
            Err(err) => return Err(err.to_string()),
         };
         if packet.track_id != self.track {
            continue;
         }
         let audio = match self.decoder.decode(&packet) {
            Ok(audio) => audio,
            Err(Error::DecodeError(_)) => continue,
            Err(Error::IoError(_)) => return Ok(None),
            Err(err) => return Err(err.to_string()),
         };
         let shape = (audio.spec().channels().count(), audio.spec().rate());
         out.resize(audio.samples_interleaved(), 0.0);
         audio.copy_to_slice_interleaved(&mut *out);
         if !out.is_empty() && shape.0 > 0 && shape.1 > 0 {
            return Ok(Some(shape));
         }
      }
   }
}

#[expect(
   clippy::cast_possible_truncation,
   clippy::cast_sign_loss,
   reason = "a sound's length in milliseconds, clamped to positive"
)]
fn millis(time: Time) -> u64 {
   (time.as_secs_f64().max(0.0) * 1_000.0).round() as u64
}

impl Reader {
   pub fn new(input: Input, mime: Option<&str>) -> Result<Self, String> {
      let (mut state, duration) = State::open(&input, mime)?;
      let mut first = Vec::new();
      let (channels, rate) = state
         .packet(&mut first)?
         .ok_or_else(|| "the sound is empty".to_owned())?;
      state.first = first;
      Ok(Self {
         channels: u16::try_from(channels).map_err(|_| "too many channels".to_owned())?,
         rate,
         duration,
         input,
         mime: mime.map(str::to_owned),
         state: RefCell::new(state),
      })
   }

   /// Appends the next packet to `queue`, answering whether there may be more.
   pub fn read(&self, queue: &mut VecDeque<f32>) -> Result<bool, String> {
      let mut state = self.state.borrow_mut();
      let channels = usize::from(self.channels);
      let mut part = std::mem::take(&mut state.first);
      if part.is_empty() {
         match state.packet(&mut part)? {
            // A sound that changes shape part way plays up to there.
            Some(shape) if shape == (channels, self.rate) => {},
            _ => return Ok(false),
         }
      }
      let frames = part.len() / channels;
      let dropped = usize::try_from(state.skip).map_or(frames, |skip| skip.min(frames));
      state.skip -= dropped as u64;
      queue.extend(&part[dropped * channels..frames * channels]);
      Ok(true)
   }

   /// Moves to `ms`, straight there when the container can, by decoding up to
   /// it from the start when it can't.
   pub fn seek(&self, ms: u64) -> Result<(), String> {
      let mut state = self.state.borrow_mut();
      if ms > 0 && self.jump(&mut state, ms).is_some() {
         return Ok(());
      }
      (*state, _) = State::open(&self.input, self.mime.as_deref())?;
      state.skip = ms.saturating_mul(u64::from(self.rate)) / 1_000;
      Ok(())
   }

   fn jump(&self, state: &mut State, ms: u64) -> Option<()> {
      let track = state.track;
      let base = state
         .format
         .tracks()
         .iter()
         .find(|other| other.id == track)?
         .time_base?;
      #[expect(clippy::cast_precision_loss, reason = "milliseconds of a sound")]
      let time = Time::try_from_secs_f64(ms as f64 / 1_000.0)?;
      let landed = state
         .format
         .seek(SeekMode::Accurate, SeekTo::Time {
            time,
            track_id: Some(track),
         })
         .ok()?;
      state.decoder.reset();
      state.first.clear();
      let actual = millis(base.calc_time(landed.actual_ts)?);
      state.skip = ms.saturating_sub(actual) * u64::from(self.rate) / 1_000;
      Some(())
   }
}

/// Changes the rate of interleaved frames as they stream through, by drawing
/// a line between neighbours.
#[cfg_attr(windows, allow(dead_code))]
pub struct Resampler {
   channels: usize,
   /// Source frames per output frame.
   step:     f64,
   /// Where the next output frame falls, in source frames after `last`.
   at:       f64,
   last:     Vec<f32>,
}

impl Resampler {
   pub fn new(channels: usize, from: u32, to: u32) -> Self {
      Self {
         channels,
         step: f64::from(from) / f64::from(to.max(1)),
         at: 1.0,
         last: vec![0.0; channels],
      }
   }

   /// Converts `input`, whole frames, onto the end of `out`.
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_sign_loss,
      clippy::cast_precision_loss,
      reason = "positions inside one block of samples"
   )]
   pub fn push(&mut self, input: &[f32], out: &mut Vec<f32>) {
      let frames = input.len() / self.channels;
      if frames == 0 {
         return;
      }
      let end = frames as f64;
      while self.at.total_cmp(&end).is_le() {
         let whole = self.at.floor();
         let part = (self.at - whole) as f32;
         let index = whole as usize;
         for channel in 0..self.channels {
            let sample = |frame: usize| {
               if frame == 0 {
                  self.last[channel]
               } else {
                  input[(frame.min(frames) - 1) * self.channels + channel]
               }
            };
            let (low, high) = (sample(index), sample(index + 1));
            out.push((high - low).mul_add(part, low));
         }
         self.at += self.step;
      }
      self.at -= end;
      self
         .last
         .copy_from_slice(&input[(frames - 1) * self.channels..frames * self.channels]);
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   /// A mono 16-bit WAV whose samples count up, one step a frame.
   fn ramp(frames: u16, rate: u32) -> Input {
      let mut out = Vec::new();
      let size = u32::from(frames) * 2;
      out.extend_from_slice(b"RIFF");
      out.extend_from_slice(&(36 + size).to_le_bytes());
      out.extend_from_slice(b"WAVEfmt ");
      out.extend_from_slice(&16u32.to_le_bytes());
      out.extend_from_slice(&1u16.to_le_bytes());
      out.extend_from_slice(&1u16.to_le_bytes());
      out.extend_from_slice(&rate.to_le_bytes());
      out.extend_from_slice(&(rate * 2).to_le_bytes());
      out.extend_from_slice(&2u16.to_le_bytes());
      out.extend_from_slice(&16u16.to_le_bytes());
      out.extend_from_slice(b"data");
      out.extend_from_slice(&size.to_le_bytes());
      for frame in 0..frames {
         out.extend_from_slice(&frame.to_le_bytes());
      }
      Input::Memory(out.into())
   }

   fn rest(reader: &Reader) -> Vec<f32> {
      let mut queue = VecDeque::new();
      while reader.read(&mut queue).expect("the ramp decodes") {}
      queue
         .into_iter()
         .map(|sample| (sample * 32_768.0).round())
         .collect()
   }

   #[test]
   fn a_wav_is_read_whole_and_again() {
      let reader = Reader::new(ramp(8_000, 8_000), Some("audio/wav")).expect("the ramp opens");
      assert_eq!((reader.channels, reader.rate), (1, 8_000));
      assert_eq!(reader.duration, Some(1_000));
      let all = rest(&reader);
      assert_eq!(all.len(), 8_000);
      assert_eq!(all[7_999].to_bits(), 7_999f32.to_bits());
      reader.seek(0).expect("back to the start");
      assert_eq!(rest(&reader), all);
   }

   #[test]
   fn a_seek_lands_on_the_frame() {
      let reader = Reader::new(ramp(8_000, 8_000), None).expect("the ramp opens");
      for ms in [500u16, 1, 999, 250] {
         reader.seek(ms.into()).expect("inside the sound");
         let tail = rest(&reader);
         let from = usize::from(ms) * 8;
         assert_eq!(tail.len(), 8_000 - from, "{ms} ms");
         assert_eq!(tail[0].to_bits(), f32::from(ms * 8).to_bits(), "{ms} ms");
      }
      reader.seek(60_000).expect("past the end is only silence");
      assert_eq!(rest(&reader).len(), 0);
   }

   #[test]
   fn noise_is_refused() {
      assert!(Reader::new(Input::Memory(vec![7u8; 4_096].into()), None).is_err());
      assert!(Reader::new(Input::Memory(Vec::new().into()), None).is_err());
   }

   #[test]
   fn resampling_keeps_the_line_across_blocks() {
      let input: Vec<f32> = (1..=100u8).map(f32::from).collect();
      let mut whole = Vec::new();
      Resampler::new(1, 1, 2).push(&input, &mut whole);
      assert_eq!(whole.len(), 199);
      assert!((whole[1] - 1.5).abs() < 1e-4 && (whole[198] - 100.0).abs() < 1e-4);
      let mut resampler = Resampler::new(1, 1, 2);
      let mut parts = Vec::new();
      for block in input.chunks(7) {
         resampler.push(block, &mut parts);
      }
      assert_eq!(parts.len(), whole.len());
      assert!(parts.iter().zip(&whole).all(|(a, b)| (a - b).abs() < 1e-3));

      let mut half = Vec::new();
      let stereo: Vec<f32> = (0..200u8).map(|i| if i % 2 == 0 { 1.0 } else { -1.0 }).collect();
      Resampler::new(2, 2, 1).push(&stereo, &mut half);
      assert_eq!(half.len(), 100);
      assert!(half.chunks(2).all(|pair| pair == [1.0, -1.0]));
   }
}
