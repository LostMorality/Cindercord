//! The 200% ceilings of the user and stream volume, which the
//! `volume-boost-<n>` tweak raises, as Equicord's `VolumeBooster` does.
//!
//! Discord keeps a volume as an amplitude and shows it on a perceptual scale,
//! both ending at 200%. Every ceiling is a constant 200.0:
//!
//! - perceptual: the user slider's maximum, the conversion from amplitude (the
//!   only `f64`), and the stream slider's scale, drag and arrow keys in
//!   `voice/stream_volume.rs`.
//! - amplitude: the clamp in the two setters of `ops/local_audio.rs`, which
//!   store a volume, tell the voice engine and schedule the settings save.
//!
//! x86-64 loads each from a constant pool shared with unrelated code, so the
//! runtime points these loads, and no others, at cells of its own. arm64
//! builds each with one `movz`, whose immediate the runtime rewrites.

use iced_x86::{
   Decoder,
   DecoderOptions,
   MemorySize,
};

use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
      Op,
   },
   locate::CodePatch,
};

const CEILING: f32 = 200.0;
/// The stream slider, its drag and its arrow keys.
const STREAM_SITES: usize = 3;
/// `set_user_volume` and `set_stream_volume`.
const SETTERS: usize = 2;
/// The conversion is a leaf of at most 136 bytes.
const CONVERSION: usize = 0x100;

/// One 200.0 in Discord's code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Site {
   /// An x86-64 load from `[rip + disp]`.
   Load {
      /// The 4 displacement bytes.
      disp: usize,
      /// The address the displacement counts from.
      next: usize,
      wide: bool,
   },
   /// An arm64 `movz` of the float's top 16 bits.
   Movz { at: usize, word: u32, wide: bool },
}

impl Site {
   /// Whether it is an `f64`, else an `f32`.
   #[must_use]
   pub const fn wide(self) -> bool {
      match self {
         Self::Load { wide, .. } | Self::Movz { wide, .. } => wide,
      }
   }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VolumeBoost {
   pub perceptual: Vec<Site>,
   pub amplitude:  Vec<Site>,
}

/// The highest amplitude for a slider that ends at `perceptual` percent.
///
/// From Discord's own conversion, which spreads 6 dB over each 100% above the
/// first. Rounded up to a float whose low 16 bits are zero, so one `movz`
/// holds it.
#[must_use]
pub fn amplitude(perceptual: f32) -> f32 {
   if perceptual <= CEILING {
      return CEILING;
   }
   let exact = 100.0 * 10f32.powf((perceptual / 100.0 - 1.0) * 6.0 / 20.0);
   f32::from_bits(exact.to_bits().next_multiple_of(1 << 16))
}

/// The arm64 patch making `site`'s `movz` build `value`, or `None` for an
/// x86-64 site or an `f32` no `movz` can build.
///
/// An `f64` is rounded up to one that can: it only bounds the conversion,
/// whose amplitude the setters bound already.
#[must_use]
pub fn movz(site: Site, value: f32) -> Option<CodePatch> {
   let Site::Movz { at, word, wide } = site else {
      return None;
   };
   let top = if wide {
      (f64::from(value).to_bits().next_multiple_of(1 << 48) >> 48) as u32
   } else {
      let bits = value.to_bits();
      (bits << 16 == 0).then_some(bits >> 16)?
   };
   Some(CodePatch {
      site:    at,
      len:     4,
      shipped: word.to_le_bytes(),
      patched: (word & !MOVZ_IMM | top << 5).to_le_bytes(),
   })
}

pub fn volume_boost(ix: &Index<'_>) -> Found<VolumeBoost> {
   let mut perceptual = user_sites(ix)?;
   let stream = ix.source("voice/stream_volume.rs");
   perceptual.extend(exactly(
      "the stream volume's code",
      STREAM_SITES,
      stream.iter().flat_map(|func| sites(ix, func)).collect(),
   )?);
   // The RPC server's own `f64` clamp is inlined into the same file's code.
   let setters = ix.source("ops/local_audio.rs");
   let amplitude = exactly(
      "the volume setters",
      SETTERS,
      setters
         .iter()
         .flat_map(|func| sites(ix, func))
         .filter(|site| !site.wide())
         .collect(),
   )?;
   Ok(VolumeBoost {
      perceptual,
      amplitude,
   })
}

/// The user slider's maximum and the conversion to the perceptual scale, in
/// two functions the slider's builder calls.
fn user_sites(ix: &Index<'_>) -> Found<Vec<Site>> {
   let builders = ix
      .literal(b"USER_VOLUME")
      .and(&ix.literal(b"user-volume"));
   let mut callees = builders
      .iter()
      .flat_map(Func::calls)
      .filter_map(|callee| ix.function(callee))
      .filter(|func| !sites(ix, func).is_empty())
      .collect::<Vec<_>>();
   callees.sort_unstable_by_key(|func| func.start);
   callees.dedup_by_key(|func| func.start);
   let (conversion, slider) = callees
      .iter()
      .partition::<Vec<&Func<'_>>, _>(|func| sites(ix, func).iter().all(|site| site.wide()));
   let one = |what, found: &[&Func<'_>]| {
      match found {
         [func] => exactly(what, 1, sites(ix, func)),
         _ => Err(format!("{what}: {found:?}, expected one function")),
      }
   };
   if let [func] = conversion[..]
      && func.size() > CONVERSION
   {
      return Err(format!("the volume conversion {func:?} is {} bytes", func.size()));
   }
   let mut found = one("the volume conversion", &conversion)?;
   found.extend(one("the user volume slider", &slider)?);
   Ok(found)
}

fn exactly(what: &str, count: usize, sites: Vec<Site>) -> Found<Vec<Site>> {
   if sites.len() == count {
      Ok(sites)
   } else {
      Err(format!("{what} holds {} ceilings, expected {count}", sites.len()))
   }
}

/// Every 200.0 in `func`.
fn sites(ix: &Index<'_>, func: &Func<'_>) -> Vec<Site> {
   match ix.isa {
      Isa::X86_64 { .. } => loads(ix, func),
      Isa::Aarch64 => movzs(ix, func),
      Isa::Thumb2 => Vec::new(),
   }
}

fn loads(ix: &Index<'_>, func: &Func<'_>) -> Vec<Site> {
   let Some(code) = ix.image.read(func.start, func.size()) else {
      return Vec::new();
   };
   let mut decoder = Decoder::with_ip(64, code, func.start as u64, DecoderOptions::NONE);
   let mut found = Vec::new();
   while decoder.can_decode() {
      let insn = decoder.decode();
      if insn.is_invalid() || !insn.is_ip_rel_memory_operand() {
         continue;
      }
      let wide = match insn.memory_size() {
         MemorySize::Float32 => false,
         MemorySize::Float64 => true,
         _ => continue,
      };
      let (Ok(at), Ok(next), Ok(start)) = (
         usize::try_from(insn.ip_rel_memory_address()),
         usize::try_from(insn.next_ip()),
         usize::try_from(insn.ip()),
      ) else {
         continue;
      };
      let held = if wide {
         ix.image.read(at, 8) == Some(&f64::from(CEILING).to_le_bytes())
      } else {
         ix.image.read(at, 4) == Some(&CEILING.to_le_bytes())
      };
      let offsets = decoder.get_constant_offsets(&insn);
      if held && offsets.displacement_size() == 4 {
         found.push(Site::Load {
            disp: start + offsets.displacement_offset(),
            next,
            wide,
         });
      }
   }
   found
}

/// The immediate of a `movz`.
const MOVZ_IMM: u32 = 0xFFFF << 5;

fn movzs(ix: &Index<'_>, func: &Func<'_>) -> Vec<Site> {
   /// `movz w0, #0, lsl #16` and `movz x0, #0, lsl #48`.
   const NARROW: u32 = 0x52A0_0000;
   const WIDE: u32 = 0xD2E0_0000;
   const REGISTER: u32 = 0x1F;

   func
      .steps()
      .iter()
      .filter_map(|step| {
         let Op::Imm { value, .. } = step.op else {
            return None;
         };
         let wide = value == f64::from(CEILING).to_bits();
         if !wide && value != u64::from(CEILING.to_bits()) {
            return None;
         }
         let word = ix.image.read_u32(step.at)?;
         let opcode = if wide { WIDE } else { NARROW };
         (word & !(MOVZ_IMM | REGISTER) == opcode).then_some(Site::Movz {
            at: step.at,
            word,
            wide,
         })
      })
      .collect()
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn the_amplitude_covers_the_slider() {
      assert_eq!(amplitude(200.0).to_bits(), 200.0f32.to_bits());
      for steps in 3u8..=10 {
         let top = f32::from(steps) * 100.0;
         let exact = 100.0 * 10f64.powf((f64::from(top) / 100.0 - 1.0) * 0.3);
         let above = f64::from(amplitude(top)) / exact;
         assert!((1.0..1.01).contains(&above), "{top}: {above}");
      }
   }

   #[test]
   fn a_movz_takes_every_ceiling() {
      // movz w8, #0x4348, lsl #16 and movz x9, #0x4069, lsl #48.
      let narrow = Site::Movz {
         at:   0x1000,
         word: 0x52A8_6908,
         wide: false,
      };
      let wide = Site::Movz {
         at:   0x1000,
         word: 0xD2E8_0D29,
         wide: true,
      };
      let patched = |site, value| u32::from_le_bytes(movz(site, value).unwrap().patched);
      assert_eq!(patched(narrow, 200.0), 0x52A8_6908);
      assert_eq!(patched(wide, 200.0), 0xD2E8_0D29);
      // 400.0 is 0x43C8_0000, and 0x4079 << 48 as an f64.
      assert_eq!(patched(narrow, 400.0), 0x52A8_7908);
      assert_eq!(patched(wide, 400.0), 0xD2E8_0F29);
      // 300.0 is 0x4072_C000 << 32, which the next one up, 304.0, covers.
      assert_eq!(patched(wide, 300.0), 0xD2E8_0E69);
      for steps in 2u8..=10 {
         let top = f32::from(steps) * 100.0;
         assert!(movz(narrow, top).is_some() && movz(wide, top).is_some());
         assert!(movz(narrow, amplitude(top)).is_some());
      }
      assert!(movz(narrow, 200.1).is_none());
   }
}
