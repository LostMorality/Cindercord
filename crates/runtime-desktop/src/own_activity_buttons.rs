//! Draws the buttons on the user's own activity card, for the
//! `own-activity-buttons` tweak
//! ([`phoenix_sigs::locate::own_activity_buttons`]).

use phoenix_sigs::locate::own_activity_buttons;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("own activity buttons");

/// Finds this build's site, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(crate::located::get("own_activity_buttons::own_card_branch", || {
      own_activity_buttons::own_card_branch(ix)
   }));
}

pub fn acquire() -> bool {
   PATCH.acquire()
}

pub fn release() {
   PATCH.release();
}
