//! The site the `no-permission-lockout` tweak patches. Role and permission
//! edits skip the lockout prevention check ("Pretty sure you don't want to do
//! this").
//!
//! Before a permission overwrite is saved, the channel permission view works
//! out the user's own permissions after the edit and tests the ones the edit
//! takes away from them, `not rax; test rax, rbx; jne lockout`. The lockout
//! path defers the `SELF_DENY_PERMISSION_BODY` dialog through the workspace's
//! update closures, and the fall-through saves the edit. Windows 2.0.100825
//! has the test once among the functions that reach the dialog's builder.

use std::collections::{
   HashSet,
   VecDeque,
};

use phoenix_hook::pattern::Pattern;

use crate::{
   Found,
   index::{
      Index,
      Isa,
   },
   locate::CodePatch,
};

/// The most calls a function on the way from a check to its dialog has.
const FAN_IN: usize = 16;
/// The most functions and hops walked from a check to its dialog builder. The
/// path is eight hops on Windows: the workspace update, its closure, the
/// deferral, its boxing, the deferred call, the modal closure and the builder.
const WALK: usize = 4096;
const HOPS: usize = 10;
/// The pointer slots read around each address a function loads, where a
/// closure table keeps its call slots.
const SLOTS: std::ops::RangeInclusive<isize> = -4..=5;

/// `not rax; test rax, reg; jne rel32`.
const TEST: Pattern = Pattern::new("48 F7 D0 48 85 ?? 0F 85");
/// Where the `jne` sits in [`TEST`].
const BRANCH: usize = 6;

/// The `jne` to the lockout dialog, turned into `jo` (`0F 85` to `0F 80`),
/// which `test` leaves never taken, so the edit is saved whatever it takes
/// away from the user.
pub fn lockout_check(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("permission lockout check: x86-64 only".to_owned());
   }
   let builder = ix
      .literal(b"SELF_DENY_PERMISSION_BODY")
      .one("self-deny dialog builder")?;
   let sites: Vec<usize> = ix
      .image
      .scan(TEST)
      .into_iter()
      .filter(|&hit| {
         ix.function(hit)
            .is_some_and(|func| reaches(ix, func.start, builder.start))
      })
      .map(|hit| hit + BRANCH)
      .collect();
   let [site] = sites[..] else {
      return Err(format!(
         "permission lockout check: {} tests reach the self-deny dialog, expected 1",
         sites.len()
      ));
   };
   Ok(vec![CodePatch::at(ix, site, &[0x0F, 0x80])?])
}

/// Whether `goal` is reached from `from` through calls and the closure
/// tables loaded on the way, keeping to functions with few callers.
pub(crate) fn reaches(ix: &Index<'_>, from: usize, goal: usize) -> bool {
   let mut seen = HashSet::from([from]);
   let mut queue = VecDeque::from([(from, 0)]);
   while let Some((start, hops)) = queue.pop_front() {
      if hops == HOPS {
         continue;
      }
      let Ok(func) = ix.func(start) else {
         continue;
      };
      let tables = func.loads().into_iter().flat_map(|target| {
         SLOTS.filter_map(move |slot| {
            let at = target.checked_add_signed(slot * 8)?;
            ix.image
               .read_usize(at)
               .filter(|&code| ix.image.is_function(code))
         })
      });
      for next in func.calls().into_iter().chain(tables) {
         if next == goal {
            return true;
         }
         if seen.len() < WALK && ix.call_sites(next).len() <= FAN_IN && seen.insert(next) {
            queue.push_back((next, hops + 1));
         }
      }
   }
   false
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   lockout_check(ix).map(|patches| format!("{patches:x?}"))
}
