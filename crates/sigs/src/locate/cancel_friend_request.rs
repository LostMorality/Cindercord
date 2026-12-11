//! The `cancel-friend-request` tweak's site, which this client has no byte
//! patch for.
//!
//! On web, a profile you sent a request to shows a disabled "Friend Request
//! Sent" button that the original plugin turns into a cancel button. Windows
//! 2.0.100825 shows no disabled button there: the relationship button, built
//! by the one function with panics in `nav/profile/actions.rs` that loads
//! `FRIENDS_REQUEST_STATUS_OUTGOING`, is a menu trigger (`prof-rel-trigger`)
//! for friends and outgoing requests alike, labelled "Friend" or "Outgoing
//! Friend Request". Relabelling it and giving it a cancel action would need new
//! code, not a changed branch, so the locator confirms that shape and answers
//! why nothing is patched. The plugin's profile menu action cancels instead.

use crate::{
   Found,
   index::Index,
   locate::CodePatch,
};

/// Never any patches: the outgoing request button is checked to still be the
/// relationship menu trigger described above, and an error says so. A build
/// that changes the shape answers that the trigger was not found, so a
/// patch can be looked for again.
pub fn pending_button(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   let trigger = ix
      .literal(b"FRIENDS_REQUEST_STATUS_OUTGOING")
      .and(&ix.source("nav/profile/actions.rs"))
      .one("profile relationship button")?;
   if ix
      .literal(b"prof-rel-trigger")
      .and(&ix.funcs([trigger.start]))
      .is_empty()
   {
      return Err(format!(
         "the profile relationship button {trigger:?} is no longer a menu trigger"
      ));
   }
   Err(format!(
      "the outgoing request button {trigger:?} is a relationship menu trigger, not a disabled \
       button, so there is no branch to patch"
   ))
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   pending_button(ix).map(|patches| format!("{patches:x?}"))
}
