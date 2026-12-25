//! Keeps the channels a server moved into its Server Guide in the channel
//! list. For the `show-resource-channels` tweak
//! ([`phoenix_sigs::locate::channel_rows`]).
//!
//! The patch skips the test for `IS_GUILD_RESOURCE_CHANNEL`, so such a channel
//! is listed by the same rules as any other. The list on screen is drawn again
//! at once.

use phoenix_sigs::locate::channel_rows;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("resource channels");

/// Finds this build's site, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(crate::located::get("channel_rows::resource_test", || {
      channel_rows::resource_test(ix)
   }));
}

pub fn acquire() -> bool {
   let held = PATCH.acquire();
   if held {
      crate::mana_theme::repaint();
   }
   held
}

pub fn release() {
   PATCH.release();
   crate::mana_theme::repaint();
}
