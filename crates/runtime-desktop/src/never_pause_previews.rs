//! Keeps a call's streams and videos playing while Discord is unfocused,
//! hidden or minimized. For the `never-pause-previews` tweak
//! ([`phoenix_sigs::locate::pause_previews`]).
//!
//! The patches answer the tests that pause them with "in view": the renderer's
//! and the voice engine's for a hidden window, the one of the picture in
//! picture window and the one of your own stream's tile. Discord asks again
//! when a window's state changes, so a hold taken while hidden works from then.

use phoenix_sigs::locate::pause_previews;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("preview pause");

/// Finds this build's sites, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(crate::located::get("pause_previews::never_pause", || {
      pause_previews::never_pause(ix)
   }));
}

pub fn acquire() -> bool {
   PATCH.acquire()
}

pub fn release() {
   PATCH.release();
}
