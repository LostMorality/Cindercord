//! The flash over a message Discord jumped to: a tint behind the row and an
//! overlay on it, each put on by a wrapper that gives the row back as it was
//! without a flash.

use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
      Op,
   },
   one,
};

const TINT: &[u8] = b"jump-flash-tint";
const OVERLAY: &[u8] = b"message-flash-overlay";
/// A flash's flag when there is none.
const NONE: u64 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct JumpFlash {
   /// `tint(row, &flash, corners, size, color) -> row`, with `size` a float.
   pub tint:    usize,
   /// `overlay(row, &(theme, flash)) -> row`.
   pub overlay: usize,
}

/// The number and flag of a flash the wrappers take, from their second
/// argument.
pub const TINT_FLASH: usize = 0;
pub const OVERLAY_FLASH: usize = 8;
const FLAG: usize = 8;

/// Locates [`JumpFlash`]: both wrappers are called by the message row alone.
pub fn jump_flash(ix: &Index<'_>) -> Found<JumpFlash> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the jump flash is only read on x86-64".to_owned());
   }
   let tint = one(
      "jump flash tint",
      &distinct(
         ix.literal(TINT)
            .iter()
            .filter_map(|func| wrapper(ix, *func, TINT_FLASH + FLAG)),
      ),
   )?;
   let row = ix.func(tint)?.callers();
   let row = row.one("message row with a jump flash")?;
   let calls = row.calls();
   // The wrapper names its animation through a helper which takes the
   // closure drawing the overlay.
   let closures = ix.literal(OVERLAY);
   let drawn = closures
      .iter()
      .flat_map(|func| taking(ix, func.start))
      .filter_map(|func| wrapper(ix, func, OVERLAY_FLASH + FLAG))
      .filter(|found| calls.contains(found));
   let overlay = one("jump flash overlay", &distinct(drawn))?;
   Ok(JumpFlash { tint, overlay })
}

/// The functions taking the address of `func` without calling it, which ELF
/// builds load from a pointer to it.
pub(super) fn taking<'ix>(ix: &'ix Index<'_>, func: usize) -> Vec<Func<'ix>> {
   let mut sites = ix.loads_of(func..func + 1);
   if !matches!(ix.isa, Isa::X86_64 { win64: true }) {
      sites.extend(
         ix.image
            .pointers_to(func)
            .into_iter()
            .flat_map(|slot| ix.loads_of(slot..slot + 1)),
      );
   }
   sites
      .into_iter()
      .filter_map(|(site, _)| ix.function(site))
      .collect()
}

fn distinct(found: impl Iterator<Item = usize>) -> Vec<usize> {
   let mut found = found.collect::<Vec<_>>();
   found.sort_unstable();
   found.dedup();
   found
}

/// `func`, or the only caller of it, where it first looks whether its second
/// argument has a flash with its flag at `flag`.
fn wrapper(ix: &Index<'_>, func: Func<'_>, flag: usize) -> Option<usize> {
   if looks(ix, &func, flag) {
      return Some(func.start);
   }
   let callers = func.callers();
   let caller = callers.one("flash wrapper").ok()?;
   looks(ix, &caller, flag).then_some(caller.start)
}

fn looks(ix: &Index<'_>, func: &Func<'_>, flag: usize) -> bool {
   const HEAD: usize = 20;
   let Some(second) = ix.isa.arg(1) else {
      return false;
   };
   let steps = func.head(HEAD);
   let read = steps.iter().position(|step| {
      matches!(step.op, Op::Load { base, offset, size: 1, .. }
         if base == second && usize::try_from(offset) == Ok(flag))
   });
   read.is_some_and(|read| {
      let Op::Load { reg: loaded, .. } = steps[read].op else {
         return false;
      };
      matches!(
         (steps.get(read + 1).map(|step| step.op), steps.get(read + 2).map(|step| step.op)),
         (Some(Op::Cmp { reg, value: NONE }), Some(Op::Branch(_))) if reg == loaded
      )
   })
}
