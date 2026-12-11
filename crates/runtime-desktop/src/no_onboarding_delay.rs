//! Leaves a server's onboarding welcome cover at once, for the
//! `no-onboarding-delay` tweak ([`phoenix_sigs::locate::no_onboarding_delay`]).
//!
//! Zeroes the cover's 3-second timer, so the page moves to its first question
//! on the timer task's first poll.

use phoenix_sigs::locate::no_onboarding_delay;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("no onboarding delay");

pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(
      crate::located::get("no_onboarding_delay::cover_delay", || {
         no_onboarding_delay::cover_delay(ix)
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
