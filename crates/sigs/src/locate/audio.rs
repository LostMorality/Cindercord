//! What the `audio` surface (B12) plays and records with.
//!
//! - [`sound_table`]: Discord embeds its UI sounds (`sounds/<name>.mp3`) as a
//!   table of `(name ptr, name len, data ptr, data len)` entries in data,
//!   sorted by name. The surface plays them from there by name.
//! - [`opus`]: libopus, which Discord links for voice messages. Its Rust
//!   wrapper builds an encoder in the function that formats `opus encoder:
//!   {err}`, through a short constructor that calls `opus_encoder_create` and,
//!   when that reports an error, `opus_encoder_destroy`; it sets the bitrate
//!   through `opus_encoder_ctl(OPUS_SET_BITRATE)`. The function that formats
//!   `opus encode: {err}` encodes through a wrapper around `opus_encode_float`,
//!   the one entry point that hands `opus_encode_native` a 24-bit `lsb_depth`.

use serde::{
   Deserialize,
   Serialize,
};

use crate::{
   Found,
   index::{
      Func,
      Index,
   },
};

/// Discord's embedded sound files.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoundTable {
   /// The first entry's address.
   pub start: usize,
   /// How many `sounds/` entries follow it.
   pub count: usize,
}

/// One table entry: the name's and the data's `(ptr, len)`.
pub const ENTRY: usize = 32;
/// Every name starts with this.
pub const PREFIX: &[u8] = b"sounds/";
/// A sound every build plays for a new message, which anchors the table.
const ANCHOR: &[u8] = b"sounds/message1.mp3";
/// The longest name and file the walk accepts.
const LONGEST_NAME: usize = 128;
const LARGEST_FILE: usize = 16 << 20;
/// Fewer entries than this means the anchor sat in some other table.
const FEWEST_SOUNDS: usize = 8;

/// A sound's name and file bytes, as `(ptr, len)` pairs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
   pub name:     usize,
   pub name_len: usize,
   pub data:     usize,
   pub data_len: usize,
}

/// The `sounds/` entry at `at`, or `None` when the words there are not one.
#[must_use]
pub fn entry(ix: &Index<'_>, at: usize) -> Option<Entry> {
   let word = |offset: usize| ix.image.read_usize(at + offset);
   let found = Entry {
      name:     word(0)?,
      name_len: word(8)?,
      data:     word(16)?,
      data_len: word(24)?,
   };
   if !(PREFIX.len() + 1..=LONGEST_NAME).contains(&found.name_len)
      || !(1..=LARGEST_FILE).contains(&found.data_len)
   {
      return None;
   }
   let name = ix.image.read(found.name, found.name_len)?;
   if !name.starts_with(PREFIX) || std::str::from_utf8(name).is_err() {
      return None;
   }
   ix.image.read(found.data, found.data_len)?;
   Some(found)
}

/// The table of Discord's embedded sounds.
pub fn sound_table(ix: &Index<'_>) -> Found<SoundTable> {
   if ix.image.pointer_width != 8 {
      return Err("the sound table is read on 64-bit builds only".to_owned());
   }
   let names = ix.text(ANCHOR);
   if names.is_empty() {
      return Err(format!(
         "no {:?} in the binary",
         String::from_utf8_lossy(ANCHOR)
      ));
   }
   let mut slots = Vec::new();
   for &name in &names {
      for slot in ix.image.pointers_to(name) {
         if entry(ix, slot)
            .is_some_and(|found| found.name == name && found.name_len == ANCHOR.len())
            && !slots.contains(&slot)
         {
            slots.push(slot);
         }
      }
   }
   let slot = match slots[..] {
      [slot] => slot,
      [] => {
         return Err(format!(
            "{} sound names, none in a sound table",
            names.len()
         ));
      },
      _ => {
         return Err(format!(
            "{} sound tables hold {:?}",
            slots.len(),
            String::from_utf8_lossy(ANCHOR)
         ));
      },
   };
   let mut start = slot;
   while let Some(before) = start.checked_sub(ENTRY)
      && entry(ix, before).is_some()
   {
      start = before;
   }
   let mut count = 0;
   while entry(ix, start + count * ENTRY).is_some() {
      count += 1;
   }
   if count < FEWEST_SOUNDS {
      return Err(format!(
         "the sound table at {start:#x} holds only {count} sounds"
      ));
   }
   Ok(SoundTable { start, count })
}

/// libopus's encoder entry points.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Opus {
   /// `opus_encoder_create(Fs, channels, application, *error) -> *OpusEncoder`.
   pub create:       usize,
   /// `opus_encoder_destroy(st)`.
   pub destroy:      usize,
   /// `opus_encoder_ctl(st, request, ...) -> int`.
   pub ctl:          usize,
   /// `opus_encode_float(st, pcm, frame_size, data, max_data_bytes) -> int`.
   pub encode_float: usize,
}

/// The sample rates `opus_encoder_create` accepts, which it compares its first
/// argument with before anything else, as little-endian `imm32`s.
const RATES: [u32; 5] = [48_000, 24_000, 16_000, 12_000, 8_000];
/// `OPUS_APPLICATION_*` bounds the encoder checks and the decoder never names.
const APPLICATIONS: [u32; 2] = [0x7FF, 0x806];
/// `mov edx, OPUS_SET_BITRATE_REQUEST` (4002).
const SET_BITRATE: [u8; 5] = [0xBA, 0xA2, 0x0F, 0x00, 0x00];
/// `mov dword [rsp+28h], 24`: `opus_encode_float`'s `lsb_depth` argument to
/// `opus_encode_native` (`opus_encode` passes 16).
const LSB_DEPTH_24: [u8; 8] = [0xC7, 0x44, 0x24, 0x28, 0x18, 0x00, 0x00, 0x00];
/// How far into `opus_encoder_create` the argument checks reach.
const CREATE_CHECKS: usize = 0x90;
/// The wrappers and API functions are all short.
const SHORT: usize = 0x200;

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
   memchr::memmem::find(haystack, needle).is_some()
}

/// Whether `head`, the opening bytes of a function, checks every Opus sample
/// rate and the encoder's application range.
#[must_use]
pub fn checks_encoder_args(head: &[u8]) -> bool {
   RATES
      .iter()
      .chain(&APPLICATIONS)
      .all(|value| contains(head, &value.to_le_bytes()))
}

fn bytes<'ix>(ix: &'ix Index<'_>, func: &Func<'_>) -> &'ix [u8] {
   ix.image.read(func.start, func.size()).unwrap_or_default()
}

fn distinct(mut calls: Vec<usize>) -> Vec<usize> {
   calls.sort_unstable();
   calls.dedup();
   calls
}

/// Whether `addr` is a short function or a lone `jmp rel32` thunk, which
/// `opus_encoder_destroy` (a tail call to `free`) compiles to.
fn is_thunk(ix: &Index<'_>, addr: usize) -> bool {
   match ix.function(addr) {
      Some(func) if func.start == addr => func.size() <= 0x20,
      _ => ix.image.read(addr, 1) == Some(&[0xE9]),
   }
}

/// libopus's encoder functions, found from its Rust wrapper's error messages.
pub fn opus(ix: &Index<'_>) -> Found<Opus> {
   #[cfg(desktop_locators)]
   if !matches!(ix.isa, crate::index::Isa::X86_64 { .. }) {
      return Err("libopus is located on x86-64 only".to_owned());
   }
   let new = ix.literal(b"opus encoder: ").one("opus encoder message")?;
   let mut creates = Vec::new();
   let mut ctls = Vec::new();
   for callee in distinct(new.calls()) {
      let Ok(wrapper) = ix.func(callee) else {
         continue;
      };
      if wrapper.size() > SHORT {
         continue;
      }
      let calls = distinct(wrapper.calls());
      if let [first, second] = calls[..] {
         for (create, destroy) in [(first, second), (second, first)] {
            let head = ix
               .func(create)
               .ok()
               .and_then(|func| ix.image.read(func.start, func.size().min(CREATE_CHECKS)));
            if head.is_some_and(checks_encoder_args)
               && is_thunk(ix, destroy)
               && !creates.contains(&(create, destroy))
            {
               creates.push((create, destroy));
            }
         }
      }
      if let [ctl] = calls[..]
         && contains(bytes(ix, &wrapper), &SET_BITRATE)
         && !ctls.contains(&ctl)
      {
         ctls.push(ctl);
      }
   }
   let [(create, destroy)] = creates[..] else {
      return Err(format!(
         "{new:?} reaches {} opus_encoder_create candidates",
         creates.len()
      ));
   };
   let [ctl] = ctls[..] else {
      return Err(format!(
         "{new:?} reaches {} opus_encoder_ctl candidates",
         ctls.len()
      ));
   };
   let encode = ix.literal(b"opus encode: ").one("opus encode message")?;
   let mut floats = Vec::new();
   for callee in distinct(encode.calls()) {
      let Ok(wrapper) = ix.func(callee) else {
         continue;
      };
      if wrapper.size() > SHORT {
         continue;
      }
      for inner in distinct(wrapper.calls()) {
         if let Ok(func) = ix.func(inner)
            && func.size() <= SHORT
            && contains(bytes(ix, &func), &LSB_DEPTH_24)
            && !floats.contains(&inner)
         {
            floats.push(inner);
         }
      }
   }
   let [encode_float] = floats[..] else {
      return Err(format!(
         "{encode:?} reaches {} opus_encode_float candidates",
         floats.len()
      ));
   };
   Ok(Opus {
      create,
      destroy,
      ctl,
      encode_float,
   })
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   let table = sound_table(ix)?;
   let opus = opus(ix)?;
   Ok(format!(
      "{} sounds @ {:#x}; opus create {:#x}, destroy {:#x}, ctl {:#x}, encode_float {:#x}",
      table.count, table.start, opus.create, opus.destroy, opus.ctl, opus.encode_float
   ))
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn encoder_argument_checks() {
      // The opening of opus_encoder_create in Discord 2.0.100825.
      let head = [
         0x81, 0xF9, 0x80, 0xBB, 0x00, 0x00, 0x74, 0x24, 0x81, 0xF9, 0xC0, 0x5D, 0x00, 0x00, 0x74,
         0x1C, 0x81, 0xF9, 0x80, 0x3E, 0x00, 0x00, 0x74, 0x14, 0x81, 0xF9, 0xE0, 0x2E, 0x00, 0x00,
         0x74, 0x0C, 0x81, 0xF9, 0x40, 0x1F, 0x00, 0x00, 0x0F, 0x85, 0x87, 0x00, 0x00, 0x00, 0x8D,
         0x42, 0xFF, 0x83, 0xF8, 0x01, 0x77, 0x7F, 0x81, 0xFD, 0x02, 0x08, 0x00, 0x00, 0x74, 0x77,
         0x81, 0xFD, 0xFF, 0x07, 0x00, 0x00, 0x7E, 0x6F, 0x81, 0xFD, 0x06, 0x08, 0x00, 0x00,
      ];
      assert!(checks_encoder_args(&head));
      // opus_decoder_create checks the rates but takes no application.
      assert!(!checks_encoder_args(&head[..44]));
      assert!(!checks_encoder_args(&[]));
   }

   #[test]
   fn lsb_depth_pattern_is_the_stack_argument() {
      // mov dword ptr [rsp+28h], 18h
      assert_eq!(LSB_DEPTH_24, [0xC7, 0x44, 0x24, 0x28, 0x18, 0, 0, 0]);
      assert!(contains(
         &[0x90, 0xC7, 0x44, 0x24, 0x28, 0x18, 0, 0, 0, 0xC3],
         &LSB_DEPTH_24
      ));
      assert!(!contains(
         &[0xC7, 0x44, 0x24, 0x28, 0x10, 0, 0, 0],
         &LSB_DEPTH_24
      ));
   }
}
