//! Dialogs open and close without their 300 ms animation, for the
//! `no-modal-animation` tweak ([`phoenix_sigs::locate::no_modal_animation`]).
//!
//! Gives the workspace modal card's springs the variant that runs no
//! transition, and zeroes the 300 ms a closed layer stays mounted.

use phoenix_sigs::locate::no_modal_animation;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("modal animation");

/// Finds this build's sites, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(crate::located::get("no_modal_animation::modal_layer", || {
      no_modal_animation::modal_layer(ix)
   }));
}

pub fn acquire() -> bool {
   PATCH.acquire()
}

pub fn release() {
   PATCH.release();
}
