//! Hides the activity cards section at the top of the server member list,
//! for the `remove-activity-section` tweak
//! ([`phoenix_sigs::locate::remove_activity_section`]).
//!
//! Patches the member list's read of the friends crate's activity renderer to
//! always take the client's own "no renderer" fallback, so both member lists
//! get an empty element in place of the "Activity" header and its cards.

use phoenix_sigs::locate::remove_activity_section;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("member list activity section");

/// Finds this build's site, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(crate::located::get(
      "remove_activity_section::section_branch",
      || remove_activity_section::section_branch(ix),
   ));
}

pub fn acquire() -> bool {
   PATCH.acquire()
}

pub fn release() {
   PATCH.release();
}
