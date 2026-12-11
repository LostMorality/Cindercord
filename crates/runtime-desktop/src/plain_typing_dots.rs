//! Shows the plain typing dots for everyone instead of their custom typing
//! style, for the `plain-typing-dots` tweak
//! ([`phoenix_sigs::locate::plain_typing_dots`]).
//!
//! Patches the typing bar's two style checks to always take the no-style
//! branch, so it draws the dots and the plain "is typing" text.

use phoenix_sigs::locate::plain_typing_dots;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("typing styles");

/// Finds this build's sites, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(crate::located::get(
      "plain_typing_dots::style_checks",
      || plain_typing_dots::style_checks(ix),
   ));
}

pub fn acquire() -> bool {
   PATCH.acquire()
}

pub fn release() {
   PATCH.release();
}
