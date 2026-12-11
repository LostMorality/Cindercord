//! Muted servers keep their activity badge in the server list. For the
//! `muted-servers-activity-badge` tweak
//! ([`phoenix_sigs::locate::muted_servers_activity_badge`]).
//!
//! The patch skips the guild mute test that empties a server's media state,
//! so a muted server's voice, video, stream and event badge still shows.

use phoenix_sigs::locate::muted_servers_activity_badge;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("muted server badge");

/// Finds this build's sites, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(crate::located::get(
      "muted_servers_activity_badge::muted_media_state",
      || muted_servers_activity_badge::muted_media_state(ix),
   ));
}

pub fn acquire() -> bool {
   PATCH.acquire()
}

pub fn release() {
   PATCH.release();
}
