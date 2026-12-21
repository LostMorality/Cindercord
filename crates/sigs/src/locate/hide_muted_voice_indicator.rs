//! The site the `hide-muted-voice-indicator` tweak hooks. Muted voice
//! channels no longer light up their server's activity badge.
//!
//! The web original leaves channels the user muted out of the guild media
//! state: voice states, streams and embedded activities. Natively the media
//! state selector ([`super::muted_servers_activity_badge`]) already skips
//! muted channels for voice and streams. For each voice state it runs:
//!
//! ```text
//! mov   rcx, ctx
//! mov   rdx, channel
//! call  can_view               ; fn(ctx, channel) -> bool
//! test  al, al
//! je    next
//! mov   rcx, ctx
//! mov   rdx, channel
//! call  is_channel_muted       ; fn(ctx, channel) -> bool
//! test  al, al
//! jne   next
//! ```
//!
//! once for the voice flags and once for the stream flag. The selector's
//! embedded activity lookup, a callee of it, takes the first activity whose
//! channel passes `can_view` alone, so an activity in a muted channel still
//! lights the badge. The hook redirects that lookup's `can_view` call to a
//! test that also fails for muted channels, with the selector's own
//! `is_channel_muted`.
//!
//! `is_channel_muted` is told apart from other tests by calling everything
//! the guild mute test the selector opens with calls: the clock and the guild
//! settings lookup.

use std::collections::HashMap;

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
      Op,
      Step,
   },
   locate::muted_servers_activity_badge,
};

/// The calls in the selector that pair `can_view` and `is_channel_muted`:
/// one for the voice flags and one for the stream flag.
const PAIRS: usize = 2;

/// The most steps back from a channel test's call to its argument moves.
const ARG_REACH: usize = 12;

/// The most steps between the `can_view` call and the `is_channel_muted` call
/// of a pair: the test, the branch and the two argument moves.
const PAIR_GAP: usize = 8;

/// The embedded activity lookup's `can_view` call and the tests it uses.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct ActivityGate {
   /// The `call can_view` in the embedded activity lookup.
   pub site:  usize,
   /// `fn(ctx, channel) -> bool`, whether the user can see the channel.
   pub view:  usize,
   /// `fn(ctx, channel) -> bool`, whether the user muted the channel.
   pub muted: usize,
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   activity_gate(ix).map(|gate| format!("{gate:x?}"))
}

/// The embedded activity lookup's channel test and the selector's channel
/// mute test.
pub fn activity_gate(ix: &Index<'_>) -> Found<ActivityGate> {
   let guarded = muted_servers_activity_badge::guarded_selector(ix)?;
   let selector = ix.func(guarded.selector)?;
   let steps = selector.steps();
   let (view, muted) = channel_tests(ix, &steps)?;
   let settings_lookups = ix
      .func(guarded.mute_test)?
      .steps()
      .into_iter()
      .filter_map(|step| match step.op {
         Op::Call(target) => Some(target),
         _ => None,
      })
      .collect::<Vec<usize>>();
   let muted_calls = ix.func(muted)?.calls();
   if settings_lookups.is_empty()
      || !settings_lookups
         .iter()
         .all(|callee| muted_calls.contains(callee))
   {
      return Err(format!(
         "{muted:#x} does not read the guild settings the guild mute test {:#x} reads",
         guarded.mute_test
      ));
   }
   let mut callees = selector.calls();
   callees.sort_unstable();
   callees.dedup();
   let mut sites = Vec::new();
   for callee in callees {
      if callee == view || callee == muted {
         continue;
      }
      let Ok(func) = ix.func(callee) else {
         continue;
      };
      if func.start != callee {
         continue;
      }
      let calls = func.calls();
      if calls.contains(&muted) {
         continue;
      }
      let views = func
         .steps()
         .into_iter()
         .filter(|step| matches!(step.op, Op::Call(target) if target == view))
         .collect::<Vec<Step>>();
      if let [step] = views[..] {
         sites.push((callee, step.at));
      }
   }
   let [(lookup, site)] = sites[..] else {
      return Err(format!(
         "{} selector callees test a channel with {view:#x} alone, expected 1: {sites:x?}",
         sites.len()
      ));
   };
   if ix.call_sites(lookup).iter().any(|&caller| {
      ix.function(caller)
         .is_none_or(|func| func.start != guarded.selector)
   }) {
      return Err(format!(
         "the embedded activity lookup {lookup:#x} has callers besides the selector"
      ));
   }
   Ok(ActivityGate { site, view, muted })
}

/// `(can_view, is_channel_muted)`: the two functions the selector calls back
/// to back [`PAIRS`] times, both with its context and the same channel, the
/// second only when the first returned true.
fn channel_tests(ix: &Index<'_>, steps: &[Step]) -> Found<(usize, usize)> {
   let mut into = HashMap::<usize, Vec<usize>>::new();
   for (at, step) in steps.iter().enumerate() {
      if let Op::Branch(target) | Op::Jump(target) = step.op {
         into.entry(target).or_default().push(at);
      }
   }
   let flow = Flow { ix, steps, into };
   let mut pairs = Vec::new();
   for (at, step) in steps.iter().enumerate() {
      let Op::Call(first) = step.op else {
         continue;
      };
      let window = &steps[at + 1..steps.len().min(at + 1 + PAIR_GAP)];
      let Some(next) = window.iter().position(|step| matches!(step.op, Op::Call(_))) else {
         continue;
      };
      let Op::Call(second) = window[next].op else {
         continue;
      };
      let between = &window[..next];
      let tested = between.iter().any(|step| tests_al(ix, step));
      let skipped = between.iter().any(|step| {
         matches!(step.op, Op::Branch(_))
            && decode_mnemonic(ix, step) == Some(Mnemonic::Je)
      });
      let same_args = same_arguments(&flow, at, at + 1 + next);
      if first != second && tested && skipped && same_args {
         pairs.push((first, second));
      }
   }
   pairs.sort_unstable();
   let mut counted = pairs.clone();
   counted.dedup();
   let found = counted
      .into_iter()
      .filter(|pair| pairs.iter().filter(|other| *other == pair).count() == PAIRS)
      .collect::<Vec<(usize, usize)>>();
   match found[..] {
      [pair] => Ok(pair),
      _ => Err(format!(
         "{} channel test pairs are called {PAIRS} times in the selector: {found:x?}",
         found.len()
      )),
   }
}

/// Whether `rcx` and `rdx` reach the calls at `steps[first]` and
/// `steps[second]` from the same registers or frame slots. A build compiled
/// for speed keeps the context in a frame slot and loads it a few steps early.
fn same_arguments(flow: &Flow<'_, '_>, first: usize, second: usize) -> bool {
   let sources = flow.trace(first, [None; 2], true);
   sources.is_some() && sources == flow.trace(second, [None; 2], true)
}

/// A function's steps with the branches into each address.
struct Flow<'ix, 'a> {
   ix:    &'a Index<'ix>,
   steps: &'a [Step],
   into:  HashMap<usize, Vec<usize>>,
}

impl Flow<'_, '_> {
   /// Where a `mov` in the [`ARG_REACH`] steps before `steps[end]` set `rcx`
   /// and `rdx` from, adding to `found`, when nothing else writes them after
   /// it and nothing calls. Where a branch lands on the way, every path into
   /// that step must set them the same way, followed once when `follow`.
   fn trace(
      &self,
      end: usize,
      mut found: [Option<Source>; 2],
      follow: bool,
   ) -> Option<[Source; 2]> {
      for index in (end.saturating_sub(ARG_REACH)..end).rev() {
         let step = &self.steps[index];
         if matches!(step.op, Op::Call(_)) {
            return None;
         }
         let code = self.ix.image.read(step.at, usize::from(step.len))?;
         let insn = Decoder::with_ip(64, code, step.at as u64, DecoderOptions::NONE).decode();
         let slot = match insn.op0_register().full_register() {
            _ if insn.op0_kind() != OpKind::Register => None,
            _ if matches!(insn.mnemonic(), Mnemonic::Cmp | Mnemonic::Test) => None,
            Register::RCX => Some(0),
            Register::RDX => Some(1),
            _ => None,
         };
         if let Some(slot) = slot
            && found[slot].is_none()
         {
            if insn.mnemonic() != Mnemonic::Mov || insn.op0_register().size() != 8 {
               return None;
            }
            found[slot] = Some(Source::of(&insn)?);
         }
         if let [Some(rcx), Some(rdx)] = found {
            return Some([rcx, rdx]);
         }
         if let Some(jumps) = self.into.get(&step.at) {
            return follow.then(|| self.join(index, jumps, found)).flatten();
         }
      }
      None
   }

   /// The sources every path into `steps[index]` agrees on: the branches in
   /// `jumps` and the step before unless it jumps or returns.
   fn join(
      &self,
      index: usize,
      jumps: &[usize],
      found: [Option<Source>; 2],
   ) -> Option<[Source; 2]> {
      let falls = index
         .checked_sub(1)
         .is_some_and(|prev| !matches!(self.steps[prev].op, Op::Jump(_) | Op::Ret));
      let mut paths = jumps
         .iter()
         .map(|&jump| self.trace(jump, found, false))
         .collect::<Option<Vec<_>>>()?;
      if falls {
         paths.push(self.trace(index, found, false)?);
      }
      let first = *paths.first()?;
      paths.iter().all(|path| *path == first).then_some(first)
   }
}

/// Where an argument `mov` reads from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
   Reg(Register),
   /// A slot of the frame, `rbp` or `rsp` plus this.
   Frame(Register, u64),
}

impl Source {
   fn of(insn: &Instruction) -> Option<Self> {
      match insn.op1_kind() {
         OpKind::Register => Some(Self::Reg(insn.op1_register())),
         OpKind::Memory
            if matches!(insn.memory_base(), Register::RBP | Register::RSP)
               && insn.memory_index() == Register::None =>
         {
            Some(Self::Frame(insn.memory_base(), insn.memory_displacement64()))
         },
         _ => None,
      }
   }
}

/// Whether `step` is `test al, al`.
fn tests_al(ix: &Index<'_>, step: &Step) -> bool {
   let Some(code) = ix.image.read(step.at, usize::from(step.len)) else {
      return false;
   };
   let insn = Decoder::with_ip(64, code, step.at as u64, DecoderOptions::NONE).decode();
   insn.mnemonic() == Mnemonic::Test
      && insn.op0_kind() == OpKind::Register
      && insn.op1_kind() == OpKind::Register
      && insn.op0_register() == Register::AL
      && insn.op1_register() == Register::AL
}

/// The mnemonic of the instruction at `step`.
fn decode_mnemonic(ix: &Index<'_>, step: &Step) -> Option<Mnemonic> {
   let code = ix.image.read(step.at, usize::from(step.len))?;
   Some(Decoder::with_ip(64, code, step.at as u64, DecoderOptions::NONE).decode().mnemonic())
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
   fn locates_the_activity_channel_test_on_the_build() {
      let Ok(path) = std::env::var("SUNBIRD_DISCORD_EXE") else {
         return;
      };
      let data = std::fs::read(&path).unwrap();
      let parsed = BinaryFile::parse(&path, &data).unwrap();
      let ix = Index::new(parsed.image(), Isa::X86_64 { win64: true });
      let gate = super::activity_gate(&ix).unwrap();
      println!("{gate:x?}");
      assert_ne!(gate.view, gate.muted);
      assert_eq!(ix.image.read(gate.site, 1), Some(&[0xE8][..]));
   }
}
