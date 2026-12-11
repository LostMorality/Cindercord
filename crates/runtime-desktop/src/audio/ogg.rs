//! Ogg Opus files (RFC 7845) and WAV files from recorded samples, and the
//! voice message waveform Discord shows. Pure code, so the tests run anywhere.

use std::io::{
   self,
   Write,
};

/// Opus always runs at 48 kHz.
pub const OPUS_RATE: u32 = 48_000;
/// 20 ms at [`OPUS_RATE`], the frame size voice messages use.
pub const OPUS_FRAME: usize = 960;
/// Packets per Ogg page, about a second of audio, well under the 255
/// segment limit for any packet a 20 ms frame encodes to.
const PACKETS_PER_PAGE: usize = 50;
const VENDOR: &[u8] = b"phoenix";

const fn crc_table() -> [u32; 256] {
   let mut table = [0u32; 256];
   let mut index = 0;
   while index < 256 {
      #[allow(clippy::cast_possible_truncation)]
      let mut crc = (index as u32) << 24;
      let mut bit = 0;
      while bit < 8 {
         crc = if crc & 0x8000_0000 == 0 {
            crc << 1
         } else {
            (crc << 1) ^ 0x04C1_1DB7
         };
         bit += 1;
      }
      table[index] = crc;
      index += 1;
   }
   table
}

static CRC: [u32; 256] = crc_table();

/// Ogg's page checksum: CRC-32, polynomial `0x04C11DB7`, no reflection, zero
/// start and no final xor.
#[must_use]
pub fn crc(bytes: &[u8]) -> u32 {
   bytes.iter().fold(0, |crc, &byte| {
      (crc << 8) ^ CRC[(((crc >> 24) as u8) ^ byte) as usize]
   })
}

const BOS: u8 = 0x02;
const EOS: u8 = 0x04;

/// One Ogg page holding whole `packets`.
fn page(serial: u32, sequence: u32, granule: u64, flags: u8, packets: &[&[u8]]) -> Vec<u8> {
   let mut lacing = Vec::new();
   for packet in packets {
      lacing.extend(std::iter::repeat_n(255u8, packet.len() / 255));
      lacing.push(u8::try_from(packet.len() % 255).unwrap_or(0));
   }
   debug_assert!(
      lacing.len() <= 255,
      "an Ogg page holds at most 255 segments"
   );
   let mut out =
      Vec::with_capacity(27 + lacing.len() + packets.iter().map(|p| p.len()).sum::<usize>());
   out.extend_from_slice(b"OggS");
   out.push(0);
   out.push(flags);
   out.extend_from_slice(&granule.to_le_bytes());
   out.extend_from_slice(&serial.to_le_bytes());
   out.extend_from_slice(&sequence.to_le_bytes());
   out.extend_from_slice(&0u32.to_le_bytes());
   out.push(u8::try_from(lacing.len()).unwrap_or(u8::MAX));
   out.extend_from_slice(&lacing);
   for packet in packets {
      out.extend_from_slice(packet);
   }
   let sum = crc(&out);
   out[22..26].copy_from_slice(&sum.to_le_bytes());
   out
}

/// The `OpusHead` packet for a mono stream.
#[must_use]
pub fn opus_head(pre_skip: u16, input_rate: u32) -> Vec<u8> {
   let mut head = Vec::with_capacity(19);
   head.extend_from_slice(b"OpusHead");
   head.push(1);
   head.push(1);
   head.extend_from_slice(&pre_skip.to_le_bytes());
   head.extend_from_slice(&input_rate.to_le_bytes());
   head.extend_from_slice(&0i16.to_le_bytes());
   head.push(0);
   head
}

/// The `OpusTags` packet, with no user comments.
#[must_use]
pub fn opus_tags() -> Vec<u8> {
   let mut tags = Vec::with_capacity(16 + VENDOR.len());
   tags.extend_from_slice(b"OpusTags");
   tags.extend_from_slice(&u32::try_from(VENDOR.len()).unwrap_or(0).to_le_bytes());
   tags.extend_from_slice(VENDOR);
   tags.extend_from_slice(&0u32.to_le_bytes());
   tags
}

/// Writes a mono Ogg Opus stream of [`OPUS_FRAME`]-sample packets.
pub struct OggOpus<W: Write> {
   out:      W,
   serial:   u32,
   sequence: u32,
   pre_skip: u64,
   samples:  u64,
   pending:  Vec<Vec<u8>>,
}

impl<W: Write> OggOpus<W> {
   /// Writes the two header pages.
   pub fn new(mut out: W, serial: u32, pre_skip: u16) -> io::Result<Self> {
      out.write_all(&page(serial, 0, 0, BOS, &[&opus_head(pre_skip, OPUS_RATE)]))?;
      out.write_all(&page(serial, 1, 0, 0, &[&opus_tags()]))?;
      Ok(Self {
         out,
         serial,
         sequence: 2,
         pre_skip: u64::from(pre_skip),
         samples: 0,
         pending: Vec::new(),
      })
   }

   /// Adds one encoded frame of [`OPUS_FRAME`] samples.
   pub fn packet(&mut self, packet: &[u8]) -> io::Result<()> {
      self.pending.push(packet.to_vec());
      self.samples += OPUS_FRAME as u64;
      if self.pending.len() >= PACKETS_PER_PAGE {
         self.flush_page(0)?;
      }
      Ok(())
   }

   fn flush_page(&mut self, flags: u8) -> io::Result<()> {
      let packets = self
         .pending
         .iter()
         .map(Vec::as_slice)
         .collect::<Vec<&[u8]>>();
      let bytes = page(
         self.serial,
         self.sequence,
         self.pre_skip + self.samples,
         flags,
         &packets,
      );
      self.out.write_all(&bytes)?;
      self.sequence += 1;
      self.pending.clear();
      Ok(())
   }

   /// Writes the last page, marked end of stream, and hands the writer back.
   pub fn finish(mut self) -> io::Result<W> {
      self.flush_page(EOS)?;
      self.out.flush()?;
      Ok(self.out)
   }
}

/// A 16-bit mono PCM WAV file of `samples`, each clamped to -1..=1.
pub fn write_wav(mut out: impl Write, rate: u32, samples: &[f32]) -> io::Result<()> {
   let data = u32::try_from(samples.len() * 2)
      .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "recording too long for WAV"))?;
   out.write_all(b"RIFF")?;
   out.write_all(&(36 + data).to_le_bytes())?;
   out.write_all(b"WAVEfmt ")?;
   out.write_all(&16u32.to_le_bytes())?;
   out.write_all(&1u16.to_le_bytes())?;
   out.write_all(&1u16.to_le_bytes())?;
   out.write_all(&rate.to_le_bytes())?;
   out.write_all(&(rate * 2).to_le_bytes())?;
   out.write_all(&2u16.to_le_bytes())?;
   out.write_all(&16u16.to_le_bytes())?;
   out.write_all(b"data")?;
   out.write_all(&data.to_le_bytes())?;
   let mut bytes = Vec::with_capacity(samples.len() * 2);
   for sample in samples {
      #[allow(clippy::cast_possible_truncation)]
      let value = (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16;
      bytes.extend_from_slice(&value.to_le_bytes());
   }
   out.write_all(&bytes)?;
   out.flush()
}

const WAVEFORM_MIN_BINS: usize = 32;
const WAVEFORM_MAX_BINS: usize = 256;
const WAVEFORM_BINS_PER_SECOND: f64 = 10.0;

/// The voice message waveform: one byte of loudness (RMS) per tenth of a
/// second, 32 to 256 of them, then scaled up so quiet recordings still show,
/// as Equicord's `VoiceMessages` computes it.
#[must_use]
pub fn waveform(samples: &[f32], rate: u32) -> Vec<u8> {
   if samples.is_empty() || rate == 0 {
      return Vec::new();
   }
   #[allow(clippy::cast_precision_loss)]
   let seconds = samples.len() as f64 / f64::from(rate);
   #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
   let by_time = (seconds * WAVEFORM_BINS_PER_SECOND).floor() as usize;
   let bins = by_time.clamp(WAVEFORM_MIN_BINS.min(samples.len()), WAVEFORM_MAX_BINS);
   let per_bin = (samples.len() / bins).max(1);
   let mut out = (0..bins)
      .map(|bin| {
         let chunk = samples.get(bin * per_bin..((bin + 1) * per_bin).min(samples.len()));
         let chunk = chunk.unwrap_or_default();
         if chunk.is_empty() {
            return 0;
         }
         let sum = chunk
            .iter()
            .map(|&s| f64::from(s) * f64::from(s))
            .sum::<f64>();
         #[allow(clippy::cast_precision_loss)]
         let rms = (sum / chunk.len() as f64).sqrt();
         #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
         let value = (rms * 255.0).floor().clamp(0.0, 255.0) as u8;
         value
      })
      .collect::<Vec<u8>>();
   let max = out.iter().copied().max().unwrap_or(0);
   if max > 0 {
      let max = f64::from(max);
      let easing = (100.0 * (max / 255.0).powi(3)).min(1.0);
      let ratio = (255.0 / max - 1.0).mul_add(easing, 1.0);
      for value in &mut out {
         #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
         let scaled = (f64::from(*value) * ratio).floor().min(255.0) as u8;
         *value = scaled;
      }
   }
   out
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn crc_matches_known_ogg_vector() {
      // The CRC of "OggS" with the Ogg polynomial, as libogg computes it.
      assert_eq!(crc(b""), 0);
      let mut bytes = b"123456789".to_vec();
      assert_eq!(crc(&bytes), 0x89A1_897F);
      bytes.clear();
   }

   #[test]
   fn page_checksum_verifies() {
      let bytes = page(7, 3, 1234, 0, &[b"abc", &[0u8; 300]]);
      assert_eq!(&bytes[..4], b"OggS");
      assert_eq!(
         bytes[26], 3,
         "300 bytes lace as 255 + 45, plus the 3-byte packet"
      );
      let mut zeroed = bytes.clone();
      zeroed[22..26].fill(0);
      assert_eq!(
         u32::from_le_bytes(bytes[22..26].try_into().unwrap()),
         crc(&zeroed)
      );
   }

   #[test]
   fn packet_of_exactly_255_gets_a_zero_segment() {
      let bytes = page(1, 0, 0, 0, &[&[1u8; 255]]);
      assert_eq!(bytes[26], 2);
      assert_eq!(&bytes[27..29], &[255, 0]);
   }

   #[test]
   fn ogg_opus_stream_layout() {
      let mut writer = OggOpus::new(Vec::new(), 42, 312).unwrap();
      for _ in 0..(PACKETS_PER_PAGE + 3) {
         writer.packet(&[0xF8, 0xFF, 0xFE]).unwrap();
      }
      let out = writer.finish().unwrap();
      let pages = split_pages(&out);
      assert_eq!(pages.len(), 4);
      assert_eq!(pages[0].1, BOS);
      assert_eq!(&pages[0].4[..8], b"OpusHead");
      assert_eq!(&pages[1].4[..8], b"OpusTags");
      assert_eq!(pages[2].2, 312 + (PACKETS_PER_PAGE * OPUS_FRAME) as u64);
      assert_eq!(pages[3].1, EOS);
      assert_eq!(
         pages[3].2,
         312 + ((PACKETS_PER_PAGE + 3) * OPUS_FRAME) as u64
      );
      for (index, page) in pages.iter().enumerate() {
         assert_eq!(page.3 as usize, index);
      }
   }

   /// `(offset, flags, granule, sequence, body)` per page, checking each CRC.
   fn split_pages(mut bytes: &[u8]) -> Vec<(usize, u8, u64, u32, Vec<u8>)> {
      let mut out = Vec::new();
      let mut offset = 0;
      while !bytes.is_empty() {
         assert_eq!(&bytes[..4], b"OggS");
         let segments = bytes[26] as usize;
         let body = bytes[27..27 + segments]
            .iter()
            .map(|&b| b as usize)
            .sum::<usize>();
         let len = 27 + segments + body;
         let mut zeroed = bytes[..len].to_vec();
         zeroed[22..26].fill(0);
         assert_eq!(
            u32::from_le_bytes(bytes[22..26].try_into().unwrap()),
            crc(&zeroed)
         );
         out.push((
            offset,
            bytes[5],
            u64::from_le_bytes(bytes[6..14].try_into().unwrap()),
            u32::from_le_bytes(bytes[18..22].try_into().unwrap()),
            bytes[27 + segments..len].to_vec(),
         ));
         offset += len;
         bytes = &bytes[len..];
      }
      out
   }

   #[test]
   fn opus_head_fields() {
      let head = opus_head(312, 48_000);
      assert_eq!(head.len(), 19);
      assert_eq!(head[8], 1);
      assert_eq!(head[9], 1);
      assert_eq!(u16::from_le_bytes([head[10], head[11]]), 312);
      assert_eq!(u32::from_le_bytes(head[12..16].try_into().unwrap()), 48_000);
   }

   #[test]
   fn wav_header() {
      let mut out = Vec::new();
      write_wav(&mut out, 48_000, &[0.0, 1.0, -1.0, 2.0]).unwrap();
      assert_eq!(out.len(), 44 + 8);
      assert_eq!(&out[..4], b"RIFF");
      assert_eq!(u32::from_le_bytes(out[4..8].try_into().unwrap()), 36 + 8);
      assert_eq!(i16::from_le_bytes([out[46], out[47]]), 32767);
      assert_eq!(i16::from_le_bytes([out[48], out[49]]), -32767);
      assert_eq!(i16::from_le_bytes([out[50], out[51]]), 32767);
   }

   #[test]
   fn waveform_bins_and_scaling() {
      // 2 s of silence then 2 s of a half-loud tone: 40 bins, the loud half
      // scaled up to 255.
      let mut samples = vec![0.0f32; 96_000];
      samples.extend((0..96_000).map(|i| if i % 2 == 0 { 0.5 } else { -0.5 }));
      let wave = waveform(&samples, 48_000);
      assert_eq!(wave.len(), 40);
      assert!(wave[..20].iter().all(|&v| v == 0));
      assert!(wave[20..].iter().all(|&v| v == 255));
      // Short recordings still get 32 bins.
      assert_eq!(waveform(&vec![0.1; 4800], 48_000).len(), 32);
      assert_eq!(waveform(&[], 48_000), Vec::<u8>::new());
      // Very long recordings cap at 256.
      assert_eq!(waveform(&vec![0.0; 48_000 * 60], 48_000).len(), 256);
   }
}
