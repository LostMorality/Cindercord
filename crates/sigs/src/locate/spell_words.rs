//! The words a user taught Discord's spellcheck.
//!
//! What the message box asks of the spellcheck goes through a trait object
//! without state, whose methods follow its drop, size and alignment:
//!
//! ```text
//! check(..)
//! suggest(..)
//! menu(out, self, misspelled: Option<&str>, suggestions: &[String], text: Option<&str>, cx)
//! act(self, action, index, &menu, window, cx)
//! ```
//!
//! `menu` tells what a message box's menu offers for a word, `act` does what
//! was picked there: case 1 learns the menu's `learn` word and case 2 forgets
//! its `unlearn` word. Both go by the menu alone and leave the window be.

use iced_x86::{
   Code,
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
      Func,
      Index,
      Isa,
   },
   one,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SpellWords {
   pub menu: usize,
   pub act:  usize,
}

/// Where a menu keeps the `Option<SharedString>`s of the word to learn and the
/// one to forget, `NONE` in the first byte of either for none.
pub const LEARN: usize = 0x18;
pub const UNLEARN: usize = 0x30;
pub const NONE: u8 = 0xFF;
/// The byte that is `UNCHECKED` where no spellcheck runs.
pub const STATE: usize = 0x49;
pub const UNCHECKED: u8 = 2;
/// A menu's bytes.
pub const SIZE: usize = 0x50;
/// What `act` does with a menu.
pub const TO_LEARN: usize = 1;
pub const TO_UNLEARN: usize = 2;

const SOURCE: &str = "discord-desktop-platform/src/spellcheck.rs";
const WORD: usize = size_of::<usize>();
/// The methods after the drop, size and alignment.
const MENU: usize = 5;
const ACT: usize = 6;
/// How soon a case hands its word on.
const TO_CALL: usize = 4;

/// Locates [`SpellWords`].
pub fn spell_words(ix: &Index<'_>) -> Found<SpellWords> {
   if !matches!(ix.isa, Isa::X86_64 { win64: true }) {
      return Err("the spellcheck's words are only located on Windows x86-64".into());
   }
   let mut tables = ix
      .source(SOURCE)
      .iter()
      .flat_map(|func| ix.image.pointers_to(func.start))
      .filter_map(|slot| slot.checked_sub(3 * WORD))
      .filter(|&table| {
         [0, 0, 1]
            .into_iter()
            .enumerate()
            .all(|(at, word)| ix.image.read_usize(table + at * WORD) == Some(word))
      })
      .collect::<Vec<_>>();
   tables.sort_unstable();
   tables.dedup();
   let found = tables
      .into_iter()
      .filter_map(|table| {
         let method = |at: usize| ix.function(ix.image.read_usize(table + at * WORD)?);
         let (menu, act) = (method(MENU)?, method(ACT)?);
         (makes_menu(&insns(ix, &menu)?) && acts(ix, &act)?).then_some(SpellWords {
            menu: menu.start,
            act:  act.start,
         })
      })
      .collect::<Vec<_>>();
   one("spellcheck host", &found)
}

fn insns(ix: &Index<'_>, func: &Func<'_>) -> Option<Vec<Instruction>> {
   let code = ix.image.read(func.start, func.size())?;
   Some(
      Decoder::with_ip(64, code, func.start as u64, DecoderOptions::NONE)
         .into_iter()
         .collect(),
   )
}

/// The register `insns` first keep their argument `arg` in.
fn kept(insns: &[Instruction], arg: Register) -> Option<Register> {
   insns.iter().find_map(|insn| {
      (insn.mnemonic() == Mnemonic::Mov
         && insn.op0_kind() == OpKind::Register
         && insn.op1_kind() == OpKind::Register
         && insn.op1_register() == arg)
         .then(|| insn.op0_register())
   })
}

/// Whether `insns` write a menu's two words and its state where this module
/// says, off their first argument.
fn makes_menu(insns: &[Instruction]) -> bool {
   let Some(out) = kept(insns, Register::RCX) else {
      return false;
   };
   let writes = |offset: usize, size: usize| {
      insns.iter().any(|insn| {
         insn.op0_kind() == OpKind::Memory
            && insn.memory_base() == out
            && insn.memory_index() == Register::None
            && insn.memory_displacement64() == offset as u64
            && insn.memory_size().size() == size
      })
   };
   writes(0, 16)
      && writes(LEARN, 16)
      && writes(UNLEARN, 1)
      && writes(STATE - 1, 2)
      && !insns.iter().any(|insn| {
         insn.op0_kind() == OpKind::Memory
            && insn.memory_base() == out
            && insn.memory_displacement64() >= SIZE as u64
      })
}

/// How far into the menu that `menu` held `reg` points after `ahead`, by the
/// last instruction there that moves it.
fn place(ahead: &[Instruction], menu: Register, reg: Register) -> Option<usize> {
   let last = ahead.iter().rfind(|insn| {
      matches!(
         insn.mnemonic(),
         Mnemonic::Lea | Mnemonic::Add | Mnemonic::Mov
      ) && insn.op0_kind() == OpKind::Register
         && insn.op0_register() == reg
   })?;
   match last.mnemonic() {
      Mnemonic::Lea if last.memory_base() == menu => {
         usize::try_from(last.memory_displacement64()).ok()
      },
      Mnemonic::Add if reg == menu => usize::try_from(last.try_immediate(1).ok()?).ok(),
      _ => None,
   }
}

/// Whether `act` picks from a jump table whose learn and unlearn cases each
/// check their word of the menu and hand it on.
fn acts(ix: &Index<'_>, act: &Func<'_>) -> Option<bool> {
   let insns = insns(ix, act)?;
   let menu = kept(&insns, Register::R9)?;
   let picks = insns
      .iter()
      .position(|insn| matches!(insn.code(), Code::Jmp_rm64))?;
   let ahead = &insns[..picks];
   let place = |reg: Register| place(ahead, menu, reg);
   let (table, action) = ahead.iter().rev().find_map(|insn| {
      (insn.mnemonic() == Mnemonic::Movsxd && insn.memory_index_scale() == 4).then(|| {
         let base = insn.memory_base();
         ahead
            .iter()
            .rev()
            .find(|insn| {
               insn.mnemonic() == Mnemonic::Lea
                  && insn.op0_register() == base
                  && insn.is_ip_rel_memory_operand()
            })
            .map(|load| (load.ip_rel_memory_address(), insn.memory_index()))
      })?
   })?;
   if kept(&insns, Register::RDX)? != action {
      return Some(false);
   }
   let table = usize::try_from(table).ok()?;
   let checks = |case: usize, word: usize| -> Option<bool> {
      let offset = i32::from_le_bytes(ix.image.read(table + 4 * case, 4)?.try_into().ok()?);
      let start = table.checked_add_signed(isize::try_from(offset).ok()?)?;
      let at = insns.iter().position(|insn| insn.ip() == start as u64)?;
      let check = insns[at];
      Some(
         check.mnemonic() == Mnemonic::Cmp
            && check.op0_kind() == OpKind::Memory
            && check.memory_size().size() == 1
            && check.immediate8() == NONE
            && place(check.memory_base())? + usize::try_from(check.memory_displacement64()).ok()?
               == word
            && insns[at + 1..]
               .iter()
               .take(TO_CALL)
               .scan(false, |handed, insn| {
                  *handed |= insn.mnemonic() == Mnemonic::Mov
                     && insn.op0_register() == Register::RDX
                     && insn.op1_register() == check.memory_base();
                  Some(*handed && insn.mnemonic() == Mnemonic::Call)
               })
               .any(|called| called),
      )
   };
   Some(checks(TO_LEARN, LEARN)? && checks(TO_UNLEARN, UNLEARN)?)
}

#[cfg(test)]
mod tests {
   use super::*;

   fn read(code: &[u8]) -> Vec<Instruction> {
      Decoder::with_ip(64, code, 0x1000, DecoderOptions::NONE)
         .into_iter()
         .collect()
   }

   #[test]
   fn a_place_is_what_the_last_write_says() {
      let at = |code: &[u8], reg| place(&read(code), Register::RDI, reg);
      // lea r14, [rdi+18h]; add rdi, 30h
      let mut code = vec![0x4C, 0x8D, 0x77, 0x18, 0x48, 0x83, 0xC7, 0x30];
      assert_eq!(at(&code, Register::R14), Some(0x18));
      assert_eq!(at(&code, Register::RDI), Some(0x30));
      // add rdi, rax
      code.extend([0x48, 0x01, 0xC7]);
      assert_eq!(at(&code, Register::RDI), None);
   }

   #[test]
   fn a_menu_is_told_by_what_it_writes() {
      // mov rsi, rcx; movups [rsi+18h], xmm0; movups [rsi], xmm0;
      // mov [rsi+30h], bl; mov [rsi+48h], ax
      let mut code = vec![
         0x48, 0x8B, 0xF1, 0x0F, 0x11, 0x46, 0x18, 0x0F, 0x11, 0x06, 0x88, 0x5E, 0x30, 0x66, 0x89,
         0x46, 0x48,
      ];
      assert!(makes_menu(&read(&code)));
      // mov [rsi+50h], rax: more than a menu has.
      let end = code.len();
      code.extend([0x48, 0x89, 0x46, 0x50]);
      assert!(!makes_menu(&read(&code)));
      code.truncate(end - 4);
      assert!(!makes_menu(&read(&code)));
   }
}
