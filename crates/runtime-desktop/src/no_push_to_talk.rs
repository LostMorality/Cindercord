//! Stops voice channels without Use Voice Activity from forcing push to
//! talk, for the `no-push-to-talk` tweak
//! ([`phoenix_sigs::locate::no_push_to_talk`]).
//!
//! The client's voice activity permission test always answers yes while held.
//! The server can still enforce the permission.

use phoenix_sigs::locate::no_push_to_talk;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("no push to talk");

pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(
      crate::located::get("no_push_to_talk::use_vad_gate", || {
         no_push_to_talk::use_vad_gate(ix)
      })
      .map(|patch| vec![patch]),
   );
}

pub fn acquire() -> bool {
   PATCH.acquire()
}

pub fn release() {
   PATCH.release();
}
