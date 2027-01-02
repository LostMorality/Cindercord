//! The roll of the account panel's second line, which the
//! `always-show-username` tweak holds on the username, as Equicord's
//! `Declutter` does with Always Show Username on.
//!
//! The panel draws the status over the username in the group
//! `user-panel-roll`, which the pointer rolls from the one to the other. Both
//! halves also take whether the roll is held on the username, as while the
//! panel's menu is open:
//!
//! ```text
//! cmp  byte [panel + a], 0        ; held
//! mov  r, 1
//! cmove r, [panel + b]            ; or the other reason to hold it
//! ```
//!
//! Neither `bool` is ever 255, so comparing with that takes every panel for a
//! held one.

use iced_x86::{
   Decoder,
   DecoderOptions,
   Instruction,
   Mnemonic,
   OpKind,
   Register,
};

use crate::{
   Found,
   index::{
      Index,
      Isa,
   },
   locate::CodePatch,
};

const ROLL: &[u8] = b"user-panel-roll";
/// How soon after the comparison the register is set to hold.
const TO_HELD: usize = 3;
/// And how soon after that the other reason goes in its place.
const TO_OTHER: usize = 3;
const NEVER: u8 = 0xFF;

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   held(ix).map(|patches| format!("{patches:x?}"))
}

/// The patch that holds the roll on the username.
pub fn held(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the account panel's roll is only located on x86-64".into());
   }
   let panel = ix.literal(ROLL).one("account panel builder")?;
   let code = ix
      .image
      .read(panel.start, panel.size())
      .ok_or("the account panel builder is unmapped")?;
   let insns = Decoder::with_ip(64, code, panel.start as u64, DecoderOptions::NONE)
      .into_iter()
      .collect::<Vec<_>>();
   let found = (0..insns.len())
      .filter(|&at| holds(&insns[at..]))
      .collect::<Vec<_>>();
   let [at] = found[..] else {
      return Err(format!("{} rolls that can be held, expected 1", found.len()));
   };
   // The immediate is the comparison's last byte.
   let end = usize::try_from(insns[at].next_ip()).map_err(|err| err.to_string())?;
   Ok(vec![CodePatch::at(ix, end - 1, &[NEVER])?])
}

/// Whether `insns` start with the check this module describes.
fn holds(insns: &[Instruction]) -> bool {
   let Some(&asked) = insns.first() else {
      return false;
   };
   if asked.mnemonic() != Mnemonic::Cmp
      || asked.op0_kind() != OpKind::Memory
      || asked.memory_size().size() != 1
      || asked.op1_kind() != OpKind::Immediate8
      || asked.immediate8() != 0
      || matches!(asked.memory_base(), Register::RBP | Register::RSP | Register::RIP)
   {
      return false;
   }
   let Some((set, held)) = insns
      .iter()
      .enumerate()
      .skip(1)
      .take(TO_HELD)
      .find_map(|(at, insn)| {
         (insn.mnemonic() == Mnemonic::Mov
            && insn.op0_kind() == OpKind::Register
            && insn.op0_register().is_gpr32()
            && insn.op1_kind() == OpKind::Immediate32
            && insn.immediate32() == 1)
            .then(|| (at, insn.op0_register()))
      })
   else {
      return false;
   };
   let mut jumped = false;
   for insn in insns.iter().skip(set + 1).take(TO_OTHER) {
      let sets = insn.op0_kind() == OpKind::Register && insn.op0_register() == held;
      match insn.mnemonic() {
         Mnemonic::Cmove if sets => return true,
         Mnemonic::Jne => jumped = true,
         Mnemonic::Mov | Mnemonic::Movzx
            if jumped
               && sets
               && insn.op1_kind() == OpKind::Memory
               && insn.memory_base() == asked.memory_base() =>
         {
            return true;
         },
         _ => {},
      }
   }
   false
}

#[cfg(test)]
mod tests {
   use super::*;

   fn check(code: &[u8]) -> bool {
      let insns = Decoder::with_ip(64, code, 0x1000, DecoderOptions::NONE)
         .into_iter()
         .collect::<Vec<_>>();
      holds(&insns)
   }

   #[test]
   fn reads_both_shapes_of_the_check() {
      // cmp byte [rbx+155h], 0; mov r13d, 1; cmove r13d, eax
      assert!(check(&[
         0x80, 0xBB, 0x55, 1, 0, 0, 0, 0x41, 0xBD, 1, 0, 0, 0, 0x44, 0x0F, 0x44, 0xE8,
      ]));
      // cmp byte [rbx+16Dh], 0; mov r13d, 1; jne +7; mov r13d, [rbx+170h]
      let jump = [
         0x80, 0xBB, 0x6D, 1, 0, 0, 0, 0x41, 0xBD, 1, 0, 0, 0, 0x75, 7, 0x44, 0x8B, 0xAB, 0x70, 1,
         0, 0,
      ];
      assert!(check(&jump));
      let mut other = jump;
      other[9] = 2;
      assert!(!check(&other));
   }
}
