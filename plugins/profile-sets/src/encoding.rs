//! Base64 and the few protobuf fields Discord keeps the custom status in.

const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// The status group of Discord's settings, and the custom status inside it.
const STATUS_GROUP: u64 = 11;
const CUSTOM_STATUS: u64 = 2;

pub fn encode(bytes: &[u8]) -> String {
   let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
   for chunk in bytes.chunks(3) {
      let group = (u32::from(chunk[0]) << 16)
         | (u32::from(chunk.get(1).copied().unwrap_or(0)) << 8)
         | u32::from(chunk.get(2).copied().unwrap_or(0));
      for at in 0..4 {
         if at <= chunk.len() {
            let index = (group >> (18 - at * 6)) & 63;
            out.push(char::from(TABLE[index as usize]));
         } else {
            out.push('=');
         }
      }
   }
   out
}

pub fn decode(text: &str) -> Option<Vec<u8>> {
   let mut out = Vec::with_capacity(text.len() * 3 / 4);
   let (mut bits, mut count) = (0u32, 0u32);
   for byte in text.bytes() {
      let value = match byte {
         b'A'..=b'Z' => byte - b'A',
         b'a'..=b'z' => byte - b'a' + 26,
         b'0'..=b'9' => byte - b'0' + 52,
         b'+' | b'-' => 62,
         b'/' | b'_' => 63,
         b'=' | b'\n' | b'\r' => continue,
         _ => return None,
      };
      bits = (bits << 6) | u32::from(value);
      count += 6;
      if count >= 8 {
         count -= 8;
         out.push((bits >> count) as u8);
         bits &= (1 << count) - 1;
      }
   }
   Some(out)
}

/// A custom status, with Discord's zero and empty defaults for what it lacks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
   pub text:       String,
   pub emoji_id:   u64,
   pub emoji_name: String,
   pub expires:    u64,
}

/// One field of a protobuf message: its number, its whole encoding and its
/// value's bytes.
struct Field<'a> {
   number: u64,
   whole:  &'a [u8],
   bytes:  &'a [u8],
}

fn varint(bytes: &[u8], at: &mut usize) -> Option<u64> {
   let mut value = 0u64;
   for shift in (0..64).step_by(7) {
      let byte = *bytes.get(*at)?;
      *at += 1;
      value |= u64::from(byte & 0x7f) << shift;
      if byte & 0x80 == 0 {
         return Some(value);
      }
   }
   None
}

fn fields(bytes: &[u8]) -> Option<Vec<Field<'_>>> {
   let mut found = Vec::new();
   let mut at = 0;
   while at < bytes.len() {
      let start = at;
      let key = varint(bytes, &mut at)?;
      let from = match key & 7 {
         0 => {
            let from = at;
            varint(bytes, &mut at)?;
            from
         },
         1 => {
            at = at.checked_add(8)?;
            at - 8
         },
         2 => {
            let len = usize::try_from(varint(bytes, &mut at)?).ok()?;
            let from = at;
            at = at.checked_add(len)?;
            from
         },
         5 => {
            at = at.checked_add(4)?;
            at - 4
         },
         _ => return None,
      };
      found.push(Field {
         number: key >> 3,
         whole:  bytes.get(start..at)?,
         bytes:  bytes.get(from..at)?,
      });
   }
   Some(found)
}

fn push_varint(out: &mut Vec<u8>, mut value: u64) {
   while value >= 0x80 {
      out.push((value & 0x7f) as u8 | 0x80);
      value >>= 7;
   }
   out.push(value as u8);
}

fn push_bytes(out: &mut Vec<u8>, number: u64, bytes: &[u8]) {
   push_varint(out, (number << 3) | 2);
   push_varint(out, bytes.len() as u64);
   out.extend_from_slice(bytes);
}

fn push_fixed(out: &mut Vec<u8>, number: u64, value: u64) {
   push_varint(out, (number << 3) | 1);
   out.extend_from_slice(&value.to_le_bytes());
}

/// The status group's fields, joined when the message repeats it.
fn status_group(settings: &[u8]) -> Option<Vec<u8>> {
   Some(
      fields(settings)?
         .into_iter()
         .filter(|field| field.number == STATUS_GROUP)
         .flat_map(|field| field.bytes.iter().copied())
         .collect(),
   )
}

fn text(field: &Field<'_>) -> Option<String> {
   String::from_utf8(field.bytes.to_vec()).ok()
}

fn fixed(field: &Field<'_>) -> Option<u64> {
   Some(u64::from_le_bytes(field.bytes.try_into().ok()?))
}

/// The custom status in Discord's settings message.
pub fn read_status(settings: &[u8]) -> Option<Status> {
   let group = status_group(settings)?;
   let mut status = Status::default();
   for custom in fields(&group)? {
      if custom.number != CUSTOM_STATUS {
         continue;
      }
      for field in fields(custom.bytes)? {
         match field.number {
            1 => status.text = text(&field)?,
            2 => status.emoji_id = fixed(&field)?,
            3 => status.emoji_name = text(&field)?,
            4 => status.expires = fixed(&field)?,
            _ => {},
         }
      }
   }
   Some(status)
}

/// The settings message that sets `status`: the status group as it is in
/// `settings`, with only its custom status replaced.
pub fn with_status(settings: &[u8], status: &Status, now: u64) -> Option<Vec<u8>> {
   let group = status_group(settings)?;
   let mut custom = Vec::new();
   if !status.text.is_empty() {
      push_bytes(&mut custom, 1, status.text.as_bytes());
   }
   if status.emoji_id != 0 {
      push_fixed(&mut custom, 2, status.emoji_id);
   }
   if !status.emoji_name.is_empty() {
      push_bytes(&mut custom, 3, status.emoji_name.as_bytes());
   }
   // One that already ran out would never show.
   if status.expires > now {
      push_fixed(&mut custom, 4, status.expires);
   }
   // Discord fails to save the status when this is missing.
   push_fixed(&mut custom, 5, now);

   let mut kept = Vec::with_capacity(group.len() + custom.len());
   for field in fields(&group)? {
      if field.number != CUSTOM_STATUS {
         kept.extend_from_slice(field.whole);
      }
   }
   push_bytes(&mut kept, CUSTOM_STATUS, &custom);
   let mut out = Vec::with_capacity(kept.len() + 4);
   push_bytes(&mut out, STATUS_GROUP, &kept);
   Some(out)
}

#[cfg(test)]
mod tests {
   use super::{
      Status,
      decode,
      encode,
      push_bytes,
      push_fixed,
      read_status,
      with_status,
   };

   const NOW: u64 = 1_800_000_000_000;

   fn busy(expires: u64) -> Status {
      Status {
         text: "at work".to_owned(),
         emoji_id: 42,
         emoji_name: "fox".to_owned(),
         expires,
      }
   }

   /// Settings with a theme group to leave out and an online status to keep.
   fn settings() -> Vec<u8> {
      let mut online = Vec::new();
      push_bytes(&mut online, 1, b"idle");
      let mut group = Vec::new();
      push_bytes(&mut group, 1, &online);
      push_bytes(&mut group, 2, b"\x0a\x03old");
      let mut out = Vec::new();
      push_bytes(&mut out, 4, b"theme");
      push_bytes(&mut out, 11, &group);
      out
   }

   #[test]
   fn base64_goes_both_ways() {
      for text in ["", "a", "ab", "abc", "abcd"] {
         assert_eq!(
            decode(&encode(text.as_bytes())).as_deref(),
            Some(text.as_bytes())
         );
      }
      assert_eq!(encode(b"ab"), "YWI=");
      assert_eq!(decode("YWI!"), None);
   }

   #[test]
   fn replaces_only_the_custom_status() {
      let set = with_status(&settings(), &busy(NOW + 1), NOW).expect("the settings are whole");
      let mut custom = Vec::new();
      push_bytes(&mut custom, 1, b"at work");
      push_fixed(&mut custom, 2, 42);
      push_bytes(&mut custom, 3, b"fox");
      push_fixed(&mut custom, 4, NOW + 1);
      push_fixed(&mut custom, 5, NOW);
      let mut online = Vec::new();
      push_bytes(&mut online, 1, b"idle");
      let mut group = Vec::new();
      push_bytes(&mut group, 1, &online);
      push_bytes(&mut group, 2, &custom);
      let mut want = Vec::new();
      push_bytes(&mut want, 11, &group);
      assert_eq!(set, want);
   }

   #[test]
   fn drops_an_expiry_that_passed() {
      let set = with_status(&settings(), &busy(NOW - 1), NOW).expect("the settings are whole");
      let status = read_status(&set).expect("the message is whole");
      assert_eq!((status.text.as_str(), status.expires), ("at work", 0));
   }

   #[test]
   fn refuses_settings_cut_short() {
      let settings = settings();
      let cut = &settings[..settings.len() - 1];
      assert!(read_status(cut).is_none());
      assert!(with_status(cut, &busy(0), NOW).is_none());
   }
}
