//! Whether a user has a server tag to show.
//!
//! Discord asks one function everywhere it draws a name with its tag: chat,
//! the member list, the DM list, friends, mentions and profiles. It takes the
//! user, whether they are a member of the server on screen and their member
//! flags, and returns the tag as an `Option` through the return slot. A member
//! whose tag a server quarantined gets `None`, which is the test it is known
//! by: it masks the flags it was handed with the three quarantine bits.

use crate::{
   Found,
   index::{
      Index,
      Isa,
      Op,
      Step,
      Value,
      op::LogicOp,
   },
};

/// The member flags a server quarantines a name, bio or tag with.
const QUARANTINED: u64 = 1 << 7 | 1 << 8 | 1 << 10;

/// Which argument the member flags are, the return slot not counted.
const FLAGS: usize = 2;

/// The tag's first word where there is none.
pub const NO_TAG: u64 = u64::MAX;

/// How far in the flags are tested.
const HEAD: usize = 24;

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   server_tag(ix).map(|func| format!("{func:#x}"))
}

/// The function that gives a user's server tag.
pub fn server_tag(ix: &Index<'_>) -> Found<usize> {
   ix.heads(HEAD, |steps| masks_flags(ix.isa, steps))
      .filter(|func| gives_none(ix.isa, &func.steps()))
      .one("server tag of a user")
      .map(|func| func.start)
}

/// Whether `steps` test the flags argument for a quarantine before any call.
fn masks_flags(isa: Isa, steps: &[Step]) -> bool {
   let Some(flags) = isa.slot_arg(FLAGS) else {
      return false;
   };
   let mut mask = None;
   for step in steps {
      match step.op {
         Op::Call(_) => return false,
         Op::Test { lhs, rhs, .. }
         | Op::Logic {
            op: LogicOp::And,
            lhs,
            src: rhs,
            ..
         } if lhs == flags => {
            let masked = match rhs {
               Value::Imm(value) => value == QUARANTINED,
               Value::Reg(reg) => mask == Some(reg),
            };
            if masked {
               return true;
            }
         },
         _ => {},
      }
      if step.writes & 1 << flags != 0 {
         return false;
      }
      mask = match step.op {
         Op::Imm {
            reg,
            value: QUARANTINED,
         } => Some(reg),
         _ => mask.filter(|&reg| step.writes & 1 << reg == 0),
      };
   }
   false
}

/// Whether `steps` store [`NO_TAG`] as the first word of something.
fn gives_none(isa: Isa, steps: &[Step]) -> bool {
   let mut none = None;
   steps.iter().any(|step| {
      let lost = match step.op {
         Op::Imm { reg, value: NO_TAG } => {
            none = Some(reg);
            return false;
         },
         Op::Store {
            value,
            offset: 0,
            size: 8,
            ..
         } => {
            return match value {
               Value::Imm(value) => value == NO_TAG,
               Value::Reg(reg) => none == Some(reg),
            };
         },
         Op::Call(_) => step.writes | isa.caller_saved(),
         _ => step.writes,
      };
      none = none.filter(|&reg| lost & 1 << reg == 0);
      false
   })
}

#[cfg(test)]
mod tests {
   use super::*;
   use crate::index::test_image::{
      BASE,
      arm64,
   };

   /// `mov w10, mask; and w10, flags, w10; mov x9, -1; str x9, [x8]; ret`.
   fn tag(mask: u32, flags: u32) -> Found<usize> {
      let words = [
         0x5280_000A | mask << 5,
         0x0A0A_000A | flags << 5,
         0x9280_0009,
         0xF900_0109,
         0xD65F_03C0,
      ];
      arm64(&words, server_tag)
   }

   #[test]
   fn the_flags_argument_is_tested_for_a_quarantine() {
      assert_eq!(tag(0x580, 2), Ok(BASE));
      assert!(tag(0x480, 2).is_err(), "other flags");
      assert!(tag(0x580, 1).is_err(), "another argument");
   }

   #[test]
   fn a_register_written_again_holds_neither_value() {
      let find = |words: &[u32]| arm64(words, server_tag);
      let (mask, test) = (0x5280_B00A, 0x0A0A_004A);
      let (none, store, ret) = (0x9280_0009, 0xF900_0109, 0xD65F_03C0);
      assert_eq!(find(&[mask, test, none, store, ret]), Ok(BASE));
      assert!(find(&[mask, 0x5280_000A, test, none, store, ret]).is_err(), "mask");
      assert!(find(&[mask, 0x5280_0002, test, none, store, ret]).is_err(), "flags");
      assert!(find(&[mask, test, none, 0xD280_0009, store, ret]).is_err(), "no tag");
   }
}
