//! Turns the APP tag back into BOT, the original's "Replaces app for bot"
//! switch, for the `more-user-tags` tweak
//! ([`phoenix_sigs::locate::more_user_tags`]). The extra role tags themselves
//! are drawn by the plugin.

use phoenix_sigs::locate::more_user_tags;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("user tags");

/// Finds this build's sites, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(crate::located::get("more_user_tags::bot_tags", || {
      more_user_tags::bot_tags(ix)
   }));
}

pub fn acquire() -> bool {
   PATCH.acquire()
}

pub fn release() {
   PATCH.release();
}
