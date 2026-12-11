//! Opening Discord's media viewer on any pictures and videos (wasm
//! `ui.open-media`, JS `phoenix.ui.openMediaViewer`), and the magnifier
//! plugins like ImageZoom set on it (`ui.set-media-lens`,
//! `phoenix.ui.setMediaLens`).
//!
//! The viewer's opener for arbitrary items is not hooked yet: the avatar
//! viewer ([`crate::avatar_viewer`], [`phoenix_sigs::locate::media_viewer`])
//! only builds one picture. Until it is, both answer `not-found-in-this-build`, which plugins treat as "open it in the browser".
//!
//! What opening one takes: the desktop crate turns a six-variant request
//! (attachment, avatar, galleries of embeds and the like) into a
//! `Result<ViewerStart, _>` in one function that calls every
//! `ops/media_viewer.rs` op, and each of its callers then mounts the
//! `discord_desktop_media_viewer::view::Viewer` itself with its own window and
//! app. No one function takes a finished `ViewerStart` and opens it, so the
//! runtime would have to build a request and replay a caller's mount on the
//! UI thread. The lens needs a render hook in that `Viewer` on top.

use phoenix_runtime::{
   MediaItem,
   MediaLens,
   UiRefusal,
};

/// Opens the viewer on `items` at `index`. No build's opener is hooked yet,
/// so a valid request answers `not-found-in-this-build`.
pub fn open(items: &[MediaItem], index: usize) -> Result<(), UiRefusal> {
   if index >= items.len() {
      return Err(UiRefusal::Failed);
   }
   Err(UiRefusal::NotFoundInThisBuild)
}

/// Puts a lens on the viewer as `id`. With no viewer hook there is nothing
/// to draw it on.
pub fn lens_added(_id: u64, _lens: MediaLens) -> Result<(), UiRefusal> {
   Err(UiRefusal::NotFoundInThisBuild)
}

/// Drops lens `id`. None is ever held, see [`lens_added`].
pub fn lens_removed(_id: u64) {}
