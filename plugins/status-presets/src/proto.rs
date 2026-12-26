//! The custom status in Discord's settings, which are a base64 protobuf.

/// The status part of the settings, the custom status in it, and that one's
/// fields.
const STATUS_GROUP: u64 = 11;
const CUSTOM_STATUS: u64 = 2;
const TEXT: u64 = 1;
const EMOJI_ID: u64 = 2;
const EMOJI_NAME: u64 = 3;
const EXPIRES_AT: u64 = 4;
const CREATED_AT: u64 = 5;
const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// A custom status, its emoji's id 0 for one that is no custom emoji.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Custom {
   pub text:       String,
   pub emoji_id:   u64,
   pub emoji_name: String,
}

/// One field of a protobuf message: its number, all of it, and its value.
struct Field<'a> {
   number: u64,
   whole:  &'a [u8],
   value:  &'a [u8],
}

fn varint(bytes: &[u8], at: &mut usize) -> Option<u64> {
   let mut value = 0u64;
   for shift in (0..64).step_by(7) {
      let byte = *bytes.get(*at)?;
      *at += 1;
      value |= u64::from(byte & 0x7F) << shift;
      if byte < 0x80 {
         return Some(value);
      }
   }
   None
}

/// The fields of `bytes`, none when it is cut short.
fn fields(bytes: &[u8]) -> Option<Vec<Field<'_>>> {
   let mut found = Vec::new();
   let mut at = 0;
   while at < bytes.len() {
      let start = at;
      let key = varint(bytes, &mut at)?;
      let len = match key & 7 {
         0 => {
            let mut end = at;
            varint(bytes, &mut end)?;
            end - at
         },
         1 => 8,
         2 => usize::try_from(varint(bytes, &mut at)?).ok()?,
         5 => 4,
         _ => return None,
      };
      let end = at.checked_add(len)?;
      found.push(Field {
         number: key >> 3,
         whole:  bytes.get(start..end)?,
         value:  bytes.get(at..end)?,
      });
      at = end;
   }
   Some(found)
}

fn push_varint(out: &mut Vec<u8>, mut value: u64) {
   while value >= 0x80 {
      out.push(value as u8 | 0x80);
      value >>= 7;
   }
   out.push(value as u8);
}

fn push_bytes(out: &mut Vec<u8>, number: u64, bytes: &[u8]) {
   push_varint(out, number << 3 | 2);
   push_varint(out, bytes.len() as u64);
   out.extend_from_slice(bytes);
}

fn push_fixed(out: &mut Vec<u8>, number: u64, value: u64) {
   push_varint(out, number << 3 | 1);
   out.extend_from_slice(&value.to_le_bytes());
}

/// `group` without its fields `number`.
fn without(group: &[u8], number: u64) -> Option<Vec<u8>> {
   Some(
      fields(group)?
         .iter()
         .filter(|field| field.number != number)
         .flat_map(|field| field.whole)
         .copied()
         .collect(),
   )
}

pub fn encode(bytes: &[u8]) -> String {
   let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
   for chunk in bytes.chunks(3) {
      let of = |at: usize| u32::from(chunk.get(at).copied().unwrap_or(0));
      let bits = of(0) << 16 | of(1) << 8 | of(2);
      for at in 0..4 {
         out.push(if at <= chunk.len() {
            char::from(TABLE[(bits >> (18 - at * 6) & 63) as usize])
         } else {
            '='
         });
      }
   }
   out
}

fn status_group(settings: &[u8]) -> Option<Vec<u8>> {
   Some(
      fields(settings)?
         .iter()
         .filter(|field| field.number == STATUS_GROUP)
         .flat_map(|field| field.value)
         .copied()
         .collect(),
   )
}

/// The custom status in `settings`, none without one. The outer `None` is for
/// settings that can't be read.
pub fn custom(settings: &[u8]) -> Option<Option<Custom>> {
   let group = status_group(settings)?;
   let mut custom = Custom::default();
   for part in fields(&group)?
      .iter()
      .filter(|field| field.number == CUSTOM_STATUS)
   {
      for field in fields(part.value)? {
         let text = || String::from_utf8(field.value.to_vec()).ok();
         match field.number {
            TEXT => custom.text = text()?,
            EMOJI_ID => custom.emoji_id = u64::from_le_bytes(field.value.try_into().ok()?),
            EMOJI_NAME => custom.emoji_name = text()?,
            _ => {},
         }
      }
   }
   Some((custom != Custom::default()).then_some(custom))
}

/// The settings that set `custom`, made at `now` and cleared at `expires`
/// unless that is 0: the status part of `settings` with nothing else changed.
/// An empty one takes the custom status away.
pub fn with_custom(settings: &[u8], custom: &Custom, expires: u64, now: u64) -> Option<Vec<u8>> {
   let mut group = without(&status_group(settings)?, CUSTOM_STATUS)?;
   if *custom != Custom::default() {
      push_bytes(&mut group, CUSTOM_STATUS, &message(custom, expires, now));
   }
   let mut out = Vec::with_capacity(group.len() + 4);
   push_bytes(&mut out, STATUS_GROUP, &group);
   Some(out)
}

fn message(custom: &Custom, expires: u64, now: u64) -> Vec<u8> {
   let mut status = Vec::new();
   if !custom.text.is_empty() {
      push_bytes(&mut status, TEXT, custom.text.as_bytes());
   }
   if custom.emoji_id != 0 {
      push_fixed(&mut status, EMOJI_ID, custom.emoji_id);
   }
   if !custom.emoji_name.is_empty() {
      push_bytes(&mut status, EMOJI_NAME, custom.emoji_name.as_bytes());
   }
   if expires != 0 {
      push_fixed(&mut status, EXPIRES_AT, expires);
   }
   push_fixed(&mut status, CREATED_AT, now);
   status
}
