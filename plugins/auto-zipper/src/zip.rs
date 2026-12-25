//! A ZIP archive written front to back, so a large file never has to be in
//! memory whole.

use miniz_oxide::{
   MZError,
   MZFlush,
   MZStatus,
   deflate::{
      core::{
         CompressorOxide,
         create_comp_flags_from_zip_params,
      },
      stream::deflate,
   },
};

const LOCAL: u32 = 0x0403_4b50;
const DESCRIPTOR: u32 = 0x0807_4b50;
const CENTRAL: u32 = 0x0201_4b50;
const END: u32 = 0x0605_4b50;
/// Deflate, in version 2.0 of the format.
const VERSION: u16 = 20;
const DEFLATE: u16 = 8;
const LEVEL: i32 = 6;
/// The sizes follow the data.
const SIZES_LATER: u16 = 1 << 3;
const UTF8_NAME: u16 = 1 << 11;
const TOO_LARGE: &str = "too large for a zip";

struct Entry {
   name:   String,
   crc:    u32,
   packed: u32,
   size:   u32,
   at:     u32,
}

struct Open {
   name:   String,
   at:     u64,
   crc:    u32,
   packed: u64,
   size:   u64,
   press:  Box<CompressorOxide>,
}

pub struct Zip {
   /// When the archive was made, as DOS writes it.
   stamp:   u32,
   out:     Vec<u8>,
   /// How much of the archive [`Self::take`] gave out.
   given:   u64,
   open:    Option<Open>,
   entries: Vec<Entry>,
}

fn small(size: u64) -> Result<u32, String> {
   u32::try_from(size)
      .ok()
      .filter(|size| *size != u32::MAX)
      .ok_or_else(|| TOO_LARGE.to_owned())
}

const TABLE: [u32; 256] = {
   let mut table = [0; 256];
   let mut index = 0;
   while index < 256 {
      let mut crc = index as u32;
      let mut bit = 0;
      while bit < 8 {
         crc = if crc & 1 == 1 {
            crc >> 1 ^ 0xedb8_8320
         } else {
            crc >> 1
         };
         bit += 1;
      }
      table[index] = crc;
      index += 1;
   }
   table
};

fn crc32(crc: u32, bytes: &[u8]) -> u32 {
   !bytes.iter().fold(!crc, |crc, byte| {
      crc >> 8 ^ TABLE[(crc as u8 ^ byte) as usize]
   })
}

fn flags(name: &str) -> u16 {
   SIZES_LATER | if name.is_ascii() { 0 } else { UTF8_NAME }
}

/// The local time `seconds` after 1970 as DOS writes it, whose years go from
/// 1980 to 2099.
pub fn stamp(seconds: i64) -> Option<u32> {
   let (days, rest) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
   // Years begin in March here, so a leap day is the last one.
   let days = days + 719_468;
   let era = days.div_euclid(146_097);
   let day = days.rem_euclid(146_097);
   let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
   let day = day - (365 * year + year / 4 - year / 100);
   let month = (5 * day + 2) / 153;
   let date = day - (153 * month + 2) / 5 + 1;
   let month = if month < 10 { month + 3 } else { month - 9 };
   let year = era * 400 + year + i64::from(month <= 2) - 1980;
   if !(0..120).contains(&year) {
      return None;
   }
   let (hours, minutes, seconds) = (rest / 3600, rest / 60 % 60, rest % 60);
   u32::try_from(
      year << 25 | month << 21 | date << 16 | hours << 11 | minutes << 5 | seconds >> 1,
   )
   .ok()
}

impl Zip {
   pub const fn new(stamp: u32) -> Self {
      Self {
         stamp,
         out: Vec::new(),
         given: 0,
         open: None,
         entries: Vec::new(),
      }
   }

   fn u16(&mut self, value: u16) {
      self.out.extend(value.to_le_bytes());
   }

   fn u32(&mut self, value: u32) {
      self.out.extend(value.to_le_bytes());
   }

   const fn at(&self) -> u64 {
      self.given + self.out.len() as u64
   }

   /// Starts file `name`, whose path is split by `/`.
   pub fn begin(&mut self, name: &str) -> Result<(), String> {
      let length = u16::try_from(name.len()).map_err(|_| "its name is too long".to_owned())?;
      if self.entries.len() >= usize::from(u16::MAX) - 1 {
         return Err(TOO_LARGE.to_owned());
      }
      let at = self.at();
      self.u32(LOCAL);
      self.u16(VERSION);
      self.u16(flags(name));
      self.u16(DEFLATE);
      self.u32(self.stamp);
      for _ in 0..3 {
         self.u32(0);
      }
      self.u16(length);
      self.u16(0);
      self.out.extend(name.as_bytes());
      let raw = create_comp_flags_from_zip_params(LEVEL, -15, 0);
      self.open = Some(Open {
         name: name.to_owned(),
         at,
         crc: 0,
         packed: 0,
         size: 0,
         press: Box::new(CompressorOxide::new(raw)),
      });
      Ok(())
   }

   fn press(&mut self, mut chunk: &[u8], flush: MZFlush) -> Result<(), String> {
      let open = self.open.as_mut().ok_or("no file is open")?;
      open.crc = crc32(open.crc, chunk);
      open.size += chunk.len() as u64;
      let mut room = vec![0; 1 << 16];
      loop {
         let done = deflate(&mut open.press, chunk, &mut room, flush);
         open.packed += done.bytes_written as u64;
         self.out.extend(&room[..done.bytes_written]);
         chunk = &chunk[done.bytes_consumed..];
         match done.status {
            Ok(MZStatus::StreamEnd) => return Ok(()),
            Ok(_) if chunk.is_empty() && flush != MZFlush::Finish => return Ok(()),
            Ok(_) => {},
            // Nothing in, nothing out: all of it is in the compressor.
            Err(MZError::Buf) if chunk.is_empty() && flush != MZFlush::Finish => return Ok(()),
            Err(err) => return Err(format!("compressing: {err:?}")),
         }
      }
   }

   pub fn push(&mut self, chunk: &[u8]) -> Result<(), String> {
      self.press(chunk, MZFlush::None)
   }

   pub fn end(&mut self) -> Result<(), String> {
      self.press(&[], MZFlush::Finish)?;
      let open = self.open.take().ok_or("no file is open")?;
      let entry = Entry {
         name:   open.name,
         crc:    open.crc,
         packed: small(open.packed)?,
         size:   small(open.size)?,
         at:     small(open.at)?,
      };
      self.u32(DESCRIPTOR);
      self.u32(entry.crc);
      self.u32(entry.packed);
      self.u32(entry.size);
      self.entries.push(entry);
      Ok(())
   }

   pub fn finish(&mut self) -> Result<(), String> {
      let start = small(self.at())?;
      let entries = std::mem::take(&mut self.entries);
      for entry in &entries {
         self.u32(CENTRAL);
         self.u16(VERSION);
         self.u16(VERSION);
         self.u16(flags(&entry.name));
         self.u16(DEFLATE);
         self.u32(self.stamp);
         self.u32(entry.crc);
         self.u32(entry.packed);
         self.u32(entry.size);
         self.u16(u16::try_from(entry.name.len()).map_err(|_| TOO_LARGE.to_owned())?);
         // No extra field or comment, on disk 0, without attributes.
         for _ in 0..4 {
            self.u16(0);
         }
         self.u32(0);
         self.u32(entry.at);
         self.out.extend(entry.name.as_bytes());
      }
      let length = small(self.at() - u64::from(start))?;
      let count = u16::try_from(entries.len()).map_err(|_| TOO_LARGE.to_owned())?;
      self.u32(END);
      self.u32(0);
      self.u16(count);
      self.u16(count);
      self.u32(length);
      self.u32(start);
      self.u16(0);
      Ok(())
   }

   /// The archive's bytes since the last call.
   pub fn take(&mut self) -> Vec<u8> {
      self.given += self.out.len() as u64;
      std::mem::take(&mut self.out)
   }
}
