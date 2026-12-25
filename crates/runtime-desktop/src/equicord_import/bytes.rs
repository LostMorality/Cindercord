//! A reader over bytes nobody vouches for: every read answers `None` past the
//! end.

pub struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
   pub const fn new(bytes: &'a [u8]) -> Self {
      Self(bytes)
   }

   pub const fn rest(&self) -> &'a [u8] {
      self.0
   }

   pub const fn is_empty(&self) -> bool {
      self.0.is_empty()
   }

   pub const fn peek(&self) -> Option<u8> {
      match self.0 {
         [first, ..] => Some(*first),
         [] => None,
      }
   }

   pub fn byte(&mut self) -> Option<u8> {
      let (first, rest) = self.0.split_first()?;
      self.0 = rest;
      Some(*first)
   }

   pub fn take(&mut self, count: usize) -> Option<&'a [u8]> {
      let (taken, rest) = self.0.split_at_checked(count)?;
      self.0 = rest;
      Some(taken)
   }

   pub fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
      self.take(N)?.try_into().ok()
   }

   /// Seven bits a byte, the lowest first.
   pub fn varint(&mut self) -> Option<u64> {
      let mut value = 0u64;
      for shift in (0..64).step_by(7) {
         let byte = self.byte()?;
         value |= u64::from(byte & 0x7F) << shift;
         if byte & 0x80 == 0 {
            return Some(value);
         }
      }
      None
   }

   /// A length, as many bytes as could follow at most.
   pub fn size(&mut self) -> Option<usize> {
      usize::try_from(self.varint()?).ok()
   }

   /// Bytes behind their length.
   pub fn sized(&mut self) -> Option<&'a [u8]> {
      let size = self.size()?;
      self.take(size)
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn reads_stop_at_the_end() {
      let mut bytes = Bytes::new(&[0x96, 0x01, 2, 7, 8, 9]);
      assert_eq!(bytes.varint(), Some(150));
      assert_eq!(bytes.sized(), Some(&[7, 8][..]));
      assert_eq!(bytes.take(2), None);
      assert_eq!(bytes.byte(), Some(9));
      assert_eq!(bytes.byte(), None);
      assert_eq!(Bytes::new(&[0xFF; 11]).varint(), None);
      assert_eq!(Bytes::new(&[0xFF]).varint(), None);
   }
}
