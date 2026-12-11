//! Rounds relative times like "2 years ago" down, for the
//! `floor-relative-time` tweak ([`phoenix_sigs::locate::floor_relative_time`]).
//!
//! Sends the relative time picker's and its refresh timer's `round` calls to
//! `floor` through a thunk in `round`'s padding, and moves the timer's three
//! half-step constants to whole steps.
//!
//! The thunk stays once written: a thread may be between a `call` and the
//! thunk's `jmp` when the calls are put back, and nothing else runs the
//! padding.

use phoenix_sigs::locate::floor_relative_time;

use crate::patch_hold::PatchHold;

/// The thunk's two pieces lead the locator's patches.
static PATCH: PatchHold = PatchHold::keeping("floor relative time", 2);

pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(
      crate::located::get("floor_relative_time::floor_rounding", || {
         floor_relative_time::floor_rounding(ix)
      })
      .map(Vec::from),
   );
}

pub fn acquire() -> bool {
   PATCH.acquire()
}

pub fn release() {
   PATCH.release();
}
