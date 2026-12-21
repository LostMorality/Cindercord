//! The branch the `bypass-pin-prompt` tweak takes away. Pinning and unpinning
//! a message skip Discord's confirm dialog.
//!
//! Pinning or unpinning from a message's menu goes through one shared
//! function, the only one with panics in `chat/dialogs/pin_message_shared.rs`.
//! Its third argument says whether to act right away. It is copied to a
//! callee-saved register and tested with `test r, r; je confirm`: the fall
//! through boxes the pin toggle itself, and `confirm` builds the generic modal
//! from `chat/modal.rs` holding the pin message dialog. Windows 2.0.100825
//! has one copy, `test sil, sil; je short`, and the message menu a second
//! copy without panics, `test r12b, r12b; je short`.

use iced_x86::Mnemonic;

use crate::{
   Found,
   index::{
      Func,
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
const HEAD: usize = 64;

/// The same for the other copies, whose message lookup runs first.
const COPY_HEAD: usize = 96;

/// Callers above this mark a direct path callee as a shared helper, not the
/// pin toggle the copies call.
const TOGGLE_CALLERS: usize = 6;

/// The patch that pins and unpins without asking:
///
/// the `je confirm` after
/// `test r, r` on the act-now argument becomes `jo`, which `test` leaves never
/// taken, so the shared function always takes the direct path. A short `je`
/// (`74`) becomes `jo` (`70`), a near one (`0F 84`) `0F 80`, one byte.
///
/// The message menu reaches the toggle through a second copy of the branch
/// with no panic of its own, which builds the modal one call deeper. Every
/// other caller of the direct path's toggle that tests its third argument
/// the same way is patched too.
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
   let (patch, direct) = branch(ix, &shared, &modal, HEAD, false)?;
   let mut patches = vec![patch];
   let mut seen = vec![shared.start];
   for toggle in direct {
      let sites = ix.call_sites(toggle);
      if sites.len() > TOGGLE_CALLERS {
         continue;
      }
      for func in ix.funcs(sites).iter() {
         if seen.contains(&func.start) {
            continue;
         }
         seen.push(func.start);
         if let Ok((patch, _)) = branch(ix, func, &modal, COPY_HEAD, true) {
            patches.push(patch);
         }
      }
   }
   Ok(patches)
}

/// The `je confirm` in `func` and the callees of its direct path. With
/// `deep`, the confirm path may build the modal through one callee.
fn branch(
   ix: &Index<'_>,
   func: &Func<'_>,
   modal: &[usize],
   head: usize,
   deep: bool,
) -> Found<(CodePatch, Vec<usize>)> {
   let steps = func.steps();
   let flag = ix.isa.arg(2).ok_or("no third argument register")?;
   let head = &steps[..steps.len().min(head)];
   let copy = head
      .iter()
      .find_map(|step| {
         match step.op {
            Op::Move { dst, src } if src == flag => Some(dst),
            _ => byte_copy(ix, step).and_then(|(dst, src)| (src == flag).then_some(dst)),
         }
      })
      .ok_or_else(|| format!("the pin toggle {func:?} keeps no copy of its third argument"))?;
   let (skip, confirm) = head
      .windows(2)
      .find_map(|pair| {
         match pair[1].op {
            Op::Branch(target) if tests_self(ix, &pair[0], copy) => Some((&pair[1], target)),
            _ => None,
         }
      })
      .ok_or_else(|| format!("the pin toggle {func:?} never tests its act-now argument"))?;
   if !(skip.at < confirm && confirm < func.end) {
      return Err(format!(
         "the act-now branch at {:#x} does not jump forward in the function",
         skip.at
      ));
   }
   let builds_modal = |callee: usize| {
      modal.contains(&callee)
         || deep
            && ix
               .func(callee)
               .is_ok_and(|inner| inner.calls().iter().any(|at| modal.contains(at)))
   };
   let callees = |range: std::ops::Range<usize>| {
      steps
         .iter()
         .filter(|step| range.contains(&step.at))
         .filter_map(|step| {
            match step.op {
               Op::Call(callee) => Some(callee),
               _ => None,
            }
         })
         .collect::<Vec<usize>>()
   };
   let direct = callees(skip.at..confirm);
   if direct.iter().any(|&callee| builds_modal(callee))
      || !callees(confirm..func.end)
         .iter()
         .any(|&callee| builds_modal(callee))
   {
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
   Ok((patch, direct))
}

/// The registers of a `mov dst8, src8` with a REX prefix, `REX 88 /r`.
fn byte_copy(ix: &Index<'_>, step: &Step) -> Option<(u8, u8)> {
   match *ix.image.read(step.at, usize::from(step.len))? {
      [rex, 0x88, modrm] if rex & 0xF0 == 0x40 && modrm >> 6 == 3 => {
         Some(((rex & 1) << 3 | modrm & 7, (rex >> 2 & 1) << 3 | modrm >> 3 & 7))
      },
      _ => None,
   }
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
