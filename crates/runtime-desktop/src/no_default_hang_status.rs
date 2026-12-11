//! Joining voice no longer sets the automatic default hang status. One you
//! pick yourself stays. For the `no-default-hang-status` tweak
//! ([`phoenix_sigs::locate::no_default_hang_status`]).
//!
//! The native client sets no default hang status, so the locator answers
//! `None`, which is logged as info rather than a failed patch, and taking the
//! tweak answers `not-found-in-this-build`.

use phoenix_sigs::locate::no_default_hang_status;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("default hang status");

/// Finds this build's sites, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   match crate::located::get("no_default_hang_status::default_hang_status", || {
      no_default_hang_status::default_hang_status(ix)
   }) {
      Ok(None) => log::info!("default hang status: this build sets none, nothing to patch"),
      found => PATCH.install(found.map(Option::unwrap_or_default)),
   }
}

pub fn acquire() -> bool {
   PATCH.acquire()
}

pub fn release() {
   PATCH.release();
}
