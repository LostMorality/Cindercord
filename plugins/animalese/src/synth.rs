//! The voice: which clip each letter of a message speaks, and the clips
//! laid out after another as one sound.

/// Samples a second of the sound the clips are laid out in.
const RATE: u32 = 44_100;
/// The clips, `sound01` to `sound30`.
pub const CLIPS: usize = 30;
const SH: usize = 27;
const TH: usize = 28;
const PAUSE: usize = 30;
/// The rates a browser's audio takes. A lower one would stretch a small file
/// to gigabytes.
const RATES: std::ops::RangeInclusive<u32> = 3_000..=768_000;

/// The numbers of the clips that say `lower`, a lowercased message.
pub fn letters(lower: &str) -> Vec<usize> {
   let mut found = Vec::new();
   let mut before = None;
   let mut chars = lower.chars().peekable();
   while let Some(char) = chars.next() {
      let mut last = char;
      match char {
         's' | 't' if chars.peek() == Some(&'h') => {
            found.push(if char == 's' { SH } else { TH });
            chars.next();
            last = 'h';
         },
         ',' | '?' => found.push(PAUSE),
         _ if before == Some(char) => {},
         'a'..='z' => found.push(char as usize - 'a' as usize + 1),
         _ => {},
      }
      before = Some(last);
   }
   found
}

/// The first channel of a 16-bit PCM WAV, at [`RATE`].
pub fn samples(wav: &[u8]) -> Option<Vec<i16>> {
   let half = |bytes: &[u8], at: usize| Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?));
   let word = |bytes: &[u8], at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
   if wav.get(..4)? != b"RIFF" || wav.get(8..12)? != b"WAVE" {
      return None;
   }
   let mut shape = None;
   let mut at = 12usize;
   loop {
      let name = wav.get(at..at.checked_add(4)?)?;
      let size = usize::try_from(word(wav, at + 4)?).ok()?;
      let start = at + 8;
      let end = start.checked_add(size)?;
      if name == b"fmt " {
         let format = wav.get(start..end)?;
         if half(format, 0)? != 1 || half(format, 14)? != 16 {
            return None;
         }
         shape = Some((usize::from(half(format, 2)?), word(format, 4)?));
      } else if name == b"data" {
         let (channels, rate) = shape.filter(|&(channels, rate)| channels > 0 && RATES.contains(&rate))?;
         let first = wav
            .get(start..end.min(wav.len()))?
            .chunks_exact(channels * 2)
            .map(|frame| i16::from_le_bytes([frame[0], frame[1]]))
            .collect::<Vec<_>>();
         return Some(resampled(first, rate));
      }
      at = end.checked_add(size % 2)?;
   }
}

#[expect(
   clippy::cast_possible_truncation,
   clippy::cast_sign_loss,
   clippy::cast_precision_loss,
   reason = "positions inside a short clip, and values between two samples"
)]
fn resampled(from: Vec<i16>, rate: u32) -> Vec<i16> {
   if rate == RATE || from.is_empty() {
      return from;
   }
   let step = f64::from(rate) / f64::from(RATE);
   (0..(from.len() as f64 / step) as usize)
      .map(|index| {
         let at = index as f64 * step;
         let left = from[(at as usize).min(from.len() - 1)];
         let right = from[(at as usize + 1).min(from.len() - 1)];
         (f64::from(left) + (f64::from(right) - f64::from(left)) * at.fract()) as i16
      })
      .collect()
}

/// The clips `letters` one slot after another as a WAV, `None` when none is
/// loaded. `random` gives numbers from 0 to 1.
#[expect(
   clippy::cast_possible_truncation,
   clippy::cast_sign_loss,
   clippy::cast_precision_loss,
   reason = "sample positions, which stay far below 2^52"
)]
pub fn speak(
   clips: &[Vec<i16>],
   letters: &[usize],
   question: bool,
   speed: f64,
   pitch: f64,
   mut random: impl FnMut() -> f64,
) -> Option<Vec<u8>> {
   let count = letters.len() as f64;
   let mut out = vec![0i16; ((f64::from(RATE) * (count * 0.1)) as usize).max(1)];
   let slot = (f64::from(RATE) * (0.09 / speed)) as usize;
   let mut offset = 0;
   let mut spoken = false;
   for (index, letter) in letters.iter().enumerate() {
      let Some(clip) = letter.checked_sub(1).and_then(|at| clips.get(at)) else {
         continue;
      };
      spoken = true;
      let mut shift = 2.8 * pitch + random() * 0.15;
      let index = index as f64;
      if question && index >= count * 0.8 {
         shift += (index - count * 0.8) / (count * 0.2) * 0.1 + 0.1;
      }
      let length = (clip.len() as f64 / shift) as usize;
      for (step, sample) in out.iter_mut().skip(offset).take(length).enumerate() {
         if let Some(&from) = clip.get((step as f64 * shift) as usize) {
            *sample = from;
         }
      }
      offset += slot;
   }
   // The original also plays the whole sound at the pitch's rate.
   spoken.then(|| wav(&out, (f64::from(RATE) * pitch).round() as u32))
}

fn wav(samples: &[i16], rate: u32) -> Vec<u8> {
   let size = u32::try_from(samples.len() * 2).unwrap_or(u32::MAX - 36);
   let mut out = Vec::with_capacity(samples.len() * 2 + 44);
   out.extend_from_slice(b"RIFF");
   out.extend_from_slice(&(size + 36).to_le_bytes());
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
   for sample in samples {
      out.extend_from_slice(&sample.to_le_bytes());
   }
   out
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn letters_follow_the_original() {
      assert_eq!(letters("hello"), [8, 5, 12, 15]);
      assert_eq!(letters("ship that"), [27, 9, 16, 28, 1, 20]);
      assert_eq!(letters("ssh shh"), [19, 27, 27]);
      assert_eq!(letters("a,, b??"), [1, 30, 30, 2, 30, 30]);
      assert_eq!(letters("a a"), [1, 1]);
      assert!(letters("123 !\u{1f5ff}").is_empty());
   }

   #[test]
   fn reads_the_first_channel_past_other_chunks() {
      let mut file = b"RIFF\0\0\0\0WAVEJUNK\x03\0\0\0abc\0fmt \x10\0\0\0\x01\0\x02\0".to_vec();
      file.extend_from_slice(&RATE.to_le_bytes());
      file.extend_from_slice(&(RATE * 4).to_le_bytes());
      file.extend_from_slice(b"\x04\0\x10\0data\x08\0\0\0\x01\0\x09\0\x02\0\x09\0");
      assert_eq!(samples(&file), Some(vec![1, 2]));
      assert_eq!(samples(&file[..30]), None);
      assert_eq!(samples(b"404: Not Found"), None);
   }

   #[test]
   fn refuses_a_rate_no_browser_plays() {
      let file = |rate: u32| {
         let mut file = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0".to_vec();
         file.extend_from_slice(&rate.to_le_bytes());
         file.extend_from_slice(&rate.wrapping_mul(2).to_le_bytes());
         file.extend_from_slice(b"\x02\0\x10\0data\x04\0\0\0\x01\0\x02\0");
         file
      };
      assert!(samples(&file(8_000)).is_some());
      for rate in [0, 1, u32::MAX] {
         assert_eq!(samples(&file(rate)), None, "{rate}");
      }
   }

   #[test]
   fn resamples_to_one_rate() {
      assert_eq!(resampled(vec![0, 100], RATE / 2), [0, 50, 100, 100]);
   }

   #[test]
   fn clips_start_a_slot_apart() {
      let clips = vec![vec![7i16; 2800], vec![9i16; 2800]];
      let out = speak(&clips, &[1, 2], false, 1.0, 1.0, || 0.0).unwrap();
      let at = |index: usize| i16::from_le_bytes([out[44 + index * 2], out[45 + index * 2]]);
      assert_eq!(out.len(), 44 + 8820 * 2);
      assert_eq!((at(0), at(999), at(1001)), (7, 7, 0));
      assert_eq!((at(3968), at(3969), at(4968), at(4970)), (0, 9, 9, 0));
      let high = speak(&clips, &[1, 2], true, 1.0, 1.5, || 1.0).unwrap();
      assert_eq!(u32::from_le_bytes(high[24..28].try_into().unwrap()), 66_150);
      assert!(speak(&[], &[1], false, 1.0, 1.0, || 0.0).is_none());
   }

   #[test]
   fn real_clips_parse() {
      let Ok(folder) = std::env::var("ANIMALESE_CLIPS") else {
         return;
      };
      let mut count = 0;
      for file in std::fs::read_dir(folder).unwrap() {
         let path = file.unwrap().path();
         let read = samples(&std::fs::read(&path).unwrap()).unwrap_or_default();
         assert!(read.len() > 1000, "{path:?}");
         count += 1;
      }
      assert!(count > 0);
   }
}
