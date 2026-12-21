//! The welcome cover's timer, which the `no-onboarding-delay` tweak zeroes.
//!
//! Joining a server with onboarding opens `OnboardingPage` on its welcome
//! cover, "Welcome to {guildName}" over "Let's customize your experience".
//! An async block in `nav/member/onboarding.rs` waits on a 3-second
//! `BackgroundExecutor::timer` and then updates the page through a closure
//! that calls the page's step advance, which moves it off the cover to the
//! first question. A zero `Duration` makes gpui hand back a ready task, so the
//! update runs on the block's first poll.

use std::collections::HashSet;

use iced_x86::Mnemonic;

use crate::{
   Found,
   index::{
      Func,
      Index,
      Native,
      Op,
      Reg,
      Step,
   },
   locate::CodePatch,
   one,
};

const SUBTITLE: &[u8] = b"ONBOARDING_COVER_WELCOME_SUBTITLE";
/// The page's file, and where 101989 moved it.
const SOURCES: [&str; 2] = ["nav/member/onboarding.rs", "onboarding-view/src/onboarding_flow.rs"];
/// The cover's wait in whole seconds.
const SECONDS: u8 = 3;
/// The most steps between the seconds argument and the timer call. Windows
/// 2.0.100825 has one, the nanoseconds' `xor`.
const NEAR: usize = 4;
/// The most call sites a page helper the page's render shares with the step
/// advance has. Generic glue both reach has thousands.
const PRIVATE: usize = 12;
/// The largest closure a vtable the block loads may describe.
const CLOSURE: usize = 0x1000;

/// The patch turning the welcome cover's 3-second wait into none, `03` to
/// `00` in the seconds argument of its timer call.
///
/// Two blocks in `nav/member/onboarding.rs` wait 3 seconds. The cover's is the
/// one whose update closure reaches the step advance, which shares helpers
/// with the page's render that nothing else calls, like the page's step list.
/// The render is the one caller of the cover's builder, the function that
/// loads `ONBOARDING_COVER_WELCOME_SUBTITLE`.
///
/// - x86-64 Windows passes the seconds as `push 3; pop r8`, whose immediate
///   byte becomes `0`. A `mov` of the seconds has its low immediate byte zeroed
///   instead.
pub fn cover_delay(ix: &Index<'_>) -> Found<CodePatch> {
   let cover = ix.literal(SUBTITLE).one("onboarding cover")?;
   let page = cover.callers().one("onboarding page render")?;
   let private = page
      .calls()
      .into_iter()
      .filter(|&callee| callee != cover.start && ix.call_sites(callee).len() <= PRIVATE)
      .collect::<HashSet<usize>>();
   if private.is_empty() {
      return Err(format!(
         "onboarding page render {page:?} calls no page helper"
      ));
   }
   let secs = ix
      .isa
      .slot_arg(1)
      .ok_or("no register for the timer's seconds")?;
   let nanos = ix
      .isa
      .slot_arg(2)
      .ok_or("no register for the timer's nanoseconds")?;
   let sites = SOURCES
      .iter()
      .flat_map(|source| ix.source(source).iter().map(|func| func.start).collect::<Vec<_>>())
      .filter_map(|start| ix.func(start).ok())
      .flat_map(|func| {
         let steps = func.steps();
         timer_sites(&steps, secs, nanos)
            .into_iter()
            .filter(|&(_, call)| advances(ix, &steps[call..], &private))
            .map(|(seconds, _)| (steps[seconds], seconds.checked_sub(1).map(|at| steps[at])))
            .collect::<Vec<_>>()
      })
      .collect::<Vec<_>>();
   let (seconds, before) = one("onboarding cover timer", &sites)?;
   zero_seconds(ix, seconds, before)
}

/// The steps that set the seconds to [`SECONDS`] with the nanoseconds zero
/// before a call, each with the call's step.
fn timer_sites(steps: &[Step], secs: Reg, nanos: Reg) -> Vec<(usize, usize)> {
   steps
      .iter()
      .enumerate()
      .filter(|(_, step)| matches!(step.op, Op::Imm { reg, value } if reg == secs && value == u64::from(SECONDS)))
      .filter_map(|(at, _)| {
         let window = &steps[at.saturating_sub(NEAR)..(at + 1 + NEAR).min(steps.len())];
         let zeroed = window
            .iter()
            .any(|step| matches!(step.op, Op::Imm { reg, value: 0 } if reg == nanos));
         let call = steps[at + 1..(at + 1 + NEAR).min(steps.len())]
            .iter()
            .position(|step| matches!(step.op, Op::Call(_)))
            .map(|offset| at + 1 + offset)?;
         let kept = steps[at + 1..call]
            .iter()
            .all(|step| step.writes & (1 << secs) == 0);
         (zeroed && kept).then_some((at, call))
      })
      .collect()
}

/// Whether a closure vtable loaded in `after` reaches, within two calls of
/// its methods, a function that calls one of the page's `private` helpers.
fn advances(ix: &Index<'_>, after: &[Step], private: &HashSet<usize>) -> bool {
   let mut reached = after
      .iter()
      .filter_map(|step| {
         match step.op {
            Op::Addr { target, .. } => Some(target),
            _ => None,
         }
      })
      .flat_map(|vtable| methods(ix, vtable))
      .collect::<Vec<usize>>();
   for _ in 0..2 {
      let next = reached
         .iter()
         .filter_map(|&start| ix.func(start).ok())
         .flat_map(|func: Func<'_>| func.calls())
         .collect::<Vec<usize>>();
      reached.extend(next);
      reached.sort_unstable();
      reached.dedup();
   }
   reached.iter().any(|&start| {
      ix.func(start)
         .is_ok_and(|func| func.calls().iter().any(|callee| private.contains(callee)))
   })
}

/// The methods of the closure vtable at `vtable`, `[drop, size, align]` then
/// code, or none when it is no such vtable. Windows' `call_once` shims are
/// bare jumps without unwind info and drop out, the method after them is the
/// body itself.
fn methods(ix: &Index<'_>, vtable: usize) -> Vec<usize> {
   let image = ix.image;
   let width = image.pointer_width;
   let (Some(drop_fn), Some(size), Some(align)) = (
      image.read_usize(vtable),
      image.read_usize(vtable + width),
      image.read_usize(vtable + 2 * width),
   ) else {
      return Vec::new();
   };
   if !(drop_fn == 0 || image.is_function(drop_fn))
      || !(1..=CLOSURE).contains(&size)
      || !align.is_power_of_two()
      || align > 64
   {
      return Vec::new();
   }
   (3..6)
      .map_while(|slot| image.read_usize(vtable + slot * width))
      .filter(|&method| image.is_function(method))
      .collect()
}

/// The patch zeroing the seconds `seconds` sets, from `push imm8` before a
/// `pop` or a `mov`'s immediate.
fn zero_seconds(ix: &Index<'_>, seconds: Step, before: Option<Step>) -> Found<CodePatch> {
   let at = seconds.at;
   match seconds.native {
      Native::X86(Mnemonic::Pop) => {
         let push = before
            .filter(|step| ix.image.read(step.at, 2) == Some(&[0x6A, SECONDS][..]))
            .ok_or_else(|| format!("no push {SECONDS} before the pop at {at:#x}"))?;
         CodePatch::at(ix, push.at + 1, &[0])
      },
      Native::X86(Mnemonic::Mov) => {
         let len = usize::from(seconds.len);
         let imm = at + len - 4;
         if ix.image.read(imm, 4) != Some(&[SECONDS, 0, 0, 0][..]) {
            return Err(format!("the mov at {at:#x} holds no 32-bit {SECONDS}"));
         }
         CodePatch::at(ix, imm, &[0])
      },
      native => {
         Err(format!(
            "the cover timer's seconds at {at:#x} are set by {native:?}"
         ))
      },
   }
}
