//! Keeps Discord where it would land on start instead of the Quest Home, for
//! the `no-quests-on-startup` tweak
//! ([`phoenix_sigs::locate::no_quests_on_startup`]).
//!
//! Patches the workspace's startup check to skip the quest campaign redirect
//! whatever the campaign gate answers. A build without the redirect already
//! does what the tweak asks, so there it holds nothing.

use std::sync::atomic::{
   AtomicBool,
   Ordering,
};

use phoenix_sigs::locate::no_quests_on_startup;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("quests on startup");
/// Whether this build never redirects.
static NEVER: AtomicBool = AtomicBool::new(false);

/// Finds this build's sites, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   let found = crate::located::get("no_quests_on_startup::startup_redirect", || {
      no_quests_on_startup::startup_redirect(ix)
   });
   if found.as_ref().is_ok_and(Vec::is_empty) {
      log::info!("quests on startup: this build never redirects");
      NEVER.store(true, Ordering::Relaxed);
      return;
   }
   PATCH.install(found);
}

pub fn acquire() -> bool {
   NEVER.load(Ordering::Relaxed) || PATCH.acquire()
}

pub fn release() {
   if !NEVER.load(Ordering::Relaxed) {
      PATCH.release();
   }
}
