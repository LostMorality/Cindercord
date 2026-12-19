//! The site the `force-role-icon` tweak patches. Compact message display
//! shows the author's role icon the way cozy does.
//!
//! The web original turns the role icon's compact display mode from hidden
//! into shown. Natively `MessageRow::render` ([`super::message::message_row`])
//! decides whether to look the author's role icon up from the chat settings
//! it reads through one accessor (`settings` below). Its display mode is
//! `settings.a ? 1 : props.mode` (compact when either is set), and the role
//! icon test reads:
//!
//! ```text
//! call  settings
//! cmp   byte [rax + a], 0
//! jne   compact
//! mov   rax, [rbp + props]
//! cmp   byte [rax + a + 1], 0      ; props.mode
//! je    cozy
//! compact:
//! ..    drop flags
//! call  settings
//! cmp   byte [rax + a - 1], 0
//! je    short hidden               ; no role icon in compact
//! cozy:
//! ..    role_ok = the role's icon fits
//! ..    call settings; icon = [rax] & role_ok
//! ```
//!
//! The patch zeroes the `je short hidden` displacement, so the branch lands
//! on the next instruction, the cozy test, either way: compact rows look the
//! icon up exactly when cozy rows do, the same as the web plugin's compact
//! display mode change. One byte changes, which a thread runs old or new
//! whole.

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
   locate::{
      CodePatch,
      message,
   },
};

/// The most steps from the `compact` label to the hidden branch: the drop
/// flag stores, the accessor call and the compare.
const TO_HIDDEN: usize = 12;

/// The most steps from the `cozy` label to the role icon's `and` with the
/// settings' first byte.
const TO_ICON: usize = 24;

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   compact_role_icon(ix).map(|patches| format!("{patches:x?}"))
}

/// The patch that keeps the role icon test on its cozy path in compact rows.
pub fn compact_role_icon(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the compact role icon test is only located on x86-64".to_owned());
   }
   let row = message::message_row(ix)?;
   let func = ix.func(row.func)?;
   // The `nop` after each call is left out, so neighbours line up.
   let (steps, insns): (Vec<Step>, Vec<Option<Instruction>>) = func
      .steps()
      .into_iter()
      .map(|step| (step, decode(ix, &step)))
      .filter(|(_, insn)| insn.is_none_or(|insn| insn.mnemonic() != Mnemonic::Nop))
      .unzip();
   let found = (0..steps.len())
      .filter_map(|at| hidden_branch(&steps, &insns, at))
      .collect::<Vec<usize>>();
   let [site] = found[..] else {
      return Err(format!(
         "{} compact role icon tests in {:#x}, expected 1: {found:x?}",
         found.len(),
         row.func
      ));
   };
   Ok(vec![CodePatch::at(ix, site + 1, &[0])?])
}

/// The address of the `je short hidden` when the role icon test starts at
/// `at` with its first accessor call.
fn hidden_branch(steps: &[Step], insns: &[Option<Instruction>], at: usize) -> Option<usize> {
   let Op::Call(settings) = steps.get(at)?.op else {
      return None;
   };
   let insn = |offset: usize| insns.get(at + offset).copied().flatten();
   let field = zero_test(insn(1)?, Register::RAX)?;
   let compact = branch(insn(2)?, Mnemonic::Jne)?;
   let props = insn(3)?;
   if props.mnemonic() != Mnemonic::Mov
      || props.op0_kind() != OpKind::Register
      || props.op0_register() != Register::RAX
      || props.op1_kind() != OpKind::Memory
      || props.memory_base() != Register::RBP
   {
      return None;
   }
   if zero_test(insn(4)?, Register::RAX)? != field + 1 {
      return None;
   }
   let cozy = branch(insn(5)?, Mnemonic::Je)?;
   let from = steps.iter().position(|step| step.at == compact)?;
   if from != at + 6 {
      return None;
   }
   let call = (from..from + TO_HIDDEN)
      .take_while(|&i| i + 2 < steps.len())
      .find(|&i| matches!(steps[i].op, Op::Call(target) if target == settings))?;
   let hidden = insns[call + 2]?;
   if zero_test(insns[call + 1]?, Register::RAX)? != field.checked_sub(1)?
      || branch(hidden, Mnemonic::Je)? <= cozy
      || hidden.len() != 2
      || steps.get(call + 3)?.at != cozy
   {
      return None;
   }
   reads_icon_flag(steps, insns, call + 3, settings).then_some(steps[call + 2].at)
}

/// Whether the cozy path from `from` calls the accessor again and ands the
/// first byte it points at into the icon test.
fn reads_icon_flag(
   steps: &[Step],
   insns: &[Option<Instruction>],
   from: usize,
   settings: usize,
) -> bool {
   let end = (from + TO_ICON).min(steps.len());
   (from..end).any(|i| {
      matches!(steps[i].op, Op::Call(target) if target == settings)
         && insns.get(i + 1).copied().flatten().is_some_and(|load| {
            load.mnemonic() == Mnemonic::Mov
               && load.op0_kind() == OpKind::Register
               && load.op0_register().size() == 1
               && load.op1_kind() == OpKind::Memory
               && load.memory_base() == Register::RAX
               && load.memory_index() == Register::None
               && load.memory_displacement64() == 0
         })
         && insns.get(i + 2).copied().flatten().is_some_and(|and| and.mnemonic() == Mnemonic::And)
   })
}

/// The field offset of a `cmp byte [base + offset], 0`.
fn zero_test(insn: Instruction, base: Register) -> Option<u64> {
   (insn.mnemonic() == Mnemonic::Cmp
      && insn.op0_kind() == OpKind::Memory
      && insn.memory_base() == base
      && insn.memory_index() == Register::None
      && insn.memory_size().size() == 1
      && matches!(insn.op1_kind(), OpKind::Immediate8)
      && insn.immediate8() == 0)
      .then(|| insn.memory_displacement64())
}

/// The target of a conditional branch with `mnemonic`.
fn branch(insn: Instruction, mnemonic: Mnemonic) -> Option<usize> {
   (insn.mnemonic() == mnemonic)
      .then(|| usize::try_from(insn.near_branch_target()).ok())
      .flatten()
}

/// Decodes the one instruction at `step`.
fn decode(ix: &Index<'_>, step: &Step) -> Option<Instruction> {
   let code = ix.image.read(step.at, usize::from(step.len))?;
   let insn = Decoder::with_ip(64, code, step.at as u64, DecoderOptions::NONE).decode();
   (insn.mnemonic() != Mnemonic::INVALID).then_some(insn)
}

#[cfg(all(test, feature = "file"))]
mod tests {
   use crate::{
      file::BinaryFile,
      index::{
         Index,
         Isa,
      },
   };

   /// Runs the locator on the build `SUNBIRD_DISCORD_EXE` names.
   #[test]
   #[ignore = "needs SUNBIRD_DISCORD_EXE"]
   fn locates_the_compact_role_icon_test_on_the_build() {
      let Ok(path) = std::env::var("SUNBIRD_DISCORD_EXE") else {
         return;
      };
      let data = std::fs::read(&path).unwrap();
      let parsed = BinaryFile::parse(&path, &data).unwrap();
      let ix = Index::new(parsed.image(), Isa::X86_64 { win64: true });
      let found = super::compact_role_icon(&ix).unwrap();
      println!("{found:x?}");
      assert_eq!(found.len(), 1);
      assert_eq!(found[0].len, 1);
      assert_ne!(found[0].shipped[0], 0);
      assert_eq!(found[0].patched[0], 0);
      assert_eq!(ix.image.read(found[0].site - 1, 1), Some(&[0x74][..]));
   }
}
