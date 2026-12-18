//! The site the `no-default-hang-status` tweak would patch. Joining voice no
//! longer sets the automatic default hang status. One you pick yourself stays.
//!
//! The web client picks "Chilling" as a hang status when you join voice. The
//! native client has no hang status presets: `HANG_STATUS` is only an activity
//! kind in analytics and a pair of dismissible-content keys, and none of the
//! preset texts or their `CHILLING` key are in the image. With no default set
//! there is nothing to patch, so the locator answers `None` for such a build
//! (nothing to do, not a miss) and a miss only once a build ships the presets.

use crate::{
   Found,
   index::Index,
   locate::CodePatch,
};

/// The preset key and texts a build with automatic hang statuses carries.
const PRESETS: [&[u8]; 3] = [b"CHILLING", b"Hang Status", b"HANG_STATUS_CHILLING"];

/// The patches that keep joining voice from setting a hang status, or `None`
/// when this build sets no automatic hang status at all.
pub fn default_hang_status(ix: &Index<'_>) -> Found<Option<Vec<CodePatch>>> {
   let found = PRESETS
      .iter()
      .filter(|preset| !ix.text(preset).is_empty())
      .map(|preset| String::from_utf8_lossy(preset).into_owned())
      .collect::<Vec<_>>();
   if found.is_empty() {
      Ok(None)
   } else {
      Err(format!(
         "hang status presets {found:?} are here but their default is not located"
      ))
   }
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   default_hang_status(ix).map(|patches| {
      patches.map_or_else(
         || "none: this build sets no automatic hang status".to_owned(),
         |patches| format!("{patches:x?}"),
      )
   })
}
