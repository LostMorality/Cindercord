//! Forwarding skips the client's NSFW channel check, for the
//! `no-forward-nsfw-check` tweak ([`phoenix_sigs::locate::no_forward_nsfw_check`]).
//!
//! Patches the forward checker's two NSFW refusals never to refuse, so the
//! picker lists NSFW-sourced messages' destinations and the forward goes out.

use phoenix_sigs::locate::no_forward_nsfw_check;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("forward NSFW check");

/// Finds this build's sites, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(crate::located::get(
      "no_forward_nsfw_check::refusals",
      || no_forward_nsfw_check::refusals(ix),
   ));
}

pub fn acquire() -> bool {
   PATCH.acquire()
}

pub fn release() {
   PATCH.release();
}
