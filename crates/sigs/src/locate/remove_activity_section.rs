//! The member list's activity section, which the `remove-activity-section`
//! tweak leaves out, as Equicord's `EquiTweaks` does with Remove Activity
//! Section on.
//!
//! The member list's render (`discord-desktop-channel-members/src/list.rs`,
//! the one function loading `member-list-aside`) asks the content inventory
//! store whether the user hid activity cards, the getter the section's
//! settings menu (the one function loading
//! `CONTENT_INVENTORY_MEMBERLIST_SETTINGS_HIDE`) also calls for its checkbox.
//! Right after, it builds the section as an `Option` of the element:
//!
//! ```text
//! test byte [rbp + shown], reg8   ; guild shows activity, list has some
//! je   none
//! ...                             ; build the section, copy it into [rbp + slot]
//! jmp  join
//! none: mov qword [rbp + slot], 2 ; None
//! join:
//! ```
//!
//! Making the `je` always taken takes `None`, so the list draws no activity
//! section and nothing of it is built. A short `je` (`74`) becomes `jmp short`
//! (`EB`). A near one (`0F 84 rel32`) becomes `jno rel32` (`0F 81`), one byte
//! that never straddles a word: `test` always clears the overflow flag, so
//! `jno` right after it always jumps.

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
      Op,
      Step,
   },
   locate::CodePatch,
};

/// The id only the member list's render loads.
const LIST: &[u8] = b"member-list-aside";
/// The key only the activity section's settings menu loads.
const MENU: &[u8] = b"CONTENT_INVENTORY_MEMBERLIST_SETTINGS_HIDE";
/// The most call sites the hidden-cards getter may have: the menu, the list
/// and the toggle. Shared helpers have far more.
const GETTER_CALLERS: usize = 4;
/// The most steps between the getter's call and the section's `je`.
const TO_BRANCH: usize = 48;
/// The `None` discriminant of the section's `Option`.
const NONE: u64 = 2;

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   section_branch(ix).map(|patches| format!("{patches:x?}"))
}

/// The patch that makes the member list skip its activity section.
pub fn section_branch(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the member list's activity section is only located on x86-64".into());
   }
   let list = ix.literal(LIST).one("member list render")?;
   let menu = ix.literal(MENU).one("member list activity menu")?;
   let menu_calls = menu.calls();
   let mut getters = list
      .calls()
      .into_iter()
      .filter(|callee| menu_calls.contains(callee))
      .filter(|callee| ix.call_sites(*callee).len() <= GETTER_CALLERS)
      .collect::<Vec<usize>>();
   getters.sort_unstable();
   getters.dedup();
   let [getter] = getters[..] else {
      return Err(format!(
         "{} calls the member list and its activity menu share, expected the hidden-cards getter",
         getters.len()
      ));
   };
   let steps = list.steps();
   let calls = steps
      .iter()
      .enumerate()
      .filter(|(_, step)| matches!(step.op, Op::Call(target) if target == getter))
      .map(|(at, _)| at)
      .collect::<Vec<usize>>();
   let [call] = calls[..] else {
      return Err(format!(
         "{} calls to the hidden-cards getter {getter:#x} in {list:?}",
         calls.len()
      ));
   };
   let branch = steps
      .iter()
      .enumerate()
      .skip(call + 1)
      .take(TO_BRANCH)
      .find(|(at, _)| is_flag_test(ix, &steps[*at]) && is_je(ix, steps.get(at + 1)))
      .map(|(at, _)| at + 1)
      .ok_or_else(|| format!("no `test byte [rbp + d], reg8; je` after {getter:#x} in {list:?}"))?;
   let je = &steps[branch];
   let Op::Branch(none) = je.op else {
      return Err(format!("{:#x} is not a conditional branch", je.at));
   };
   check_option(ix, &steps, branch, none)?;
   let (site, patched): (usize, &[u8]) = match (ix.image.read(je.at, 2), je.len) {
      (Some([0x74, _]), 2) => (je.at, &[0xEB]),
      (Some([0x0F, 0x84]), 6) => (je.at + 1, &[0x81]),
      (bytes, len) => {
         return Err(format!(
            "the section's branch at {:#x} is {len} bytes {bytes:x?}, not a `je`",
            je.at
         ));
      },
   };
   Ok(vec![CodePatch::at(ix, site, patched)?])
}

/// Whether the `je` at `branch`, to `none`, skips an `if`/`else` whose else
/// arm stores `None` into an `rbp` slot the taken arm jumps past.
fn check_option(ix: &Index<'_>, steps: &[Step], branch: usize, none: usize) -> Found<()> {
   let target = steps
      .iter()
      .position(|step| step.at == none)
      .filter(|target| *target > branch)
      .ok_or_else(|| format!("the section's branch target {none:#x} is not ahead in the list"))?;
   let store = decode(ix, &steps[target])
      .filter(|insn| {
         insn.mnemonic() == Mnemonic::Mov
            && insn.op0_kind() == OpKind::Memory
            && insn.memory_base() == Register::RBP
            && insn.memory_index() == Register::None
            && insn.memory_size().size() == 8
            && insn.immediate(1) == NONE
      })
      .ok_or_else(|| format!("{none:#x} does not store `None` into a frame slot"))?;
   let join = steps[target].at + usize::from(steps[target].len);
   let some_ends = matches!(steps[target - 1].op, Op::Jump(to) if to == join);
   if !some_ends {
      return Err(format!(
         "the section's built arm does not jump past the `None` store at {none:#x} ([rbp{:+#x}])",
         store.memory_displacement64().cast_signed()
      ));
   }
   Ok(())
}

/// `test byte [rbp + d], reg8`.
fn is_flag_test(ix: &Index<'_>, step: &Step) -> bool {
   decode(ix, step).is_some_and(|insn| {
      insn.mnemonic() == Mnemonic::Test
         && insn.op0_kind() == OpKind::Memory
         && insn.memory_base() == Register::RBP
         && insn.memory_index() == Register::None
         && insn.memory_size().size() == 1
         && insn.op1_kind() == OpKind::Register
         && insn.op1_register().size() == 1
   })
}

/// Whether `step` is a `je`.
fn is_je(ix: &Index<'_>, step: Option<&Step>) -> bool {
   step.and_then(|step| decode(ix, step).filter(|_| matches!(step.op, Op::Branch(_))))
      .is_some_and(|insn| insn.mnemonic() == Mnemonic::Je)
}

/// Decodes the one instruction at `step`.
fn decode(ix: &Index<'_>, step: &Step) -> Option<Instruction> {
   let code = ix.image.read(step.at, usize::from(step.len))?;
   Some(Decoder::with_ip(64, code, step.at as u64, DecoderOptions::NONE).decode())
}
