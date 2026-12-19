//! Compact message display shows the author's role icon like cozy does. For
//! the `force-role-icon` tweak ([`phoenix_sigs::locate::force_role_icon`]).
//!
//! The patch drops the message row's compact-only test of the role icon, so
//! a compact row looks the icon up whenever a cozy row would.

use phoenix_sigs::locate::force_role_icon;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("compact role icon");

/// Finds this build's site, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(crate::located::get("force_role_icon::compact_role_icon", || {
      force_role_icon::compact_role_icon(ix)
   }));
}

pub fn acquire() -> bool {
   PATCH.acquire()
}

pub fn release() {
   PATCH.release();
}
