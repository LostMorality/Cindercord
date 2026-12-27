//! Lets jumps to messages by blocked, ignored or likely-spam users go ahead
//! without the unblock dialog, for the `no-unblock-to-jump` tweak
//! ([`phoenix_sigs::locate::no_unblock_to_jump`]).
//!
//! Patches the dialog's dispatch to its allowed case and every gate's caller
//! to jump whatever the gate answered. Where those are not found, `jump_gate`
//! skips the blocked and ignored prompts alone on Windows x86-64.

use phoenix_sigs::locate::no_unblock_to_jump;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("no unblock to jump");

pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(crate::located::get(
      "no_unblock_to_jump::jump_gates",
      || no_unblock_to_jump::jump_gates(ix),
   ));
   #[cfg(all(windows, x86_desktop))]
   if !PATCH.found() {
      crate::jump_gate::install(ix);
   }
}

pub fn acquire() -> bool {
   #[cfg(all(windows, x86_desktop))]
   if !PATCH.found() {
      return crate::jump_gate::acquire();
   }
   PATCH.acquire()
}

pub fn release() {
   #[cfg(all(windows, x86_desktop))]
   if !PATCH.found() {
      crate::jump_gate::release();
      return;
   }
   PATCH.release();
}
