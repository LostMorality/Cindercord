//! The client takes the linked Spotify account as Premium, so Listen Along
//! works on a free one. For the `spotify-premium` tweak
//! ([`phoenix_sigs::locate::spotify_premium`]).
//!
//! Patches the account sync's `product == "premium"` test to store true.

use phoenix_sigs::locate::spotify_premium;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("Spotify premium check");

/// Finds this build's sites, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(crate::located::get(
      "spotify_premium::premium_check",
      || spotify_premium::premium_check(ix),
   ));
}

pub fn acquire() -> bool {
   PATCH.acquire()
}

pub fn release() {
   PATCH.release();
}
