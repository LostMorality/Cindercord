//! Discord's own element for a video file played in a loop, silent, for a
//! theme's background. Media Foundation decodes it on Windows and `GStreamer`
//! on Linux, as they do the videos in messages.

use std::{
   ffi::c_void,
   fmt::Write as _,
   mem::MaybeUninit,
   ptr,
   sync::OnceLock,
};

use phoenix_sigs::locate::loop_video::LoopVideo;

use crate::gpui::{
   self,
   RawAnyElement,
   SharedString,
};

/// `(out, &video, window, cx)`: an `Option<AnyElement>`, 0 in its first word
/// for `None`.
type RenderFn = unsafe extern "C" fn(
   *mut RawAnyElement,
   *const Video,
   *mut c_void,
   *mut c_void,
) -> *mut RawAnyElement;

static FOUND: OnceLock<LoopVideo> = OnceLock::new();

/// Discord's description of a video, all but its kind and file left out.
#[repr(C)]
struct Video {
   kind: u64,
   file: SharedString,
   rest: [u8; LoopVideo::CAP - 32],
}

pub fn install(ix: &crate::located::LazyIndex<'_>) {
   match crate::located::LOOP_VIDEO.get(ix) {
      Ok(found) => {
         log::info!("background videos: {found:x?}");
         let _ = FOUND.set(found);
      },
      Err(err) => log::warn!("background videos: {err}"),
   }
}

/// Whether this Discord has the element.
pub fn plays() -> bool {
   FOUND.get().is_some()
}

/// What Discord opens the file at `path` by: `GStreamer` takes a URI alone.
pub fn source(path: &str) -> String {
   if cfg!(windows) {
      // Windows' form of a resolved path, which not every reader takes.
      return path.strip_prefix(r"\\?\").unwrap_or(path).to_owned();
   }
   let mut uri = "file://".to_owned();
   for byte in path.bytes() {
      if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
         uri.push(byte.into());
      } else {
         let _ = write!(uri, "%{byte:02X}");
      }
   }
   uri
}

/// The element playing `file`, its [`source`], as large as the box it is put
/// in. Discord keeps its player under the IDs around it.
pub fn element(file: &str, window: usize, app: *mut c_void) -> Option<RawAnyElement> {
   let found = FOUND.get()?;
   let mut video = Video {
      kind: LoopVideo::KIND,
      file: SharedString::from_static(gpui::intern_str(file)),
      rest: [0; LoopVideo::CAP - 32],
   };
   let absent = found.absent.iter().map(|&at| (at, 0xFF));
   let flags = (found.flags..).zip(LoopVideo::PLAYING);
   for (at, byte) in absent.chain(flags) {
      *video.rest.get_mut(at.checked_sub(32)?)? = byte;
   }
   let mut out = MaybeUninit::<RawAnyElement>::zeroed();
   // SAFETY: the render `sigs` found and how it reads a video of this kind,
   // which it copies. The window is being laid out on this thread, and `app` is
   // the live one.
   unsafe {
      let render = std::mem::transmute::<usize, RenderFn>(found.render);
      render(
         out.as_mut_ptr(),
         &raw const video,
         ptr::with_exposed_provenance_mut(window),
         app,
      );
      (out.as_ptr().cast::<usize>().read() != 0).then(|| out.assume_init())
   }
}

#[cfg(test)]
mod tests {
   #[test]
   fn a_file_is_opened_by_what_its_player_reads() {
      let (path, read) = if cfg!(windows) {
         (r"\\?\C:\My themes\sky #1.mp4", r"C:\My themes\sky #1.mp4")
      } else {
         (
            "/my themes/sky #1 \u{fc}.mp4",
            "file:///my%20themes/sky%20%231%20%C3%BC.mp4",
         )
      };
      assert_eq!(super::source(path), read);
   }
}
