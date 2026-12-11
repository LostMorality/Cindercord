//! Pinning and unpinning a message skip Discord's confirm dialog. For the
//! `bypass-pin-prompt` tweak ([`phoenix_sigs::locate::bypass_pin_prompt`]).

use phoenix_sigs::locate::bypass_pin_prompt;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("pin prompt");

/// Finds this build's sites, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(crate::located::get("bypass_pin_prompt::act_now", || {
      bypass_pin_prompt::act_now(ix)
   }));
}

pub fn acquire() -> bool {
   PATCH.acquire()
}

pub fn release() {
   PATCH.release();
}
