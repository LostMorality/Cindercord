//! Keeps the text of a message that is one link to an inline image or GIF,
//! for the `keep-image-links` tweak
//! ([`phoenix_sigs::locate::keep_image_links`]).

use phoenix_sigs::locate::keep_image_links;

use crate::patch_hold::PatchHold;

static PATCH: PatchHold = PatchHold::new("keep image links");

pub fn install(ix: &crate::located::LazyIndex<'_>) {
   PATCH.install(
      crate::located::get("keep_image_links::keep_links", || {
         keep_image_links::keep_links(ix)
      })
      .map(|patch| vec![patch]),
   );
}

pub fn acquire() -> bool {
   PATCH.acquire()
}

pub fn release() {
   PATCH.release();
}
