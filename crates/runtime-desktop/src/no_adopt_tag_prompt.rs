//! The prompt to adopt a server tag no longer shows. For the `no-adopt-tag-
//! prompt` tweak ([`phoenix_sigs::locate::no_adopt_tag_prompt`]).
//!
//! Patches both of the user panel's coachmark guards, the newly available tag
//! and the updated tag, to skip the popover's build.

use phoenix_sigs::locate::no_adopt_tag_prompt;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("adopt tag prompt");

/// Finds this build's sites, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(crate::located::get(
      "no_adopt_tag_prompt::coachmarks",
      || no_adopt_tag_prompt::coachmarks(ix),
   ));
}

pub fn acquire() -> bool {
   PATCH.acquire()
}

pub fn release() {
   PATCH.release();
}
