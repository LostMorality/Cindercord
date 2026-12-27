//! Keeps the typing dots still, for the `no-animation-typing-dots` tweak
//! ([`phoenix_sigs::locate::still_typing_dots`]). Where those settings are not
//! found, `typing_dots` stops the chat's dots on Windows x86-64.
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

#[cfg(all(windows, x86_desktop))]
pub fn found() -> bool {
   PATCH.found()
}

pub fn acquire() -> bool {
   let held = PATCH.acquire();
   #[cfg(all(windows, x86_desktop))]
   let held = held || crate::typing_dots::ready();
   if held {
      crate::mana_theme::repaint();
   }
   held
}

pub fn release() {
   PATCH.release();
   crate::mana_theme::repaint();
}
