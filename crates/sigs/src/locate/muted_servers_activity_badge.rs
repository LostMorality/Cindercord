//! The site the `muted-servers-activity-badge` tweak would patch. Muted servers
//! keep their activity badge in the server list.
//!
//! The web original drops the mute test the guild media state store runs, so
//! a muted server still reports voice, video, streams and events. Natively the
//! rail tile builder (it loads `rail-guild`) copies a media state from its item
//! and draws the badge when the state is set, and the folder badge (it loads
//! `guild-folder-media-badge`) does the same over its guilds. The selector
//! that fills that state, and so the mute test inside it, is not located yet,
//! so the locator answers that and returns no patch.

use crate::{
   Found,
   index::Index,
   locate::CodePatch,
};

/// The patches that keep a muted server's media state.
pub fn muted_media_state(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   if ix
      .literal(b"guild-folder-media-badge")
      .into_iter()
      .next()
      .is_none()
   {
      return Err("no guild media badge in this build".to_owned());
   }
   Err("the guild mute test on the media badge is not located".to_owned())
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   muted_media_state(ix).map(|patches| format!("{patches:x?}"))
}
