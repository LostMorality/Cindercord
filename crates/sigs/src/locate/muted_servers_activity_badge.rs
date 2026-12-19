//! The site the `muted-servers-activity-badge` tweak patches. Muted servers
//! keep their activity badge in the server list.
//!
//! The web original drops the mute test the guild media state store runs, so
//! a muted server still reports voice, video, streams and events. Natively
//! each server list guild keeps a packed media state that one selector
//! computes, and the folder badge (a callee of the loader of
//! `guild-folder-media-badge`) reads it from every guild in the folder and
//! hands it to a normalizer with a tail jump. The selector ends with a call
//! to the same normalizer.
//!
//! The selector opens with the guild's mute test, the one both server menus
//! (the loaders of `UNMUTE_SERVER`) call too. From 2.0.101321 one menu calls
//! it through a helper of its own, which reads the mute's end time after it,
//! so a menu's calls count with those of the helpers only it calls:
//!
//! ```text
//! call  is_guild_muted(settings, guild)
//! ..    zero the flags
//! test  al, al
//! jne   pack            ; every flag false
//! ```
//!
//! where `pack` is the tail that packs the flags and calls the normalizer.
//! The patch turns `test al, al` into `cmp al, al`, so the branch is never
//! taken and the selector runs on as for an unmuted server, the same as the
//! web plugin replacing `isMuted(..)` with `false`. Only the opcode byte
//! changes, which a thread runs old or new whole.

use std::collections::{
   HashMap,
   HashSet,
};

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
      folder_icon::MEDIA_BADGE,
   },
};

/// The string both server menus load for their unmute entry.
const UNMUTE: &[u8] = b"UNMUTE_SERVER";

/// Distinct server menus that must call a function for it to count as the
/// mute test.
const MENUS: usize = 2;

/// The most steps between the mute test's call and the `test al, al`.
const NEAR: usize = 12;

/// The furthest the guard's target sits before the normalizer call: the tail
/// that packs the flags.
const TAIL: usize = 0x100;

/// `test r/m8, r8` and `cmp r/m8, r8`, the same `ModRM` after them.
const TEST_RM8: u8 = 0x84;
const CMP_RM8: u8 = 0x38;

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   muted_media_state(ix).map(|patches| {
      patches
         .iter()
         .map(|patch| format!("{:#x}", patch.site))
         .collect::<Vec<_>>()
         .join(", ")
   })
}

/// The patch that keeps a muted server's media state.
pub fn muted_media_state(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   let guarded = guarded_selector(ix)?;
   Ok(vec![CodePatch::at(ix, guarded.guard, &[CMP_RM8])?])
}

/// The media state selector with the guild mute test it opens with.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Guarded {
   /// The selector's start.
   pub selector:  usize,
   /// The guild mute test, `fn(settings, guild) -> bool`.
   pub mute_test: usize,
   /// The `test al, al` after the mute test's call.
   pub guard:     usize,
}

/// The one media state selector whose guild mute test guards its tail.
pub(crate) fn guarded_selector(ix: &Index<'_>) -> Found<Guarded> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("muted server badge has an x86-64 locator only".to_owned());
   }
   let normalizers = normalizers(ix)?;
   let mute_tests = mute_tests(ix)?;
   let callers_of = |targets: &HashSet<usize>| {
      targets
         .iter()
         .flat_map(|&target| ix.call_sites(target))
         .filter_map(|site| ix.function(site).map(|func| func.start))
         .collect::<HashSet<usize>>()
   };
   let mut selectors = callers_of(&normalizers)
      .intersection(&callers_of(&mute_tests))
      .copied()
      .collect::<Vec<usize>>();
   selectors.sort_unstable();
   let mut guards = Vec::new();
   for start in selectors {
      let func = ix.func(start)?;
      guards.extend(
         guards_in(ix, &func.steps(), &normalizers, &mute_tests)
            .into_iter()
            .map(|(guard, mute_test)| Guarded {
               selector: start,
               mute_test,
               guard,
            }),
      );
   }
   match guards.as_slice() {
      [guarded] => Ok(*guarded),
      [] => Err("no guild mute test guards the media state selector".to_owned()),
      many => {
         Err(format!(
            "{} guild mute tests guard a media state selector: {:x?}",
            many.len(),
            many.iter().map(|guarded| guarded.guard).collect::<Vec<usize>>()
         ))
      },
   }
}

/// The functions a callee of a `guild-folder-media-badge` loader tail jumps
/// to: the media state normalizer the folder badge ends in.
fn normalizers(ix: &Index<'_>) -> Found<HashSet<usize>> {
   let loaders = ix.literal(MEDIA_BADGE).into_iter().collect::<Vec<_>>();
   if loaders.is_empty() {
      return Err("no guild media badge in this build".to_owned());
   }
   let mut callees = loaders
      .iter()
      .flat_map(crate::index::Func::calls)
      .collect::<Vec<usize>>();
   callees.sort_unstable();
   callees.dedup();
   let found = callees
      .into_iter()
      .filter_map(|callee| ix.function(callee).filter(|func| func.start == callee))
      .flat_map(|func| {
         func.steps().into_iter().filter_map(move |step| {
            match step.op {
               Op::Jump(target) if !(func.start..func.end).contains(&target) => Some(target),
               _ => None,
            }
         })
      })
      .collect::<HashSet<usize>>();
   if found.is_empty() {
      return Err("the guild media badge's callees make no tail jump".to_owned());
   }
   Ok(found)
}

/// The functions at least [`MENUS`] of the [`UNMUTE`] loaders call, directly
/// or through a helper no other function calls, among them the guild mute
/// test.
fn mute_tests(ix: &Index<'_>) -> Found<HashSet<usize>> {
   let mut menus = ix
      .literal(UNMUTE)
      .into_iter()
      .map(|menu| menu.start)
      .collect::<Vec<usize>>();
   menus.sort_unstable();
   menus.dedup();
   if menus.len() < MENUS {
      return Err(format!(
         "{} server menus load {}, expected at least {MENUS}",
         menus.len(),
         String::from_utf8_lossy(UNMUTE)
      ));
   }
   let mut counts = HashMap::<usize, usize>::new();
   for menu in menus {
      let direct = ix.func(menu)?.calls();
      let mut callees = direct.clone();
      for &helper in &direct {
         let only_menu = ix.function(helper).is_some_and(|func| func.start == helper)
            && ix.call_sites(helper).iter().all(|&site| {
               ix.function(site).is_some_and(|caller| caller.start == menu)
            });
         if only_menu && let Ok(helper) = ix.func(helper) {
            callees.extend(helper.calls());
         }
      }
      callees.sort_unstable();
      callees.dedup();
      for callee in callees {
         *counts.entry(callee).or_default() += 1;
      }
   }
   Ok(counts
      .into_iter()
      .filter(|&(_, count)| count >= MENUS)
      .map(|(callee, _)| callee)
      .collect())
}

/// The `test al, al` sites in `steps` that follow a call to a mute test and
/// feed a `jne` into the tail ending in a normalizer call, each with the mute
/// test.
fn guards_in(
   ix: &Index<'_>,
   steps: &[Step],
   normalizers: &HashSet<usize>,
   mute_tests: &HashSet<usize>,
) -> Vec<(usize, usize)> {
   let packs = steps
      .iter()
      .filter_map(|step| {
         match step.op {
            Op::Call(target) | Op::Jump(target) if normalizers.contains(&target) => Some(step.at),
            _ => None,
         }
      })
      .collect::<Vec<usize>>();
   let mut found = Vec::new();
   for (at, step) in steps.iter().enumerate() {
      let Op::Call(mute_test) = step.op else {
         continue;
      };
      if !mute_tests.contains(&mute_test) {
         continue;
      }
      let window = &steps[at + 1..steps.len().min(at + 1 + NEAR)];
      let Some(test) = window.iter().position(|step| {
         matches!(step.op, Op::Call(_) | Op::Jump(_) | Op::Branch(_) | Op::Ret)
            || tests_al(ix, step)
      }) else {
         continue;
      };
      let (Some(check), Some(branch)) = (window.get(test), window.get(test + 1)) else {
         continue;
      };
      if !tests_al(ix, check) {
         continue;
      }
      let Op::Branch(target) = branch.op else {
         continue;
      };
      if decode(ix, branch).map(|insn| insn.mnemonic()) != Some(Mnemonic::Jne) {
         continue;
      }
      if packs
         .iter()
         .any(|&pack| target > branch.at && target < pack && pack - target <= TAIL)
      {
         found.push((check.at, mute_test));
      }
   }
   found
}

/// Whether `step` is `test al, al`, encoded `84 C0`.
fn tests_al(ix: &Index<'_>, step: &Step) -> bool {
   step.len == 2
      && ix.image.read(step.at, 1) == Some(&[TEST_RM8][..])
      && decode(ix, step).is_some_and(|insn| {
         insn.mnemonic() == Mnemonic::Test
            && insn.op0_kind() == OpKind::Register
            && insn.op1_kind() == OpKind::Register
            && insn.op0_register() == Register::AL
            && insn.op1_register() == Register::AL
      })
}

fn decode(ix: &Index<'_>, step: &Step) -> Option<Instruction> {
   let code = ix.image.read(step.at, usize::from(step.len))?;
   Some(Decoder::with_ip(64, code, step.at as u64, DecoderOptions::NONE).decode())
}
