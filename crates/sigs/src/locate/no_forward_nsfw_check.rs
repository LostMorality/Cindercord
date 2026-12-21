//! The NSFW refusals the `no-forward-nsfw-check` tweak lets through.
//!
//! Before a forward goes out, and for every destination the forward picker
//! lists, the client asks a checker why the message may not go there. The
//! checker answers a reason byte (`0` NSFW not allowed, `1` age restricted,
//! `2` attachments disabled, ... `0xFF` none), and the picker greys the row
//! out with the reason's text while the send path refuses the forward.
//!
//! The checker looks an experiment up under the location
//! `getDestinationIsUnavailable`. Before that it asks one `is_nsfw(channel)`
//! helper about the source and the destination and refuses twice with reason
//! `0`:
//!
//! - `mov ecx, eax; xor cl, 1; or cl, bpl; xor edx, edx; mov eax, 0; cmp cl,
//!   1; jne refuse` when the source is NSFW and the destination is not.
//! - `mov ecx, eax; xor edx, edx; mov eax, 0; test cl, cl; jne refuse` when
//!   the source is NSFW and the destination is no channel the client knows.
//!
//! `edx` is the reason and `eax` the answer the refusal returns. The helper
//! is called from the checker alone. Windows 2.0.100825 keeps one checker
//! with both refusals; the age-restricted check after them stays, as in
//! Equicord's `BetterForwards`.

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

/// The location the checker's experiment is asked about.
const LOCATION: &[u8] = b"getDestinationIsUnavailable";
/// The steps between the helper call and its refusal's `jne`.
const REACH: usize = 8;
/// The refusals each checker holds.
const REFUSALS: usize = 2;

/// The patches that let a forward through whatever the source's NSFW flag:
///
/// each refusal's `jne` becomes `jo`. `cmp cl, 1` on a bool and `test cl, cl`
/// both leave the overflow flag clear, so the branch is never taken. A near
/// `jne` (`0F 85`) becomes `0F 80`, a short one (`75`) `70`, one byte each.
pub fn refusals(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the forward NSFW check is only located on x86-64".into());
   }
   let mut found = Vec::new();
   for func in ix.literal(LOCATION).iter() {
      if let Some(patches) = checker(ix, func.start, func.end, &func.steps())? {
         found.push((func.start, patches));
      }
   }
   match found.as_slice() {
      [] => Err("no forward checker with both NSFW refusals names its location".into()),
      [(_, patches)] => Ok(patches.clone()),
      many => {
         Err(format!(
            "{} forward checkers name their location: {:#x?}",
            many.len(),
            many.iter().map(|(start, _)| *start).collect::<Vec<_>>()
         ))
      },
   }
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   refusals(ix).map(|patches| format!("{} refusals: {patches:x?}", patches.len()))
}

/// The refusal patches when `steps`, the function `start..end`, is the
/// checker: [`REFUSALS`] refusals behind calls to one helper that nothing
/// outside the function calls.
fn checker(ix: &Index<'_>, start: usize, end: usize, steps: &[Step]) -> Found<Option<Vec<CodePatch>>> {
   let hits = (0..steps.len())
      .filter_map(|at| refusal(ix, steps, at))
      .collect::<Vec<_>>();
   let Some(&(helper, _)) = hits.first() else {
      return Ok(None);
   };
   if hits.len() != REFUSALS || hits.iter().any(|&(callee, _)| callee != helper) {
      return Ok(None);
   }
   if ix
      .call_sites(helper)
      .iter()
      .any(|site| !(start..end).contains(site))
   {
      return Ok(None);
   }
   hits
      .into_iter()
      .map(|(_, jne)| {
         match ix.image.read(jne, 2) {
            Some([0x0F, 0x85]) => CodePatch::at(ix, jne + 1, &[0x80]),
            Some([0x75, _]) => CodePatch::at(ix, jne, &[0x70]),
            _ => Err(format!("the refusal at {jne:#x} is no jne")),
         }
      })
      .collect::<Found<Vec<_>>>()
      .map(Some)
}

/// The helper called at `steps[at]` and the `jne` of the refusal right
/// behind it: `xor edx, edx; mov eax, 0; cmp cl, 1 | test cl, cl; jne`,
/// reached without another call or branch.
fn refusal(ix: &Index<'_>, steps: &[Step], at: usize) -> Option<(usize, usize)> {
   let Op::Call(helper) = steps[at].op else {
      return None;
   };
   let bytes = |step: &Step| ix.image.read(step.at, step.len.into());
   let tail = steps.get(at + 1..steps.len().min(at + 1 + REACH))?;
   let clear = tail
      .iter()
      .position(|step| bytes(step) == Some(&[0x31, 0xD2][..]))?;
   if tail[..clear]
      .iter()
      .any(|step| matches!(step.op, Op::Call(_) | Op::Jump(_) | Op::Branch(_)))
   {
      return None;
   }
   let [zero, test, jne] = tail.get(clear + 1..clear + 4)? else {
      return None;
   };
   let shaped = bytes(zero) == Some(&[0xB8, 0, 0, 0, 0][..])
      && matches!(bytes(test), Some([0x80, 0xF9, 0x01] | [0x84, 0xC9]))
      && matches!(jne.op, Op::Branch(_))
      && matches!(bytes(jne), Some([0x0F, 0x85, ..] | [0x75, _]));
   shaped.then_some((helper, jne.at))
}
