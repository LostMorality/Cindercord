//! Keeps Discord where it would land on start instead of the Quest Home, for
//! the `no-quests-on-startup` tweak
//! ([`phoenix_sigs::locate::no_quests_on_startup`]).
//!
//! Patches the workspace's startup check to skip the quest campaign redirect
//! whatever the campaign gate answers.

use phoenix_sigs::locate::no_quests_on_startup;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("quests on startup");

/// Finds this build's sites, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(crate::located::get(
      "no_quests_on_startup::startup_redirect",
      || no_quests_on_startup::startup_redirect(ix),
   ));
}

pub fn acquire() -> bool {
   PATCH.acquire()
}

pub fn release() {
   PATCH.release();
}
