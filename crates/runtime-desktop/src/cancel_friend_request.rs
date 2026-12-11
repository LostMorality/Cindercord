//! A profile you sent a friend request to offers to cancel it in place of a
//! disabled Pending button. For the `cancel-friend-request` tweak
//! ([`phoenix_sigs::locate::cancel_friend_request`]).
//!
//! This client's outgoing request button is a relationship menu trigger, not
//! a disabled button, so the locator finds nothing to patch and taking the
//! tweak answers `not-found-in-this-build`; the plugin's menu action cancels.

use phoenix_sigs::locate::cancel_friend_request;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("friend request button");

/// Finds this build's sites, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(crate::located::get(
      "cancel_friend_request::pending_button",
      || cancel_friend_request::pending_button(ix),
   ));
}

pub fn acquire() -> bool {
   PATCH.acquire()
}

pub fn release() {
   PATCH.release();
}
