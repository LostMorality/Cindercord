//! A ZIP archive of files stored as they are, as the original's level 0 makes.

const LOCAL: u32 = 0x0403_4B50;
const CENTRAL: u32 = 0x0201_4B50;
const END: u32 = 0x0605_4B50;
const VERSION: u16 = 20;
const UTF8_NAME: u16 = 1 << 11;

const TABLE: [u32; 256] = {
   let mut table = [0; 256];
   let mut index = 0;
   while index < 256 {
      let mut crc = index as u32;
      let mut bit = 0;
      while bit < 8 {
         crc = if crc & 1 == 1 {
            crc >> 1 ^ 0xEDB8_8320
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

fn crc32(bytes: &[u8]) -> u32 {
   !bytes.iter().fold(!0, |crc: u32, byte| {
      crc >> 8 ^ TABLE[((crc ^ u32::from(*byte)) & 0xFF) as usize]
   })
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
   u32::try_from(year << 25 | month << 21 | date << 16 | hours << 11 | minutes << 5 | seconds >> 1)
      .ok()
}

fn put16(out: &mut Vec<u8>, value: u16) {
   out.extend(value.to_le_bytes());
}

fn put32(out: &mut Vec<u8>, value: u32) {
   out.extend(value.to_le_bytes());
}

/// What a file's local and central headers share, from the version needed to
/// the length of the extra field.
fn shared(name: &str, stamp: u32, bytes: &[u8]) -> Option<Vec<u8>> {
   let size = u32::try_from(bytes.len()).ok()?;
   let mut out = Vec::with_capacity(26);
   put16(&mut out, VERSION);
   put16(&mut out, if name.is_ascii() { 0 } else { UTF8_NAME });
   put16(&mut out, 0);
   put32(&mut out, stamp);
   put32(&mut out, crc32(bytes));
   put32(&mut out, size);
   put32(&mut out, size);
   put16(&mut out, u16::try_from(name.len()).ok()?);
   put16(&mut out, 0);
   Some(out)
}

/// The archive of `files`, by name, `None` when it passes what the format
/// holds. `stamp` is when they were made, as [`stamp`] writes it.
pub fn pack(files: Vec<(String, Vec<u8>)>, stamp: u32) -> Option<Vec<u8>> {
   let count = u16::try_from(files.len()).ok()?;
   let size = files
      .iter()
      .map(|(name, bytes)| bytes.len() + 2 * name.len() + 76);
   let mut out = Vec::with_capacity(size.sum::<usize>() + 22);
   let mut central = Vec::new();
   for (name, bytes) in files {
      let at = u32::try_from(out.len()).ok()?;
      let shared = shared(&name, stamp, &bytes)?;
      put32(&mut out, LOCAL);
      out.extend(&shared);
      out.extend(name.as_bytes());
      out.extend(bytes);
      put32(&mut central, CENTRAL);
      put16(&mut central, VERSION);
      central.extend(shared);
      // No comment, first disk, no attributes.
      central.extend([0; 10]);
      put32(&mut central, at);
      central.extend(name.as_bytes());
   }
   let start = u32::try_from(out.len()).ok()?;
   let length = u32::try_from(central.len()).ok()?;
   out.extend(central);
   put32(&mut out, END);
   put32(&mut out, 0);
   put16(&mut out, count);
   put16(&mut out, count);
   put32(&mut out, length);
   put32(&mut out, start);
   put16(&mut out, 0);
   Some(out)
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn checksums_match_the_standard() {
      assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
   }

   #[test]
   fn the_end_record_points_at_the_central_directory() {
      let files = vec![
         ("a.txt".to_owned(), b"one".to_vec()),
         ("\u{e9}.txt".to_owned(), b"three".to_vec()),
      ];
      let zip = pack(files, 0).expect("it fits");
      let end = zip.len() - 22;
      let word = |at: usize| u32::from_le_bytes(zip[at..at + 4].try_into().expect("four bytes"));
      assert_eq!(word(end), END);
      let (length, start) = (word(end + 12) as usize, word(end + 16) as usize);
      assert_eq!(start + length, end);
      assert_eq!(word(start), CENTRAL);
      assert_eq!(word(start + 42), 0);
      let second = start + 46 + 5;
      assert_eq!(word(second), CENTRAL);
      assert_eq!(word(word(second + 42) as usize), LOCAL);
   }
}
