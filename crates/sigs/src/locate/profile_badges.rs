//! The badges beside a profile's name and what a press on one runs.
//!
//! ```text
//! row(out, .., props, cx): the user's id in props
//!   -> collect(out: &mut Vec<Item>, &mut (first, end, ..)) over the badges
//!        -> mapper, one item a badge -> setters of an item's closures
//! ```
//!
//! Each kind of badge has a setter of its own for the press, where the hover
//! has one for all of them, which tells the two closures of an item apart.

use std::collections::HashMap;

use super::{
   abi::{
      Abi,
      Arg::Ptr,
   },
   hookable,
   passes_on_beside_locals,
   stack_arg,
};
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
   only,
};

/// What the row, or the function it hands its items to, asks Discord how many
/// badges fit with.
const OVERFLOW: &[u8] = b"PROFILE_USER_BADGES_OVERFLOW_COUNT";
/// Which argument of the row its props are, the return slot included.
const PROPS: usize = 5;
/// The most arguments a detour passes on, the return slot included.
const PASSED: usize = 12;
/// The most code a collector and a setter take.
const SMALL: usize = 0x140;
/// How far into the row its user is read.
const HEAD: usize = 0x40;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProfileBadges {
   /// `fn(out, .., props, cx) -> out`, props the sixth argument.
   pub row:     usize,
   /// The user's id in props.
   pub user:    usize,
   /// `fn(out: &mut Vec<Item>, badges: &mut (*const Badge, *const Badge, ..))
   /// -> out`. A badge starts with its id, a `String`.
   pub collect: usize,
   /// Bytes of a badge and of an item.
   pub badge:   usize,
   pub item:    usize,
   /// The item's `Option<Rc<dyn Fn>>` a press runs.
   pub click:   usize,
}

/// The size of the elements a slice's length is counted in, from the inverse
/// `len = bytes / 8 * inverse` multiplies by.
fn stride(inverse: u64) -> Option<usize> {
   if inverse.is_multiple_of(2) {
      return None;
   }
   // Newton's step doubles the bits that are right, three to begin with.
   let mut odd = inverse;
   for _ in 0..5 {
      odd = odd.wrapping_mul(2u64.wrapping_sub(inverse.wrapping_mul(odd)));
   }
   (3..0x200).contains(&odd).then(|| usize::try_from(odd * 8).ok())?
}

/// The bytes of a badge and of an item, when `func` collects one into the
/// other.
fn collector(func: &Func<'_>) -> Option<(usize, usize)> {
   if func.end - func.start > SMALL {
      return None;
   }
   let mut badge = Vec::new();
   let mut item = Vec::new();
   for step in func.steps() {
      match step.op {
         Op::Imm { value, .. } if stride(value).is_some() => badge.extend(stride(value)),
         Op::Imm { value, .. }
         | Op::Store {
            value: Value::Imm(value),
            size: 8,
            ..
         } if (0x100..0x400).contains(&value) && value.is_multiple_of(8) => {
            item.push(usize::try_from(value).ok()?);
         },
         _ => {},
      }
   }
   match (&badge[..], &item[..]) {
      (&[badge], &[item]) => Some((badge, item)),
      _ => None,
   }
}

/// Where `func` writes a vtable of the image after a word of the same struct,
/// when all it does is set that closure.
fn sets_closure(ix: &Index<'_>, func: &Func<'_>) -> Option<usize> {
   if func.end - func.start > SMALL {
      return None;
   }
   let steps = func.steps();
   let stores = |offset: isize, base| {
      steps.iter().any(|step| {
         matches!(step.op, Op::Store { base: other, offset: at, size: 8, value: Value::Reg(_) }
            if other == base && at == offset)
      })
   };
   let mut set = None;
   flow::walk(ix.isa, &steps, |_, step, vals| {
      if let Op::Store {
         value: Value::Reg(value),
         base,
         offset,
         size: 8,
      } = step.op
         && offset >= 0x80
         && let Val::Addr(vtable) = vals[usize::from(value)]
         && is_closure(ix, vtable)
         && stores(offset - 8, base)
      {
         set = usize::try_from(offset - 8).ok();
      }
   });
   set
}

fn is_closure(ix: &Index<'_>, vtable: usize) -> bool {
   let word = |slot: usize| ix.image.read_usize(vtable + slot * 8);
   word(1).is_some_and(|size| size <= 0x400)
      && word(2).is_some_and(usize::is_power_of_two)
      && word(5).is_some_and(|call| ix.func(call).is_ok())
}

/// The offset most of `mapper`'s setters write, and no other more than once.
fn press_offset(ix: &Index<'_>, mapper: &Func<'_>, item: usize) -> Found<usize> {
   let mut calls = mapper.calls();
   calls.sort_unstable();
   calls.dedup();
   let mut sets = HashMap::<usize, usize>::new();
   for call in calls {
      if let Ok(func) = ix.func(call)
         && let Some(offset) = sets_closure(ix, &func)
         && offset + 16 <= item
      {
         *sets.entry(offset).or_default() += 1;
      }
   }
   only(
      sets
         .into_iter()
         .filter(|&(_, times)| times > 1)
         .map(|(offset, _)| offset)
         .collect(),
      "the press of a badge",
   )
}

/// Where `steps` first read a word far into the struct argument [`PROPS`]
/// points to.
fn user_offset(ix: &Index<'_>, steps: &[Step]) -> Option<usize> {
   let far = |offset: isize| usize::try_from(offset).ok().filter(|at| (0x80..0x1000).contains(at));
   let mut found = None;
   if let Some(props) = ix.isa.arg(PROPS) {
      flow::follow(ix.isa, steps, props, |step, holds| {
         if let Op::Load {
            base,
            offset,
            size: 8,
            ..
         } = step.op
            && found.is_none()
            && holds(base)
         {
            found = far(offset);
         }
      });
      return found;
   }
   flow::walk(ix.isa, steps, |_, step, vals| {
      if let Op::Load {
         base,
         offset,
         size: 8,
         ..
      } = step.op
         && found.is_none()
         && let Val::Spilled { slot, bias } = vals[usize::from(base)]
         && stack_arg(ix, slot) == Some(PROPS)
      {
         found = far(offset + bias);
      }
   });
   found
}

pub fn profile_badges(ix: &Index<'_>) -> Found<ProfileBadges> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("profile badges are only located on x86-64".to_owned());
   }
   let mut near = ix
      .text(OVERFLOW)
      .into_iter()
      .flat_map(|hit| ix.loads_of(hit..hit + 1))
      .filter_map(|(site, _)| ix.function(site))
      .map(|func| func.start)
      .collect::<Vec<_>>();
   for start in near.clone() {
      near.extend(ix.func(start)?.callers().iter().map(|caller| caller.start));
   }
   near.sort_unstable();
   near.dedup();
   let mut rows = Vec::new();
   for row in near {
      let mut calls = ix.func(row)?.calls();
      calls.sort_unstable();
      calls.dedup();
      for collect in calls {
         let Ok(func) = ix.func(collect) else {
            continue;
         };
         let Some((badge, item)) = collector(&func) else {
            continue;
         };
         for mapper in func.calls() {
            if let Ok(mapper) = ix.func(mapper)
               && let Ok(click) = press_offset(ix, &mapper, item)
            {
               rows.push((row, collect, badge, item, click));
            }
         }
      }
   }
   let (row, collect, badge, item, click) = only(rows, "the profile's badge row")?;
   let steps = ix.func(row)?.flat_steps();
   let user = user_offset(ix, &steps[..steps.len().min(HEAD)])
      .ok_or_else(|| format!("the badge row {row:#x} reads no user"))?;
   Abi::sret(&[Ptr]).check(ix, "profile badges", collect)?;
   for start in [row, collect] {
      hookable(ix, start)?;
      passes_on_beside_locals(ix, &ix.func(start)?, PASSED)?;
   }
   Ok(ProfileBadges {
      row,
      user,
      collect,
      badge,
      item,
      click,
   })
}

/// [`profile_badges`] for the locator scan.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Ok("located on x86-64 only".to_owned());
   }
   profile_badges(ix).map(|found| format!("{found:x?}"))
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn a_stride_is_read_off_its_inverse() {
      assert_eq!(stride(0xCBEE_A4E1_A08A_D8F3), Some(0x1D8));
      assert_eq!(stride(0xAAAA_AAAA_AAAA_AAAB), Some(24));
      assert_eq!(stride(0x140), None);
      assert_eq!(stride(1), None);
      assert_eq!(stride(0xDEAD_BEEF_DEAD_BEEF), None);
   }
}
