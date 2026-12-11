//! The branch the `bypass-pin-prompt` tweak takes away. Pinning and unpinning
//! a message skip Discord's confirm dialog.
//!
//! Pinning or unpinning from a message's menu goes through one shared
//! function, the only one with panics in `chat/dialogs/pin_message_shared.rs`.
//! Its third argument says whether to act right away. It is copied to a
//! callee-saved register and tested with `test r, r; je confirm`: the fall
//! through boxes the pin toggle itself, and `confirm` builds the generic modal
//! from `chat/modal.rs` holding the pin message dialog. Windows 2.0.100825
//! has one copy, `test sil, sil; je short`.

use iced_x86::Mnemonic;

use crate::{
   Found,
   index::{
      Index,
      Isa,
      Native,
      Op,
      Step,
   },
   locate::CodePatch,
};

/// The steps decoded from the start of the shared function: its prologue,
/// the argument copies and the call building the message, then the test.
const HEAD: usize = 40;

/// The patch that pins and unpins without asking: the `je confirm` after
/// `test r, r` on the act-now argument becomes `jo`, which `test` leaves never
/// taken, so the shared function always takes the direct path. A short `je`
/// (`74`) becomes `jo` (`70`), a near one (`0F 84`) `0F 80`, one byte.
pub fn act_now(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the pin prompt is only located on x86-64".into());
   }
   let shared = ix
      .source("chat/dialogs/pin_message_shared.rs")
      .one("shared pin toggle")?;
   let modal = ix
      .source("chat/modal.rs")
      .iter()
      .map(|func| func.start)
      .collect::<Vec<_>>();
   if modal.is_empty() {
      return Err("no function panics in chat/modal.rs".into());
   }
   let steps = shared.steps();
   let flag = ix.isa.arg(2).ok_or("no third argument register")?;
   let head = &steps[..steps.len().min(HEAD)];
   let copy = head
      .iter()
      .find_map(|step| {
         match step.op {
            Op::Move { dst, src } if src == flag => Some(dst),
            _ => None,
         }
      })
      .ok_or_else(|| {
         format!("the shared pin toggle {shared:?} keeps no copy of its third argument")
      })?;
   let (skip, confirm) = head
      .windows(2)
      .find_map(|pair| {
         match pair[1].op {
            Op::Branch(target) if tests_self(ix, &pair[0], copy) => Some((&pair[1], target)),
            _ => None,
         }
      })
      .ok_or_else(|| {
         format!("the shared pin toggle {shared:?} never tests its act-now argument")
      })?;
   if !(skip.at < confirm && confirm < shared.end) {
      return Err(format!(
         "the act-now branch at {:#x} does not jump forward in the function",
         skip.at
      ));
   }
   let calls_modal = |range: std::ops::Range<usize>| {
      steps
         .iter()
         .filter(|step| range.contains(&step.at))
         .any(|step| matches!(step.op, Op::Call(callee) if modal.contains(&callee)))
   };
   if calls_modal(skip.at..confirm) || !calls_modal(confirm..shared.end) {
      return Err(format!(
         "the branch at {:#x} does not separate the direct toggle from the confirm modal",
         skip.at
      ));
   }
   let patch = match ix.image.read(skip.at, 2) {
      Some([0x74, _]) => CodePatch::at(ix, skip.at, &[0x70])?,
      Some([0x0F, 0x84]) => CodePatch::at(ix, skip.at + 1, &[0x80])?,
      _ => return Err(format!("the act-now branch at {:#x} is no je", skip.at)),
   };
   Ok(vec![patch])
}

/// Whether `step` is `test r, r` on the byte or wider register `reg`.
fn tests_self(ix: &Index<'_>, step: &Step, reg: u8) -> bool {
   if !matches!(step.native, Native::X86(Mnemonic::Test)) {
      return false;
   }
   let modrm = 0xC0 | (reg & 7) << 3 | (reg & 7);
   let len = usize::from(step.len);
   len >= 2 && ix.image.read(step.at + len - 2, 2) == Some(&[0x84, modrm][..])
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   act_now(ix).map(|patches| format!("{patches:x?}"))
}
