//! Holds the account panel's second line on the username, for the
//! `always-show-username` tweak ([`phoenix_sigs::locate::user_panel_roll`]).

use phoenix_sigs::locate::user_panel_roll;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("account panel roll");

/// Finds this build's site, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(crate::located::get("user_panel_roll::held", || user_panel_roll::held(ix)));
}

pub fn acquire() -> bool {
   PATCH.acquire()
}

pub fn release() {
   PATCH.release();
}
