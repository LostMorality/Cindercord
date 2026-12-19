//! Every profile badge shows, with no cap of six and no `+N` chip. For the
//! `show-all-badges` tweak ([`phoenix_sigs::locate::show_all_badges`]).
//!
//! The patch skips the badge layout helper's collapse, which truncates the
//! list to six and counts the rest as overflow.

use phoenix_sigs::locate::show_all_badges;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("badge cap");

/// Finds this build's site, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(
      crate::located::get("show_all_badges::show_all", || {
         show_all_badges::show_all(ix)
      })
      .map(|patch| vec![patch]),
   );
}

pub fn acquire() -> bool {
   PATCH.acquire()
}

pub fn release() {
   PATCH.release();
}
