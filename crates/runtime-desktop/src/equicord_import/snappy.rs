//! Snappy's raw format, which `LevelDB` blocks and Chromium's larger values are
//! packed in.

use super::bytes::Bytes;

/// `packed` unpacked, or `None` when it is damaged or would be larger than
/// `most`.
pub fn unpack(packed: &[u8], most: usize) -> Option<Vec<u8>> {
   let mut packed = Bytes::new(packed);
   let size = packed.size().filter(|size| *size <= most)?;
   // The size is only a claim until the bytes are there.
   let mut out = Vec::with_capacity(size.min(packed.rest().len().saturating_mul(8)));
   while !packed.is_empty() {
      let tag = usize::from(packed.byte()?);
      let (length, back) = match tag & 3 {
         0 => {
            let length = match tag >> 2 {
               short @ 0..60 => short,
               long => {
                  packed
                     .take(long - 59)?
                     .iter()
                     .rev()
                     .fold(0, |all, byte| all << 8 | usize::from(*byte))
               },
            } + 1;
            if length > size - out.len() {
               return None;
            }
            out.extend_from_slice(packed.take(length)?);
            continue;
         },
         1 => {
            let low = usize::from(packed.byte()?);
            ((tag >> 2 & 7) + 4, tag >> 5 << 8 | low)
         },
         2 => {
            (
               (tag >> 2) + 1,
               usize::from(u16::from_le_bytes(packed.array()?)),
            )
         },
         _ => {
            (
               (tag >> 2) + 1,
               usize::try_from(u32::from_le_bytes(packed.array()?)).ok()?,
            )
         },
      };
      if back == 0 || back > out.len() || length > size - out.len() {
         return None;
      }
      // A copy may run into what it writes itself, which repeats it.
      let from = out.len() - back;
      for at in from..from + length {
         out.push(out[at]);
      }
   }
   (out.len() == size).then_some(out)
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn unpacks_literals_and_copies() {
      // "abc", then six more of them copied from three back.
      assert_eq!(
         unpack(&[9, 2 << 2, b'a', b'b', b'c', 1 | 2 << 2, 3], 64).as_deref(),
         Some(&b"abcabcabc"[..])
      );
      // The same with a two-byte and a four-byte distance.
      assert_eq!(
         unpack(&[6, 0, b'x', 2 | 1 << 2, 1, 0, 3 | 2 << 2, 1, 0, 0, 0], 64).as_deref(),
         Some(&b"xxxxxx"[..])
      );
      // A literal with its length in a byte of its own.
      let mut long = vec![100, 60 << 2, 99];
      long.extend([7; 100]);
      assert_eq!(unpack(&long, 100), Some(vec![7; 100]));
   }

   #[test]
   fn refuses_what_does_not_add_up() {
      assert_eq!(unpack(&[], 64), None);
      assert_eq!(unpack(&[9, 2 << 2, b'a'], 64), None);
      // Back past the start, by nothing, over the size, and over the limit.
      assert_eq!(unpack(&[5, 0, b'a', 1, 2], 64), None);
      assert_eq!(unpack(&[5, 0, b'a', 1, 0], 64), None);
      assert_eq!(unpack(&[2, 0, b'a', 1, 1], 64), None);
      assert_eq!(unpack(&[3, 2 << 2, 1, 2, 3], 2), None);
      assert_eq!(unpack(&[4, 63 << 2, 0xFF, 0xFF, 0xFF, 0xFF], 64), None);
   }
}
