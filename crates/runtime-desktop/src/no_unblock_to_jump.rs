//! Lets jumps to messages by blocked, ignored or likely-spam users go ahead
//! without the unblock dialog, for the `no-unblock-to-jump` tweak
//! ([`phoenix_sigs::locate::no_unblock_to_jump`]).
//!
//! Patches the dialog's dispatch to its allowed case and every gate's caller
//! to jump whatever the gate answered.

use phoenix_sigs::locate::no_unblock_to_jump;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("no unblock to jump");

pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(crate::located::get(
      "no_unblock_to_jump::jump_gates",
      || no_unblock_to_jump::jump_gates(ix),
   ));
}

pub fn acquire() -> bool {
   PATCH.acquire()
}

pub fn release() {
   PATCH.release();
}
