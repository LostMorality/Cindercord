//! The two places that end the image crop tool's zoom at 2, for the
//! `avatar-zoom-N` tweak.
//!
//! The crop's own setter clamps the zoom before it works out how far the
//! image can be dragged:
//!
//! ```text
//! set_zoom(crop, zoom):
//!    max(1.0, zoom), min(2.0, ..)
//!    crop.width * zoom - crop.frame_width, ..
//! ```
//!
//! and the tool's slider runs from 1 to 2 in steps of 0.025. Its view builds
//! the range in place (`mov rax, 400000003F800000h`, both floats in one
//! word), and up to 2.0.101652 passed the two floats to the slider's
//! constructor.

use iced_x86::{
   Mnemonic,
   OpKind,
   Register,
};
use phoenix_hook::pattern::Pattern;

use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
      Native,
      Op,
      Step,
      Value,
   },
};

/// The zoom Discord stops at.
pub const SHIPPED: u8 = 2;

const ONE: u32 = 1.0_f32.to_bits();
const TWO: u32 = 2.0_f32.to_bits();
/// The slider's step, 0.025.
const STEP: u64 = 0x3CCC_CCCD;
/// The range 1 to 2 as one word.
const RANGE: u64 = (TWO as u64) << 32 | ONE as u64;
/// The steps the setter clamps in.
const HEAD: usize = 12;
/// The steps between the slider's two floats and its step.
const NEAR: usize = 8;

/// How one site holds its 2.0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Limit {
   /// `movss xmm, [rip + d]`: where the four bytes of `d` are, which count
   /// from the instruction's end right after them.
   Load(usize),
   /// The float itself, in an immediate.
   Float(usize),
   /// `fmov s, #2.0`, arm64.
   Fmov(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AvatarZoom {
   pub slider: Limit,
   pub setter: Limit,
}

/// Both sites. Changing one alone would leave a slider that jumps back or a
/// limit nobody can reach, so a build has both or none.
pub fn avatar_zoom(ix: &Index<'_>) -> Found<AvatarZoom> {
   Ok(AvatarZoom {
      slider: slider(ix)?,
      setter: setter(ix)?,
   })
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   avatar_zoom(ix).map(|found| format!("{found:x?}"))
}

fn setter(ix: &Index<'_>) -> Found<Limit> {
   let found = ix
      .heads(HEAD, |head| clamp(ix, head).is_some())
      .iter()
      .filter_map(|func| clamp(ix, &func.head(HEAD)))
      .collect::<Vec<_>>();
   crate::one("crop zoom clamp", &found)
}

/// The 2.0 of a setter whose first steps clamp to 1..=2 and then read the
/// crop's size, 8 and 12 bytes in, and its frame's, 16 bytes in.
fn clamp(ix: &Index<'_>, head: &[Step]) -> Option<Limit> {
   let this = ix.isa.arg(0)?;
   if matches!(ix.isa, Isa::Aarch64) {
      let one = head.iter().position(|step| is_fmov(ix, step.at, ONE))?;
      let two = head.iter().position(|step| is_fmov(ix, step.at, TWO))?;
      let reads = |at: isize| {
         head.iter().any(|step| {
            matches!(
               step.op,
               Op::VecLoadPair { base, offset, size: 4, .. } if base == this && offset == at
            )
         })
      };
      return (one < two && reads(8) && reads(16)).then_some(Limit::Fmov(head[two].at));
   }
   let mnemonic = |at: usize| {
      match head.get(at)?.native {
         Native::X86(mnemonic) => Some(mnemonic),
         _ => None,
      }
   };
   let two = (2..head.len()).find(|&at| {
      loads(ix, &head[at], TWO)
         && loads(ix, &head[at - 2], ONE)
         && mnemonic(at - 1) == Some(Mnemonic::Maxss)
         && mnemonic(at + 1) == Some(Mnemonic::Minss)
   })?;
   // `movss xmm, [this + 8]` first, whichever order the rest is in.
   let width = decode(ix, head.get(two + 2)?.at)?;
   let base = match this {
      1 => Register::RCX,
      7 => Register::RDI,
      _ => return None,
   };
   (width.mnemonic() == Mnemonic::Movss
      && width.op1_kind() == OpKind::Memory
      && width.memory_base() == base
      && width.memory_displacement64() == 8)
      .then(|| load(&head[two]))
}

fn slider(ix: &Index<'_>) -> Found<Limit> {
   let sites = if matches!(ix.isa, Isa::Aarch64) {
      // `fmov s, #1.0` and `fmov s, #2.0` next to each other.
      ix.image.scan(Pattern::new("?? 10 2E 1E ?? 10 20 1E"))
   } else {
      ix.image.scan(Pattern::new("CD CC CC 3C"))
   };
   let found = ix
      .funcs(sites)
      .iter()
      .filter_map(|func| range(ix, func))
      .collect::<Vec<_>>();
   crate::one("crop zoom slider", &found)
}

/// The 2.0 of a slider `func` builds from 1 to 2 in steps of [`STEP`].
fn range(ix: &Index<'_>, func: &Func<'_>) -> Option<Limit> {
   let steps = func.steps();
   let by = steps.iter().position(|step| {
      match step.op {
         Op::Store {
            value: Value::Imm(value),
            size: 4,
            ..
         } => value == STEP,
         Op::Imm { value, .. } => value == STEP && matches!(ix.isa, Isa::Aarch64),
         _ => false,
      }
   })?;
   let mut ranges = steps
      .iter()
      .filter(|step| matches!(step.op, Op::Imm { value: RANGE, .. }) && step.len == 10);
   if let Some(step) = ranges.next() {
      let float = step.at + 6;
      // Only the float's upper two bytes differ between whole numbers up to
      // 16, so they are what has to change in one write.
      let whole = (float + 2) / 8 == (float + 3) / 8;
      return (ranges.next().is_none() && whole).then_some(Limit::Float(float));
   }
   let near = by.saturating_sub(NEAR);
   let pair = (near + 1..by).find(|&at| {
      if matches!(ix.isa, Isa::Aarch64) {
         is_fmov(ix, steps[at - 1].at, ONE) && is_fmov(ix, steps[at].at, TWO)
      } else {
         loads(ix, &steps[at - 1], ONE) && loads(ix, &steps[at], TWO)
      }
   })?;
   let built = steps[pair + 1..by]
      .iter()
      .any(|step| matches!(step.op, Op::Call(_)));
   if !built {
      return None;
   }
   Some(if matches!(ix.isa, Isa::Aarch64) {
      Limit::Fmov(steps[pair].at)
   } else {
      load(&steps[pair])
   })
}

/// The displacement of a rip-relative load, its last four bytes.
const fn load(step: &Step) -> Limit {
   Limit::Load(step.at + step.len as usize - 4)
}

/// Whether `step` is `movss xmm, [rip + d]` of the float `bits`.
fn loads(ix: &Index<'_>, step: &Step, bits: u32) -> bool {
   let Op::Global {
      target,
      store: false,
   } = step.op
   else {
      return false;
   };
   matches!(step.native, Native::X86(Mnemonic::Movss)) && ix.image.read_u32(target) == Some(bits)
}

fn decode(ix: &Index<'_>, at: usize) -> Option<iced_x86::Instruction> {
   let code = ix.image.read(at, 15)?;
   let insn =
      iced_x86::Decoder::with_ip(64, code, at as u64, iced_x86::DecoderOptions::NONE).decode();
   (!insn.is_invalid()).then_some(insn)
}

fn is_fmov(ix: &Index<'_>, at: usize, bits: u32) -> bool {
   ix.image
      .read_u32(at)
      .is_some_and(|word| fmov_float(word) == Some(f32::from_bits(bits)))
}

/// The float an `fmov s, #imm` sets, if `word` is one.
#[must_use]
pub fn fmov_float(word: u32) -> Option<f32> {
   (word & 0xFFE0_1FE0 == 0x1E20_1000).then(|| {
      let imm = word >> 13 & 0xFF;
      // `aBbbbbbc defgh000..`, the exponent's top bit inverted.
      let exponent = if imm & 0x40 == 0 { 0x80 } else { 0x7C } + (imm >> 4 & 3);
      f32::from_bits((imm & 0x80) << 24 | exponent << 23 | (imm & 0xF) << 19)
   })
}

/// `word`, an `fmov s, #imm`, setting `zoom` instead. `None` for a zoom it
/// cannot encode, which no whole number from 2 to 16 is.
#[must_use]
pub fn with_fmov(word: u32, zoom: u8) -> Option<u32> {
   (0..=0xFF)
      .map(|imm| word & !(0xFF << 13) | imm << 13)
      .find(|&word| fmov_float(word) == Some(f32::from(zoom)))
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn fmov_holds_every_zoom() {
      // `fmov s1, #2.0` and `fmov s0, #1.0`.
      const TWO_S1: u32 = 0x1E20_1001;
      assert_eq!(fmov_float(TWO_S1), Some(2.0));
      assert_eq!(fmov_float(0x1E2E_1000), Some(1.0));
      // `fmov d1, #2.0` and a nop.
      assert_eq!(fmov_float(0x1E60_1001), None);
      assert_eq!(fmov_float(0xD503_201F), None);
      for zoom in 2..=16 {
         let word = with_fmov(TWO_S1, zoom).unwrap();
         assert_eq!(fmov_float(word), Some(f32::from(zoom)));
         assert_eq!(word & 0x1F, 1);
      }
      assert_eq!(with_fmov(TWO_S1, 16), Some(0x1E26_1001));
      assert_eq!(with_fmov(TWO_S1, 33), None);
   }

   #[test]
   fn whole_zooms_differ_in_the_upper_bytes() {
      for zoom in 2..=16_u8 {
         assert_eq!(f32::from(zoom).to_bits() & 0xFFFF, 0);
      }
   }
}
