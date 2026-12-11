//! Opening a blocked user's profile skips the prompt asking whether to view it.
//! For the `skip-blocked-profile-prompt` tweak
//! ([`phoenix_sigs::locate::skip_blocked_profile_prompt`]).

use phoenix_sigs::locate::skip_blocked_profile_prompt;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("blocked profile prompt");

/// Finds this build's sites, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(crate::located::get(
      "skip_blocked_profile_prompt::restriction_checks",
      || skip_blocked_profile_prompt::restriction_checks(ix),
   ));
}

pub fn acquire() -> bool {
   PATCH.acquire()
}

pub fn release() {
   PATCH.release();
}
