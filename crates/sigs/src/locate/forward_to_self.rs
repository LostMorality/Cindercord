//! The forward picker's filter that leaves the current channel out of its
//! recent destinations, which the `forward-to-self` tweak turns off.

use iced_x86::Mnemonic;

use crate::{
   Found,
   index::{
      Index,
      Isa,
      Native,
      Op,
      Reg,
      Step,
   },
   locate::CodePatch,
};

/// The quick switcher search the forward picker runs for its rows.
const SEARCH: &str = "crates/client/src/ops/quick_switcher.rs";
/// The picker's list element id, which its render loads.
const PICKER: &[u8] = b"forward-list";
/// The most callers between the picker's render and the search: a wrapper
/// that picks the search over a cached result, and one that moves arguments.
const UP: usize = 4;
/// The most steps from the tag test's branch to the id compare.
const NEAR: usize = 4;
/// An `Option` tag no `Option` holds.
const NO_TAG: u8 = 2;

/// The two `cmp dword [current], 1` that test whether the picker has a
/// current destination, patched to compare against a tag no `Option` holds.
///
/// With no query, the picker's search closure keeps a result unless it is
/// unselected and its destination id equals the current one: the channel the
/// picker opened from, or a DM's recipient. It loads the captured
/// `&Option<Id>`, tests its tag for `Some`, and compares the result's id with
/// the one 8 bytes in. Failing the tag test takes the branch that keeps the
/// row, as a picker with no current channel does, so the current channel
/// lists like any other recent one.
///
/// The closure is a callee of a callee of the quick switcher's search. The
/// picker's render runs one of two copies of that search, panicking in
/// `ops/quick_switcher.rs`, depending on how it holds its state, and each
/// has its own copy of the filter, so both are patched. Other pickers run
/// their own copies with the same filter, which the render doesn't reach.
pub fn forward_to_self(ix: &Index<'_>) -> Found<[CodePatch; 2]> {
   match ix.isa {
      Isa::X86_64 { .. } => {},
      Isa::Aarch64 => return Err("forward to self has no arm64 locator yet".into()),
      Isa::Thumb2 => return Err("Desktop Phoenix has no Thumb-2 build".into()),
   }
   let pickers = ix
      .literal(PICKER)
      .iter()
      .map(|func| func.start)
      .collect::<Vec<_>>();
   if pickers.is_empty() {
      return Err("no forward picker render".into());
   }
   let mut scanned = Vec::new();
   for search in ix
      .source(SEARCH)
      .iter()
      .filter(|search| reached_from(ix, search.start, &pickers))
   {
      for closure in search.calls() {
         let Some(closure) = ix.function(closure) else {
            continue;
         };
         scanned.extend(closure.calls());
      }
   }
   scanned.sort_unstable();
   scanned.dedup();
   let mut sites = Vec::new();
   for start in scanned {
      let Some(func) = ix.function(start) else {
         continue;
      };
      if func.start != start {
         continue;
      }
      let steps = func.steps();
      sites.extend((1..steps.len()).filter_map(|at| current_tag_test(ix, &steps, at)));
   }
   sites.sort_unstable();
   sites.dedup();
   match sites[..] {
      [first, second] => {
         Ok([
            CodePatch::at(ix, first, &[NO_TAG])?,
            CodePatch::at(ix, second, &[NO_TAG])?,
         ])
      },
      _ => {
         Err(format!(
            "forward current channel filter matched {} times",
            sites.len()
         ))
      },
   }
}

/// Whether one of `pickers` calls `start` through at most [`UP`] callers.
fn reached_from(ix: &Index<'_>, start: usize, pickers: &[usize]) -> bool {
   let mut level = ix.funcs([start]);
   for _ in 0..UP {
      level = level.callers();
      if level.iter().any(|caller| pickers.contains(&caller.start)) {
         return true;
      }
   }
   false
}

/// The immediate byte of the tag test at `steps[at]`, when it reads
/// `[reg]` just after loading `reg` and is followed by a branch and a
/// `cmp r64, [reg + 8]` and its branch.
fn current_tag_test(ix: &Index<'_>, steps: &[Step], at: usize) -> Option<usize> {
   let Op::CmpMem {
      base,
      offset: 0,
      size: 4,
      value: 1,
   } = steps[at].op
   else {
      return None;
   };
   if !matches!(
      steps[at - 1].op,
      Op::Load { reg, size: 8, .. } if reg == base
   ) || !matches!(steps.get(at + 1)?.op, Op::Branch(_))
   {
      return None;
   }
   let compares = (at + 2..steps.len().min(at + 2 + NEAR)).any(|near| {
      cmp_id(ix, &steps[near], base)
         && matches!(steps.get(near + 1).map(|step| step.op), Some(Op::Branch(_)))
   });
   if !compares {
      return None;
   }
   let step = &steps[at];
   let len = usize::from(step.len);
   // `83 /7 ib` with no displacement, the immediate last.
   match ix.image.read(step.at, len)? {
      [.., 0x83, modrm, 0x01] if modrm & 0xF8 == 0x38 && modrm & 7 == base & 7 => {
         Some(step.at + len - 1)
      },
      _ => None,
   }
}

/// Whether `step` is `cmp r64, [base + 8]`.
fn cmp_id(ix: &Index<'_>, step: &Step, base: Reg) -> bool {
   if !matches!(step.native, Native::X86(Mnemonic::Cmp)) {
      return false;
   }
   let Some(bytes) = ix.image.read(step.at, usize::from(step.len)) else {
      return false;
   };
   // REX.W, `3B /r`, mod 01 with an 8-bit displacement and no SIB.
   matches!(
      bytes,
      [rex, 0x3B, modrm, 0x08]
         if rex & 0xF8 == 0x48
            && modrm >> 6 == 1
            && modrm & 7 == base & 7
            && modrm & 7 != 4
            && (rex & 1) == base >> 3
   )
}
