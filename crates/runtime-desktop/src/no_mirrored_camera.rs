//! Shows your own camera preview unmirrored, for the `no-mirrored-camera`
//! tweak ([`phoenix_sigs::locate::no_mirrored_camera`]).
//!
//! Patches the camera preview path to pass no extra mirror to the frame
//! turn, so your preview is drawn with the turn the frame carries, the same
//! way other people's video is drawn.

use phoenix_sigs::locate::no_mirrored_camera;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("camera preview mirror");

/// Finds this build's site, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(crate::located::get(
      "no_mirrored_camera::preview_flip",
      || no_mirrored_camera::preview_flip(ix),
   ));
}

pub fn acquire() -> bool {
   PATCH.acquire()
}

pub fn release() {
   PATCH.release();
}
