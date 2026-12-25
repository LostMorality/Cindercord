//! The calls that show a person's profile popout and their full profile, for
//! the `always-expand-profiles` tweak.
//!
//! Every popout goes through one function, `popout(workspace, request,
//! window, cx)`, which names its view `profile-{user}` from the request before
//! anything else. The request starts with the server, an `Option<u64>`.
//!
//! The full profile has one opener, `open(out, workspace, request, window, cx)
//! -> out`, and several small functions that fill a request for it. The one
//! most of Discord calls, `full(out, workspace, user, server, window, cx) ->
//! out`, takes a person and a server and leaves the rest at its defaults.
//! `out` is the view opened, which the callers drop.

use std::collections::BTreeMap;

use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
      Op,
      Step,
      Value,
      flow::{
         self,
         Val,
      },
   },
   locate::{
      hookable,
      stack_arity,
   },
};

/// The most steps a function that only fills a request has.
const SMALL: usize = 60;
/// The most steps the drop of a popout's request has.
const DROP: usize = 40;
/// The most unwind handlers `popout` has, which Windows keeps in functions of
/// their own right behind it.
const HANDLERS: usize = 6;
/// The most of its own request `popout` names the view from.
const REQUEST: isize = 0x400;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProfileOpeners {
   /// `fn(workspace, request, window, cx)`.
   pub popout: usize,
   /// Where the request keeps the user's id.
   pub user:   usize,
   /// `fn(out, workspace, user: u64, server: Option<u64>, window, cx) -> out`.
   pub full:   usize,
   /// `fn(out)`, dropping the opened view.
   pub drop:   usize,
   /// `fn(request)`, dropping a popout's request that was never shown.
   pub unused: Option<usize>,
}

pub fn profile_openers(ix: &Index<'_>) -> Found<ProfileOpeners> {
   let (popout, user) = popout(ix)?;
   let (full, drop) = full_profile(ix)?;
   Ok(ProfileOpeners {
      popout,
      user,
      full,
      drop,
      unused: unused(ix, popout, user),
   })
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   let found = profile_openers(ix)?;
   Ok(format!(
      "popout {}, user +{:#x}, full {:#x}, drop {:#x}, unused {:x?}",
      hookable(ix, found.popout)?,
      found.user,
      found.full,
      found.drop,
      found.unused
   ))
}

/// The function that formats `profile-{user}` with the user taken from its
/// second argument, in front of its first call.
fn popout(ix: &Index<'_>) -> Found<(usize, usize)> {
   let request = ix.isa.arg(1).ok_or("no request argument")?;
   let slots = ix
      .strs()
      .iter()
      .filter(|&&slot| ix.str_of(slot) == "profile-")
      .map(|slot| slot.slot)
      .collect::<Vec<_>>();
   let mut found = slots
      .iter()
      .flat_map(|&slot| ix.loads_of(slot..slot + 1))
      .filter_map(|(site, _)| {
         let func = ix.function(site)?;
         let steps = func.steps();
         let call = steps.iter().position(flow::calls)?;
         let named = steps[..call].iter().any(|step| step.at == site);
         let user = user_field(ix, &steps[..call], request)?;
         named.then_some((func.start, user))
      })
      .collect::<Vec<_>>();
   found.sort_unstable();
   found.dedup();
   let found = crate::one("profile popout", &found)?;
   let func = ix.func(found.0)?;
   // A fifth argument would be the first on Win64's stack and in a register
   // elsewhere.
   let more = ix.isa.arg(4).map_or_else(
      || stack_arity(ix, &func).is_some_and(|arity| arity > 4),
      |fifth| {
         func
            .steps()
            .iter()
            .take_while(|step| step.writes & 1 << fifth == 0)
            .any(|step| matches!(step.op, Op::Move { src, .. } if src == fifth))
      },
   );
   if more {
      return Err(format!(
         "profile popout {func:?} takes more than 4 arguments"
      ));
   }
   Ok(found)
}

/// What `popout` drops its request with when it unwinds. The request ends with
/// the user, and all it owns is an anchor with a box in it.
fn unused(ix: &Index<'_>, popout: usize, user: usize) -> Option<usize> {
   let popout = ix.func(popout).ok()?;
   let mut callees = popout.calls();
   let mut last = popout;
   for _ in 0..HANDLERS {
      // Only the unwind tables name a handler.
      let Some(next) = last.next().filter(|next| next.callers().iter().next().is_none()) else {
         break;
      };
      callees.extend(next.calls());
      last = next;
   }
   callees.sort_unstable();
   callees.dedup();
   let found = callees
      .into_iter()
      .filter(|&callee| {
         ix.func(callee)
            .is_ok_and(|func| drops_anchor(ix.isa, &func.head(DROP + 1), user))
      })
      .collect::<Vec<_>>();
   crate::one("unused profile request", &found).ok()
}

/// Whether `steps` are a whole function that frees the box behind a field of
/// its argument, in front of `user`, and then drops the rest of the anchor
/// around it in a tail call.
fn drops_anchor(isa: Isa, steps: &[Step], user: usize) -> bool {
   let (Some(this), Some(size), Some(align)) = (isa.arg(0), isa.arg(1), isa.arg(2)) else {
      return false;
   };
   let Some(free) = steps.iter().position(flow::calls) else {
      return false;
   };
   if steps.len() > DROP {
      return false;
   }
   let head = &steps[..free];
   let boxed = head.iter().any(|step| {
      matches!(
         step.op,
         Op::Load { reg, base, offset, size: 8 }
            if reg == this && base == this && usize::try_from(offset).is_ok_and(|at| at < user)
      )
   });
   let put = |reg: u8, small: std::ops::RangeInclusive<u64>| {
      head.iter().any(|step| {
         matches!(step.op, Op::Imm { reg: put, value } if put == reg && small.contains(&value))
      })
   };
   let calls = steps[free + 1..]
      .iter()
      .filter(|step| flow::calls(step))
      .count();
   boxed
      && put(size, 0x20..=0x80)
      && put(align, 4..=8)
      && calls == 0
      && matches!(steps.last(), Some(Step { op: Op::Jump(_), .. }))
}

/// The only field of `request` whose address `head` takes.
fn user_field(ix: &Index<'_>, head: &[Step], request: u8) -> Option<usize> {
   let mut copies = vec![request];
   let mut fields = Vec::new();
   for step in head {
      match step.op {
         Op::Move { dst, src } if copies.contains(&src) => copies.push(dst),
         Op::Offset { base, offset, .. }
            if copies.contains(&base) && (1..REQUEST).contains(&offset) =>
         {
            fields.push(offset);
         },
         _ => copies.retain(|&reg| step.writes & 1 << reg == 0),
      }
   }
   fields.dedup();
   let [field] = fields[..] else {
      return None;
   };
   usize::try_from(field)
      .ok()
      .filter(|field| field % ix.image.pointer_width == 0)
}

/// Calls in the full profile's file that return through a slot the very next
/// call takes, as `(first, next)`: an opener and its view's drop, and other
/// values made and dropped.
fn made_and_dropped(ix: &Index<'_>) -> Found<BTreeMap<(usize, usize), usize>> {
   let slot = ix.isa.slot().ok_or("no return slot")?;
   let this = ix.isa.arg(0).ok_or("no first argument")?;
   let mut pairs = BTreeMap::new();
   for func in ix.source("nav/profile_modal.rs").iter() {
      let steps = func.steps();
      let mut made = None;
      flow::walk(ix.isa, &steps, |_, step, regs| {
         if !flow::calls(step) {
            return;
         }
         let stack = |reg: u8| {
            match regs[usize::from(reg)] {
               Val::Stack(at) => Some(at),
               _ => None,
            }
         };
         let callee = func.callee(step);
         if let (Some((first, out)), Some(next)) = (made, callee)
            && stack(this) == Some(out)
         {
            *pairs.entry((first, next)).or_default() += 1;
         }
         made = callee.zip(stack(slot));
      });
   }
   Ok(pairs)
}

/// The full profile's function for a person and a server, with what drops the
/// view it opens.
fn full_profile(ix: &Index<'_>) -> Found<(usize, usize)> {
   let mut found = made_and_dropped(ix)?
      .into_iter()
      .filter_map(|((open, drop), times)| Some((times, full(ix, &ix.func(open).ok()?)?, drop)))
      .collect::<Vec<_>>();
   found.sort_unstable();
   // One caller hands the view to something else before dropping it.
   match found[..] {
      [(_, full, drop)] => Ok((full, drop)),
      [.., (second, ..), (most, full, drop)]
         if most > second && found.iter().all(|other| other.1 == full) =>
      {
         Ok((full, drop))
      },
      _ => Err(format!("full profile function is not clear: {found:x?}")),
   }
}

/// The caller of `open` with the most callers of its own among those that
/// only hand it a person and a server.
fn full(ix: &Index<'_>, open: &Func<'_>) -> Option<usize> {
   let mut counted = open
      .callers()
      .iter()
      .filter(|caller| hands_on(ix, caller, open.start))
      .map(|caller| (ix.call_sites(caller.start).len(), caller.start))
      .collect::<Vec<_>>();
   counted.sort_unstable();
   match counted[..] {
      [(_, at)] => Some(at),
      [.., (second, _), (most, at)] if most > second => Some(at),
      _ => None,
   }
}

/// Whether small `func` takes `(out, workspace, user, server, window, cx)`,
/// puts user and server in a request, itself or through a leaf function that
/// takes `(request, user, server)`, and calls `open` with the rest as it came.
fn hands_on(ix: &Index<'_>, func: &Func<'_>, open: usize) -> bool {
   // Past the return slot: the server is two words.
   const WORKSPACE: usize = 0;
   const USER: usize = 1;
   const TAG: usize = 2;
   const SERVER: usize = 3;
   const WINDOW: usize = 4;
   const CX: usize = 5;

   let isa = ix.isa;
   let steps = func.steps();
   // The words that come on the stack are counted, those in registers traced.
   let stacked = isa.slot_arg(CX).is_none();
   if steps.len() > SMALL || stack_arity(ix, func) != stacked.then_some(CX + 2) {
      return false;
   }
   let mut from = [None::<usize>; 32];
   for word in WORKSPACE..=CX {
      if let Some(reg) = isa.slot_arg(word) {
         from[usize::from(reg)] = Some(word);
      }
   }
   let mut filled = [false; CX + 1];
   for step in &steps {
      if flow::calls(step) {
         let Some(callee) = func.callee(step) else {
            return false;
         };
         let holds = |reg: Option<u8>, word: usize| {
            reg.is_some_and(|reg| from[usize::from(reg)] == Some(word))
         };
         if callee == open {
            return filled[USER]
               && filled[TAG]
               && (filled[SERVER] || isa.slot_arg(SERVER).is_none())
               && holds(isa.slot_arg(0), WORKSPACE)
               && [(2, WINDOW), (3, CX)].into_iter().all(|(place, word)| {
                  isa.slot_arg(word).is_none() || holds(isa.slot_arg(place), word)
               });
         }
         if !ix.func(callee).is_ok_and(|leaf| leaf.calls().is_empty())
            || ![USER, TAG, SERVER]
               .into_iter()
               .all(|word| holds(isa.arg(word), word))
         {
            return false;
         }
         filled = [true; CX + 1];
         let lost = isa.caller_saved() | step.writes;
         for (reg, word) in from.iter_mut().enumerate() {
            if lost & 1 << reg != 0 {
               *word = None;
            }
         }
         continue;
      }
      let stored = match step.op {
         Op::Store {
            value: Value::Reg(reg),
            size: 8,
            ..
         } => [Some(reg), None],
         Op::StorePair {
            values: [first, second],
            size: 8,
            ..
         } => [Some(first), Some(second)],
         _ => [None; 2],
      };
      for word in stored
         .into_iter()
         .flatten()
         .filter_map(|reg| from[usize::from(reg)])
      {
         filled[word] = true;
      }
      let moved = match step.op {
         Op::Move { dst, src } => Some((dst, from[usize::from(src)])),
         _ => None,
      };
      for (reg, word) in from.iter_mut().enumerate() {
         if step.writes & 1 << reg != 0 {
            *word = None;
         }
      }
      if let Some((dst, word)) = moved {
         from[usize::from(dst)] = word;
      }
   }
   false
}

#[cfg(test)]
mod tests {
   use super::*;
   use crate::index::test_image::arm64;

   /// A drop that frees the box at `+0x100` and passes the field on.
   const DROPS: [u32; 14] = [
      0xA9BE_4FF4, // stp x20, x19, [sp, #-0x20]!
      0xA901_7BFD, // stp x29, x30, [sp, #0x10]
      0xAA00_03F3, // mov x19, x0
      0xF840_0E74 | 4 << 16, // ldr x20, [x19, #0x40]!
      0xB100_069F, // cmn x20, #1
      0x5400_0120, // b.eq +0x24
      0xF940_8000, // ldr x0, [x0, #0x100]
      0x5280_0501, // mov w1, #0x28
      0x5280_0082, // mov w2, #4
      0x9400_0400, // bl past the end
      0xAA13_03E0, // mov x0, x19
      0xA941_7BFD, // ldp x29, x30, [sp, #0x10]
      0xA8C2_4FF4, // ldp x20, x19, [sp], #0x20
      0x1400_0400, // b past the end
   ];

   fn is_drop(words: &[u32], user: usize) -> bool {
      arm64(words, |ix| {
         let func = ix.function(crate::index::test_image::BASE).unwrap();
         drops_anchor(ix.isa, &func.steps(), user)
      })
   }

   #[test]
   fn a_request_drop_frees_a_box_and_hands_the_rest_on() {
      assert!(is_drop(&DROPS, 0x118));
      // The box would lie past the user, so this is another type's drop.
      assert!(!is_drop(&DROPS, 0x100));
      // Without the free's alignment.
      let mut other = DROPS;
      other[8] = 0xD503_201F;
      assert!(!is_drop(&other, 0x118));
      // Returning instead of handing the rest on.
      let mut other = DROPS;
      other[13] = 0xD65F_03C0;
      assert!(!is_drop(&other, 0x118));
   }
}
