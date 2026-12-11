//! Role and permission edits skip the lockout prevention check ("Pretty sure
//! you don't want to do this"). For the `no-permission-lockout` tweak
//! ([`phoenix_sigs::locate::no_permission_lockout`]).
//!
//! Patches the `jne` to the self-deny dialog so the edit is saved.

use phoenix_sigs::locate::no_permission_lockout;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("permission lockout check");

/// Finds this build's sites, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(crate::located::get(
      "no_permission_lockout::lockout_check",
      || no_permission_lockout::lockout_check(ix),
   ));
}

pub fn acquire() -> bool {
   PATCH.acquire()
}

pub fn release() {
   PATCH.release();
}
