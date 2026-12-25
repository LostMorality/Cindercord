//! Keeps the typing dots still, for the `still-typing-dots` tweak
//! ([`phoenix_sigs::locate::still_typing_dots`]).
//!
//! Dots on screen stop or start moving when Discord next draws them, which it
//! is asked to do at once.

use phoenix_sigs::locate::still_typing_dots;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("typing dots");

/// Finds this build's sites, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(crate::located::get("still_typing_dots::still", || {
      still_typing_dots::still(ix)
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
