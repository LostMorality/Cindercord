//! The sites the `show-poll-vote-counts` tweak patches.
//!
//! Polls show their
//! vote counts and bars before you vote and keep voting open, as Equicord's
//! `BetterPollDetails` sets `canShowVoteCounts` and drops the "Show results"
//! button.
//!
//! A poll's views work out their flags from one packing function, called
//! once by the interactive poll and once by the compact one, the two callers
//! of the footer builder that loads the `POLL_SHOW_VOTES` key. It answers a
//! word whose bytes 0 and 3 say whether results show, byte 1 whether the
//! footer offers "Show results", and byte 4 whether you may still vote.
//!
//! On Windows 2.0.100825 it works out "results show" as `test bl, 1; mov
//! ecx, 1; cmove ecx, r11d`: `bl` is "you voted or the poll ended" and
//! `r11d` the "Show results" press. Byte 4 is then `mov r10d, ecx; not r10b;
//! and r10b, 1`, results hidden, gated on voting being open, and byte 1 is
//! `not r10b; and r10b, 1; movzx esi, r10b; shl esi, 8`, not pressed.

use crate::{
   Found,
   index::{
      Index,
      Isa,
      Step,
   },
   locate::CodePatch,
};

/// The footer's "Show results" button key.
const KEY: &[u8] = b"POLL_SHOW_VOTES";
/// The poll views calling the footer builder, and so the packing function.
const VIEWS: usize = 2;
/// `ecx`'s register number.
const ECX: u8 = 1;

/// The patches, one byte each, the results switch last so a half-applied set
/// never closes voting it would not have:
///
/// - Byte 1's `and r, 1` becomes `and r, 0`, so the footer drops "Show
///   results".
/// - Byte 4's `mov r, ecx` becomes `mov r, ebx`, reading "you voted or the
///   poll ended" instead of "results show", so showing results leaves voting
///   open.
/// - "Results show"'s `cmove ecx, r` becomes `cmovo`, which the `test`
///   before it leaves untaken, so `ecx` stays `1`.
pub fn results_shown(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the poll flags are only located on x86-64".into());
   }
   let packer = packer(ix)?;
   let steps = ix.func(packer)?.steps();
   let bytes = |step: &Step| ix.image.read(step.at, step.len.into()).unwrap_or_default();
   let switches = steps
      .windows(3)
      .filter_map(|window| results_switch(bytes(&window[0]), bytes(&window[1]), bytes(&window[2])).map(|(tested, at)| (tested, window[2].at + at)))
      .collect::<Vec<_>>();
   let [(tested, switch)] = switches.as_slice() else {
      return Err(format!(
         "{} results switches in the poll packing function {packer:#x}, not 1",
         switches.len()
      ));
   };
   let votable = steps
      .windows(2)
      .filter_map(|window| votable_source(bytes(&window[0]), bytes(&window[1])).map(|at| window[0].at + at))
      .collect::<Vec<_>>();
   let [votable] = votable.as_slice() else {
      return Err(format!(
         "{} vote byte sources in the poll packing function {packer:#x}, not 1",
         votable.len()
      ));
   };
   let button = steps
      .windows(3)
      .filter_map(|window| button_mask(bytes(&window[0]), bytes(&window[1]), bytes(&window[2])).map(|at| window[0].at + at))
      .collect::<Vec<_>>();
   let [button] = button.as_slice() else {
      return Err(format!(
         "{} button byte masks in the poll packing function {packer:#x}, not 1",
         button.len()
      ));
   };
   let modrm = ix
      .image
      .read(*votable, 1)
      .and_then(|bytes| bytes.first().copied())
      .ok_or_else(|| format!("{votable:#x} is unmapped"))?;
   Ok(vec![
      CodePatch::at(ix, *button, &[0x00])?,
      CodePatch::at(ix, *votable, &[modrm & !0x38 | tested << 3])?,
      CodePatch::at(ix, *switch, &[0x40])?,
   ])
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   results_shown(ix).map(|patches| format!("{patches:x?}"))
}

/// The packing function: called by both footer callers and nothing else.
fn packer(ix: &Index<'_>) -> Found<usize> {
   let footer = ix.literal(KEY).one("poll footer")?;
   let mut views = footer
      .callers()
      .iter()
      .map(|view| view.start)
      .collect::<Vec<_>>();
   views.sort_unstable();
   views.dedup();
   if views.len() != VIEWS {
      return Err(format!(
         "the poll footer has {} callers, not {VIEWS}",
         views.len()
      ));
   }
   let mut shared = ix.func(views[0])?.calls();
   shared.sort_unstable();
   shared.dedup();
   let others = ix.func(views[1])?.calls();
   let packers = shared
      .into_iter()
      .filter(|callee| others.contains(callee))
      .filter(|&callee| {
         let sites = ix.call_sites(callee);
         sites.len() == VIEWS
            && sites.iter().all(|&site| {
               ix.function(site)
                  .is_some_and(|func| views.contains(&func.start))
            })
      })
      .filter(|&callee| {
         ix.func(callee).is_ok_and(|func| {
            func
               .steps()
               .windows(3)
               .any(|window| {
                  let read = |step: &Step| ix.image.read(step.at, step.len.into()).unwrap_or_default();
                  results_switch(read(&window[0]), read(&window[1]), read(&window[2])).is_some()
               })
         })
      })
      .collect::<Vec<_>>();
   match packers.as_slice() {
      [packer] => Ok(*packer),
      other => Err(format!("{} poll packing functions, not 1", other.len())),
   }
}

/// `test r8, 1; mov ecx, 1; cmove ecx, r`: the tested register (below `r8`)
/// and the offset of `cmove`'s condition byte in the third instruction.
fn results_switch(test: &[u8], one: &[u8], cmove: &[u8]) -> Option<(u8, usize)> {
   let [0xF6, modrm, 0x01] = *test else {
      return None;
   };
   if modrm & 0xF8 != 0xC0 {
      return None;
   }
   let tested = modrm & 7;
   // `spl` to `dil` need a REX prefix; without one 4 to 7 are `ah` to `bh`.
   if tested >= 4 || one != [0xB9, 0x01, 0, 0, 0] {
      return None;
   }
   let (prefix, rest) = rex(cmove);
   let [0x0F, 0x44, modrm] = *rest else {
      return None;
   };
   (prefix & 0x04 == 0 && modrm >> 6 == 0b11 && modrm >> 3 & 7 == ECX)
      .then_some((tested, cmove.len() - 2))
}

/// `mov r32, ecx; not r8` on the same register: the offset of the `mov`'s
/// `ModRM` byte in it.
fn votable_source(mov: &[u8], not: &[u8]) -> Option<usize> {
   let (prefix, rest) = rex(mov);
   let [0x89, modrm] = *rest else {
      return None;
   };
   if prefix & 0x0C != 0 || modrm >> 6 != 0b11 || modrm >> 3 & 7 != ECX {
      return None;
   }
   let (not_rex, not_rest) = rex(not);
   let [0xF6, not_modrm] = *not_rest else {
      return None;
   };
   let same = not_modrm & 0xF8 == 0xD0
      && not_modrm & 7 == modrm & 7
      && not_rex & 0x01 == prefix & 0x01;
   same.then_some(mov.len() - 1)
}

/// `and r8, 1; movzx esi, r8; shl esi, 8`: the offset of the `and`'s
/// immediate in it.
fn button_mask(and: &[u8], movzx: &[u8], shl: &[u8]) -> Option<usize> {
   let (_, rest) = rex(and);
   let [0x80, modrm, 0x01] = *rest else {
      return None;
   };
   if modrm & 0xF8 != 0xE0 {
      return None;
   }
   let (_, rest) = rex(movzx);
   let [0x0F, 0xB6, _] = *rest else {
      return None;
   };
   let (_, rest) = rex(shl);
   matches!(*rest, [0xC1, 0xE0..=0xE7, 0x08]).then_some(and.len() - 1)
}

/// An instruction's REX prefix, `0` when it has none, and the rest.
const fn rex(bytes: &[u8]) -> (u8, &[u8]) {
   match bytes {
      [rex @ 0x40..=0x4F, rest @ ..] => (*rex, rest),
      _ => (0, bytes),
   }
}
