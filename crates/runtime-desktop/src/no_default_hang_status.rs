//! Joining voice no longer sets the automatic default hang status. One you
//! pick yourself stays. For the `no-default-hang-status` tweak
//! ([`phoenix_sigs::locate::no_default_hang_status`]).
//!
//! The native client sets no default hang status, so the locator finds
//! nothing to patch and taking the tweak answers `not-found-in-this-build`.

use phoenix_sigs::locate::no_default_hang_status;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("default hang status");

/// Finds this build's sites, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(crate::located::get(
      "no_default_hang_status::default_hang_status",
      || no_default_hang_status::default_hang_status(ix),
   ));
}

pub fn acquire() -> bool {
   PATCH.acquire()
}

pub fn release() {
   PATCH.release();
}
