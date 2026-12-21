//! The startup redirect to Quests the `no-quests-on-startup` tweak turns off.
//!
//! When the workspace opens with nothing to restore (no route, no pending
//! channel, DM or deep link), it asks a quest campaign gate whether this
//! session goes to the Quest Home instead of where it would land. The gate
//! answers `false` past the campaign's end and otherwise looks the account up
//! in the campaign experiment (`2026-09-hexagon-campaign-client` on Windows
//! 2.0.100825) with the location `SessionRedirector`. On `true` the workspace
//! pushes the quest route.
//!
//! The caller loads `SessionRedirector` as the gate's argument, calls it and
//! tests `test al, al; je skip`, where `skip` returns without redirecting.
//!
//! 2.0.101966 dropped the redirect along with the campaign's own module, so
//! there is nothing to turn off.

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

/// The location the gate is asked about.
const LOCATION: &[u8] = b"SessionRedirector";
/// The module of the campaign, in the type names of a build that has it.
const MODULE: &[u8] = b"hexagon_campaign::";
/// What every campaign experiment's name holds, which the gate loads.
const CAMPAIGN: &[u8] = b"-campaign";
/// The most instructions between loading the location and calling the gate.
const TO_CALL: usize = 6;
/// How far before the location the literal holding it may start.
const LITERAL_REACH: usize = 64;
/// How many bytes of each string the gate loads are searched for the
/// campaign's name.
const NAME_BYTES: usize = 48;
/// `test al, al`.
const TEST_AL: [u8; 2] = [0x84, 0xC0];

/// The one patch that keeps the workspace where it would land: the caller's
/// `je skip` after the gate becomes an unconditional jump.
///
/// A short `je`
/// (`74`) becomes `jmp short` (`EB`), a near one (`0F 84 rel32`) `nop; jmp
/// rel32` (`90 E9`), which ends where the `je` did, so its displacement
/// stays.
///
/// None on a build without the campaign, which never redirects.
pub fn startup_redirect(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the startup quest redirect is only located on x86-64".into());
   }
   let hits = ix.text(LOCATION);
   if hits.is_empty() && ix.text(MODULE).is_empty() {
      return Ok(Vec::new());
   }
   let [hit] = hits[..] else {
      return Err(format!(
         "{} copies of the {:?} location",
         hits.len(),
         String::from_utf8_lossy(LOCATION)
      ));
   };
   let caller = ix.literal(LOCATION).one("startup quest redirect")?;
   let steps = caller.steps();
   // The closest start at or before the location is its literal's, the
   // others loads of the data before it.
   let near = |step: &Step| {
      match step.op {
         Op::Addr { target, .. } if target <= hit && hit - target < LITERAL_REACH => Some(target),
         _ => None,
      }
   };
   let start = steps
      .iter()
      .filter_map(near)
      .max()
      .ok_or_else(|| format!("{caller:?} never loads the redirect location"))?;
   let load = steps
      .iter()
      .position(|step| near(step) == Some(start))
      .ok_or_else(|| format!("{caller:?} never loads the redirect location"))?;
   let (call, gate) = steps[load + 1..]
      .iter()
      .take(TO_CALL)
      .enumerate()
      .find_map(|(at, step)| {
         match step.op {
            Op::Call(target) => Some((load + 1 + at, target)),
            _ => None,
         }
      })
      .ok_or_else(|| format!("no gate call after the redirect location in {caller:?}"))?;
   if !is_campaign_gate(ix, gate) {
      return Err(format!(
         "{gate:#x} is not a quest campaign gate"
      ));
   }
   let skip = skip_branch(ix, &steps[call + 1..])
      .ok_or_else(|| format!("no `test al, al; je` after the gate call in {caller:?}"))?;
   let patched: &[u8] = match ix.image.read(skip.at, 2) {
      Some([0x74, _]) => &[0xEB],
      Some([0x0F, 0x84]) => &[0x90, 0xE9],
      bytes => return Err(format!("unexpected `je` bytes {bytes:x?} at {:#x}", skip.at)),
   };
   Ok(vec![CodePatch::whole(ix, skip.at, patched)?])
}

/// Whether `gate` loads a quest campaign experiment's name.
fn is_campaign_gate(ix: &Index<'_>, gate: usize) -> bool {
   let Ok(func) = ix.func(gate) else {
      return false;
   };
   func.steps().iter().any(|step| {
      let Op::Addr { target, .. } = step.op else {
         return false;
      };
      ix.image
         .read(target, NAME_BYTES)
         .is_some_and(|bytes| bytes.windows(CAMPAIGN.len()).any(|window| window == CAMPAIGN))
   })
}

/// The `je` right after `test al, al` that opens `after`.
fn skip_branch(ix: &Index<'_>, after: &[Step]) -> Option<Step> {
   let [test, je, ..] = after else {
      return None;
   };
   let tested = matches!(test.native, Native::X86(Mnemonic::Test))
      && ix.image.read(test.at, 2) == Some(&TEST_AL[..]);
   let branches = matches!(je.native, Native::X86(Mnemonic::Je)) && matches!(je.op, Op::Branch(_));
   (tested && branches).then_some(*je)
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   startup_redirect(ix).map(|patches| {
      if patches.is_empty() {
         "not needed on this build: nothing redirects to Quests".into()
      } else {
         format!("{patches:x?}")
      }
   })
}
