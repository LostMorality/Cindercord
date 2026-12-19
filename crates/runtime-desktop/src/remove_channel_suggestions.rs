//! Hides the "Suggested" section of the server channel list, for the
//! `remove-channel-suggestions` tweak
//! ([`phoenix_sigs::locate::remove_channel_suggestions`]).
//!
//! Patches the entry builder's "nothing suggested" flag to always start set,
//! so it skips the section header, its rows and its divider, as it does for a
//! server with no suggested channels.

use phoenix_sigs::locate::remove_channel_suggestions;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("channel list suggested section");

/// Finds this build's site, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(crate::located::get(
      "remove_channel_suggestions::suggested_flag",
      || remove_channel_suggestions::suggested_flag(ix),
   ));
}

pub fn acquire() -> bool {
   PATCH.acquire()
}

pub fn release() {
   PATCH.release();
}
