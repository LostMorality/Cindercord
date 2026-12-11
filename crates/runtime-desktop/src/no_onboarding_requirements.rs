//! Channel and permission edits skip the check that keeps a server compatible
//! with onboarding. For the `no-onboarding-requirements` tweak
//! ([`phoenix_sigs::locate::no_onboarding_requirements`]).
//!
//! Patches the two edit checks and the delete check so each takes its
//! save or plain-confirm path.

use phoenix_sigs::locate::no_onboarding_requirements;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("onboarding requirements check");

/// Finds this build's sites, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(crate::located::get(
      "no_onboarding_requirements::onboarding_checks",
      || no_onboarding_requirements::onboarding_checks(ix),
   ));
}

pub fn acquire() -> bool {
   PATCH.acquire()
}

pub fn release() {
   PATCH.release();
}
