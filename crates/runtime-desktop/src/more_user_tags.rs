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

/// Tags already drawn keep their text until their row builds again, and
/// rows Discord keeps as cached views only do on a forced redraw.
pub fn acquire() -> bool {
   let held = PATCH.acquire();
   if held {
      crate::accessories::invalidate_discord_windows();
   }
   held
}

pub fn release() {
   PATCH.release();
   crate::accessories::invalidate_discord_windows();
}
