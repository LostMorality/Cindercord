//! A profile you sent a friend request to offers to cancel it in place of a
//! disabled Pending button. For the `cancel-friend-request` tweak
//! ([`phoenix_sigs::locate::cancel_friend_request`]).
//!
//! This client's outgoing request button is a relationship menu trigger, not
//! a disabled button, so there is nothing to patch and taking the tweak
//! answers `not-found-in-this-build`; the plugin's profile button and user
//! menu action cancel instead. That shape is logged as expected rather than
//! as a failed patch, so patch health only flags a build where the button
//! changed and a patch should be looked for again.

use phoenix_sigs::locate::cancel_friend_request;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("friend request button");

/// Finds this build's sites, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   let found = crate::located::get("cancel_friend_request::pending_button", || {
      cancel_friend_request::pending_button(ix)
   });
   if found.is_err()
      && let Ok(trigger) =
         crate::located::get("cancel_friend_request::relationship_trigger", || {
            cancel_friend_request::relationship_trigger(ix)
         })
   {
      log::info!(
         "friend request button: {trigger:#x} is a relationship menu trigger, nothing to patch; \
          the plugin's profile button cancels instead"
      );
      return;
   }
   PATCH.install(found);
}

pub fn acquire() -> bool {
   PATCH.acquire()
}

pub fn release() {
   PATCH.release();
}
