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

use std::sync::atomic::{
   AtomicUsize,
   Ordering,
};

use phoenix_runtime::markup::FLOOR_RELATIVE;
use phoenix_sigs::locate::floor_relative_time;

use crate::patch_hold::PatchHold;

/// The thunk's two pieces lead the locator's patches.
static PATCH: PatchHold = PatchHold::keeping("floor relative time", 2);

/// Holders, so the host's own relative timestamps floor while any is held.
static HOLDERS: AtomicUsize = AtomicUsize::new(0);

pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(
      crate::located::get("floor_relative_time::floor_rounding", || {
         floor_relative_time::floor_rounding(ix)
      })
      .map(Vec::from),
   );
}

pub fn acquire() -> bool {
   if !PATCH.acquire() {
      return false;
   }
   HOLDERS.fetch_add(1, Ordering::Relaxed);
   FLOOR_RELATIVE.store(true, Ordering::Relaxed);
   true
}

pub fn release() {
   PATCH.release();
   if HOLDERS.fetch_sub(1, Ordering::Relaxed) == 1 {
      FLOOR_RELATIVE.store(false, Ordering::Relaxed);
   }
}
