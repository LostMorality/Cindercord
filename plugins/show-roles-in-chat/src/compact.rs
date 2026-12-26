//! Whether messages show compact, out of the account's settings protobuf.

/// `text_and_images` in `PreloadedUserSettings`.
const SECTION: u64 = 6;
/// `message_display_compact` in it.
const SWITCH: u64 = 17;

/// The switch in `proto`, which is `None` where it holds none.
pub fn read(proto: &[u8]) -> Option<bool> {
   let wrapped = nested(nested(proto, SECTION)?, SWITCH)?;
   Some(matches!(field(&mut &*wrapped), Some((1, Held::Number(on))) if on != 0))
}

enum Held<'a> {
   Number(u64),
   Bytes(&'a [u8]),
   Skipped,
}

/// The last message `number` holds, as readers keep it.
fn nested(mut proto: &[u8], number: u64) -> Option<&[u8]> {
   let mut found = None;
   while let Some((at, held)) = field(&mut proto) {
      if let Held::Bytes(bytes) = held
         && at == number
      {
         found = Some(bytes);
      }
   }
   found
}

fn field<'a>(proto: &mut &'a [u8]) -> Option<(u64, Held<'a>)> {
   let key = varint(proto)?;
   let mut take = |count: usize| {
      let (taken, rest) = proto.split_at_checked(count)?;
      *proto = rest;
      Some(taken)
   };
   let held = match key & 7 {
      1 => take(8).map(|_| Held::Skipped)?,
      5 => take(4).map(|_| Held::Skipped)?,
      0 => Held::Number(varint(proto)?),
      2 => {
         let count = usize::try_from(varint(proto)?).ok()?;
         let (bytes, rest) = proto.split_at_checked(count)?;
         *proto = rest;
         Held::Bytes(bytes)
      },
      _ => return None,
   };
   Some((key >> 3, held))
}

fn varint(proto: &mut &[u8]) -> Option<u64> {
   let mut value = 0;
   for shift in (0..64).step_by(7) {
      let (&byte, rest) = proto.split_first()?;
      *proto = rest;
      value |= u64::from(byte & 0x7F) << shift;
      if byte < 0x80 {
         return Some(value);
      }
   }
   None
}
