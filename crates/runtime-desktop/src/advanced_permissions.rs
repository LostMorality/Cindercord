//! A channel's permission page opens on its advanced view. For the `advanced-
//! permissions` tweak ([`phoenix_sigs::locate::advanced_permissions`]).
//!
//! Patches the page state's start from the saved setting to the advanced view.

use phoenix_sigs::locate::advanced_permissions;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("advanced permissions");

/// Finds this build's sites, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(crate::located::get(
      "advanced_permissions::advanced_mode",
      || advanced_permissions::advanced_mode(ix),
   ));
}

pub fn acquire() -> bool {
   PATCH.acquire()
}

pub fn release() {
   PATCH.release();
}
