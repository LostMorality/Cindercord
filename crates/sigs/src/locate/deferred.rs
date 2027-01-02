//! GPUI's `Deferred` element, which draws its child over the rest of the
//! window, and how high Discord stacks what floats.
//!
//! `Deferred::request_layout` and `Deferred::prepaint` are the functions that
//! panic in `elements/deferred.rs`, and the one element vtable whose methods of
//! those names reach them is `Drawable<Deferred>`'s. The function that puts
//! that vtable in an `AnyElement` is the one Discord boxes a `Deferred` with.

use std::collections::{
   BTreeSet,
   HashSet,
};

use crate::{
   Found,
   index::{
      Func,
      Index,
      Op,
      Step,
      op::decode_head,
   },
   layout,
   locate::abi::{
      Abi,
      Arg,
   },
};

const SOURCE: &str = "src/elements/deferred.rs";
/// The words of an element vtable after `[drop, size, align]`:
/// `inner_element`, `request_layout`, then `prepaint`.
const REQUEST_LAYOUT: usize = 4 * 8;
const PREPAINT: usize = 5 * 8;
/// The calls from a vtable's method down to the element's own.
const LEVELS: usize = 2;
/// A method this many functions reach is no element's own.
const CALLERS: usize = 8;
/// The lowest priority Discord gives a popover, a menu or a dialog. The bars it
/// draws over a chat, the new messages one among them, have single digits.
const FLOATING: u64 = 0x400;
/// The panic of a GPUI that draws deferred elements inside deferred ones, past
/// ten levels.
const NESTING: &[u8] = b"deferred depth";
/// What Discord lays over the whole window, and what goes over all of it.
const WINDOW: u64 = 0x2000_0000;
const TOP: u64 = 0x5000_0000;
/// The highest priority under every popover, menu and dialog of Discord's, and
/// over the bars.
pub const UNDER_FLOATING: usize = 0x3FF;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Deferred {
   /// `fn(out: *mut AnyElement, deferred: *mut Deferred)`, where a `Deferred`
   /// is its child `AnyElement` and then its priority.
   pub into_any: usize,
   /// `Drawable<Deferred>`'s element vtable, twice where both allocators' share
   /// one.
   pub vtables:  [usize; 2],
}

/// Locates [`Deferred`].
pub fn deferred(ix: &Index<'_>) -> Found<Deferred> {
   let source = ix.source(SOURCE);
   let methods = source.iter().collect::<Vec<_>>();
   if methods.is_empty() {
      return Err("nothing panics in GPUI's deferred.rs".to_owned());
   }
   let entries = methods
      .iter()
      .map(|&method| entries(ix, method))
      .collect::<Vec<_>>();
   let loaded = ix
      .all_loads()
      .map(|(_, target)| target)
      .collect::<HashSet<_>>();
   let mut vtables = loaded
      .into_iter()
      .filter(|&vtable| {
         is_vtable(ix, vtable) && {
            let [Some(request_layout), Some(prepaint)] =
               [REQUEST_LAYOUT, PREPAINT].map(|at| method(ix, vtable + at))
            else {
               return false;
            };
            let holds = |start| entries.iter().position(|entries| entries.contains(&start));
            match (holds(request_layout), holds(prepaint)) {
               (Some(a), Some(b)) => a != b && reads_priority(methods[b]),
               _ => false,
            }
         }
      })
      .collect::<Vec<_>>();
   vtables.sort_unstable();
   // The allocation from the arena sits in a cold function of its own, with a
   // vtable of its own on some builds.
   let vtables = match vtables[..] {
      [vtable] => [vtable; 2],
      [pool, arena]
         if ix.image.read_usize(pool + 8) == ix.image.read_usize(arena + 8) =>
      {
         [pool, arena]
      },
      _ => {
         return Err(format!(
            "{} element vtables hold Deferred's methods",
            vtables.len()
         ));
      },
   };
   let boxers = ix.funcs(
      vtables
         .iter()
         .flat_map(|&vtable| ix.loads_of(vtable..vtable + 1))
         .map(|(site, _)| site),
   );
   let starts = boxers.iter().map(|func| func.start).collect::<Vec<_>>();
   let into_any = boxers
      .filter(|func| {
         !func
            .callers()
            .iter()
            .any(|caller| caller.start != func.start && starts.contains(&caller.start))
      })
      .one("Deferred::into_any_element")?;
   Abi::sret(&[Arg::Ptr]).check(ix, "Deferred::into_any_element", into_any.start)?;
   if !stacks_in_bands(&into_any) {
      return Err("Discord stacks what floats some other way".to_owned());
   }
   if ix.text(NESTING).is_empty() {
      return Err("GPUI takes no deferred element inside another".to_owned());
   }
   Ok(Deferred {
      into_any: into_any.start,
      vtables,
   })
}

/// Where a vtable may point to end up in `method`: itself, what calls it, and
/// the jumps to either.
fn entries(ix: &Index<'_>, method: &Func<'_>) -> BTreeSet<usize> {
   let mut found = BTreeSet::from([method.start]);
   let mut level = vec![method.start];
   for _ in 0..LEVELS {
      let mut next = Vec::new();
      for start in level {
         let sites = ix.call_sites(start);
         if sites.len() > CALLERS {
            continue;
         }
         for site in sites {
            let caller = ix.function(site).map(|func| func.start);
            next.extend(
               caller
                  .into_iter()
                  .chain([site])
                  .filter(|&at| found.insert(at)),
            );
         }
      }
      level = next;
   }
   found
}

/// Whether `prepaint` reads a word right after the child it takes, the
/// `Deferred`'s priority.
fn reads_priority(prepaint: &Func<'_>) -> bool {
   const AT: isize = layout::ANY_ELEMENT.cast_signed();
   prepaint.flat_steps().iter().any(|step| {
      match step.op {
         Op::Load {
            offset, size: 8, ..
         } => offset == AT,
         Op::LoadPair {
            offset, size: 8, ..
         } => offset == AT || offset == AT - 8,
         _ => false,
      }
   })
}

/// The method an element vtable holds at `slot`, past the jump Windows builds
/// put there.
fn method(ix: &Index<'_>, slot: usize) -> Option<usize> {
   let start = ix.image.read_usize(slot)?;
   let jump = decode_head(ix.image, ix.isa, start, start.checked_add(8)?, 1);
   match jump.first().map(|step| step.op) {
      Some(Op::Jump(target)) => Some(target),
      _ => Some(start),
   }
}

/// Whether an element vtable of a `Deferred` and what is laid out with it could
/// start at `vtable`.
fn is_vtable(ix: &Index<'_>, vtable: usize) -> bool {
   let [size, align] = [8, 16].map(|at| ix.image.read_usize(vtable + at));
   size.is_some_and(|size| (layout::ANY_ELEMENT + 8..0x200).contains(&size)) && align == Some(8)
}

/// Whether something that boxes a `Deferred` gives it a priority in the bands
/// [`UNDER_FLOATING`] is read from.
fn stacks_in_bands(into_any: &Func<'_>) -> bool {
   let callers = into_any.flat_callers();
   callers
      .iter()
      .chain(callers.callers().iter())
      .any(|func| in_bands(&func.steps()))
}

fn in_bands(steps: &[Step]) -> bool {
   let has = |wanted: u64| {
      steps.iter().any(|step| {
         match step.op {
            Op::Imm { value, .. } => value == wanted,
            Op::Offset { offset, .. } => u64::try_from(offset) == Ok(wanted),
            _ => false,
         }
      })
   };
   [FLOATING, WINDOW, TOP].into_iter().all(has)
}

#[cfg(test)]
mod tests {
   use super::{
      in_bands,
      reads_priority,
   };
   use crate::index::test_image::{
      BASE,
      arm64,
   };

   const RET: u32 = 0xD65F_03C0;
   /// `add x8, x8, #0x400`
   const FLOATING: u32 = 0x9110_0108;
   /// `mov w8, #0x20000000`
   const WINDOW: u32 = 0x52A4_0008;
   /// `mov w8, #0x50000000`
   const TOP: u32 = 0x52AA_0008;

   #[test]
   fn takes_the_bands_only_whole() {
      let bands = |words: &[u32]| arm64(words, |ix| in_bands(&ix.func(BASE).unwrap().steps()));
      assert!(bands(&[FLOATING, WINDOW, TOP, RET]));
      assert!(!bands(&[FLOATING, WINDOW, RET]));
      assert!(!bands(&[WINDOW, TOP, RET]));
   }

   #[test]
   fn the_priority_is_read_right_after_the_child() {
      let reads = |word| arm64(&[word, RET], |ix| reads_priority(&ix.func(BASE).unwrap()));
      // ldr x9, [x8, #0x20] and [x8, #0x28], ldp x9, x10, [x8, #0x18].
      assert!(reads(0xF940_1109));
      assert!(!reads(0xF940_1509));
      assert!(reads(0xA941_A909));
   }
}
