//! Game detection's list of running games.
//!
//! The `games` crate scans the processes in one function, which its caller
//! wraps into a snapshot. The client's scan hands that snapshot to the store
//! it keeps the games in, `fn(store, snapshot) -> bool`, true when the running
//! games changed, and sends its own change event on it.

use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
      Op,
      Step,
      flow,
   },
   locate::abi::{
      Abi,
      Arg,
   },
   only,
};

/// Where a scan's games reach the client's store.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct RunningGames {
   /// `fn(store, snapshot) -> bool`, whether the running games changed.
   pub apply: usize,
   /// The offset of the running games' count in the store.
   pub count: usize,
}

/// How far apart a list's pointer and length load.
const NEAR: usize = 2;
/// Where a snapshot keeps the games it found but isn't sure of.
const CANDIDATES: isize = 0x40;
/// The calls the update makes before it is past taking the snapshot.
const EARLY: usize = 1;

pub fn running_games(ix: &Index<'_>) -> Found<RunningGames> {
   let mut found = Vec::new();
   for scan in ix.source("games/src/lib.rs").iter() {
      let Ok(snapshot) = scan.callers().one("snapshot builder") else {
         continue;
      };
      let Ok(client) = snapshot.callers().one("client scan") else {
         continue;
      };
      let mut callees = client.calls();
      callees.sort_unstable();
      callees.dedup();
      for callee in callees {
         let Ok(func) = ix.func(callee) else { continue };
         if func.callers().len() != 1 || !takes_snapshot(ix.isa, &func) || !answers_bool(ix.isa, &func) {
            continue;
         }
         if let Some(count) = running_count(ix.isa, &func) {
            found.push(RunningGames {
               apply: callee,
               count,
            });
         }
      }
   }
   let games = only(found, "running games update")?;
   Abi::plain(&[Arg::Ptr, Arg::Ptr]).check(ix, "running games update", games.apply)?;
   Ok(games)
}

/// Whether `func` hands on the address of its snapshot's candidates, 0x40 into
/// it, before anything else is done with it.
fn takes_snapshot(isa: Isa, func: &Func<'_>) -> bool {
   let Some(snapshot) = isa.arg(1) else {
      return false;
   };
   let mut calls = 0;
   let mut takes = false;
   flow::follow(isa, &func.flat_steps(), snapshot, |step, holds| match step.op {
      Op::Call(_) => calls += 1,
      Op::Offset {
         reg,
         base,
         offset: CANDIDATES,
      } if calls < EARLY && holds(base) => {
         takes |= [isa.arg(0), isa.arg(1)].contains(&Some(reg));
      },
      _ => {},
   });
   takes
}

/// Whether every return of `func` follows a byte moved from a callee-saved
/// register or loaded off the frame, how it answers the `changed` it built up.
fn answers_bool(isa: Isa, func: &Func<'_>) -> bool {
   let steps = func.flat_steps();
   let mut returns = steps
      .iter()
      .enumerate()
      .filter(|(_, step)| step.op == Op::Ret)
      .peekable();
   returns.peek().is_some()
      && returns.all(|(at, _)| {
         steps[..at]
            .iter()
            .rev()
            .find(|step| step.writes & 1 << isa.ret() != 0)
            .is_some_and(|step| match step.op {
               Op::Move { dst, src } => dst == isa.ret() && isa.caller_saved() & 1 << src == 0,
               Op::Load { reg, size: 1, .. } => reg == isa.ret(),
               _ => false,
            })
      })
}

/// The offset of the length of the first list `func` reads off its store: the
/// running games, which it compares before the candidates.
fn running_count(isa: Isa, func: &Func<'_>) -> Option<usize> {
   let data = *lists(isa, &func.flat_steps()).first()?;
   usize::try_from(data).ok()?.checked_add(8)
}

/// The offsets of the pointers of the `(pointer, length)` pairs `steps` load
/// off the first argument, in order.
fn lists(isa: Isa, steps: &[Step]) -> Vec<isize> {
   let mut lists = Vec::new();
   let Some(store) = isa.arg(0) else {
      return lists;
   };
   let mut last = None::<(usize, isize)>;
   let mut at = 0;
   flow::follow(isa, steps, store, |step, holds| {
      at += 1;
      let data = match step.op {
         Op::LoadPair {
            base,
            offset,
            size: 8,
            ..
         } if holds(base) => Some(offset),
         Op::Load {
            base,
            offset,
            size: 8,
            ..
         } if holds(base) => {
            let pair = last
               .filter(|&(when, _)| at - when <= NEAR)
               .and_then(|(_, before)| {
                  ((offset - before).abs() == 8).then(|| offset.min(before))
               });
            last = Some((at, offset));
            pair
         },
         _ => None,
      };
      if let Some(data) = data
         && !lists.contains(&data)
      {
         lists.push(data);
      }
   });
   lists
}

#[cfg(test)]
mod tests {
   use super::*;
   use crate::index::test_image;

   /// `add x0, x1, #0x40; bl .+4; ret`, and the same with `#0x48`.
   #[test]
   fn the_update_takes_the_snapshot_at_0x40() {
      let takes = |add| {
         test_image::arm64(&[add, 0x9400_0001, 0xD65F_03C0], |ix| {
            takes_snapshot(ix.isa, &ix.func(test_image::BASE).unwrap())
         })
      };
      assert!(takes(0x9101_0020));
      assert!(!takes(0x9101_2020));
   }

   /// `ldr x8, [x0, #0x2d0]; ldr x9, [x0, #0x2d8]; ldr x10, [x0, #0x300]; ret`.
   #[test]
   fn pairs_a_pointer_with_its_length() {
      let ldr = |rt: u32, offset: u32| 0xF940_0000 | ((offset / 8) << 10) | rt;
      let lists = test_image::arm64(
         &[ldr(8, 0x2D0), ldr(9, 0x2D8), ldr(10, 0x300), 0xD65F_03C0],
         |ix| lists(ix.isa, &ix.func(test_image::BASE).unwrap().steps()),
      );
      assert_eq!(lists, [0x2D0]);
   }
}
