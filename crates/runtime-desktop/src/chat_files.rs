//! Files dropped on or pasted into a chat, offered to plugins before Discord
//! stages them, and files a plugin stages in their place (`dropped-files` in
//! the WIT).
//!
//! Both of the chat pane's ways in are hooked (see
//! [`phoenix_sigs::locate::chat_files`]). When a plugin takes the files, the
//! original still runs, on an emptied vector, so the drop overlay closes and
//! the message box gets the focus as after any drop. Staging needs the pane
//! and its context, which only its own draw hands out, so it waits for the
//! channel's next one and goes through Discord's own function.

use std::{
   ffi::OsStr,
   panic::{
      AssertUnwindSafe,
      catch_unwind,
   },
   path::PathBuf,
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
   },
};

use phoenix_hook::image::Image;
use phoenix_runtime::UiRefusal;

/// `files_dropped(&mut pane, paths, shift, &mut Window, &mut Context)`.
type DroppedFn = unsafe extern "C" fn(*mut u8, *mut RawVec, bool, usize, usize);
/// `add_files(&mut pane, paths, source, source_len, &mut Context) -> bool`.
type AddFn = unsafe extern "C" fn(*mut u8, *mut RawVec, *const u8, usize, usize) -> bool;

/// Discord's `Vec<PathBuf>`, which the call it is passed to owns.
#[repr(C)]
struct RawVec {
   cap: usize,
   ptr: *mut RawPath,
   len: usize,
}

/// Windows' `PathBuf`: WTF-8 bytes, and whether they are known to be UTF-8.
#[repr(C)]
struct RawPath {
   cap:  usize,
   ptr:  *mut u8,
   len:  usize,
   utf8: bool,
}

const PASTED: &str = "clipboard";
/// More than a drop's paths ever hold, for a vector that is none.
const MAX_PATHS: usize = 1 << 16;
const MAX_PATH: usize = 1 << 17;

/// `ChatPaneView`'s `Option<ChannelId>`, as `crate::sticker` reads it.
const CHANNEL_SOME: u32 = 1;
const CHANNEL_ID: usize = 8;

// Apart, so that a detour whose neighbour could not be hooked still finds its
// own original.
static ON_DROP: OnceLock<DroppedFn> = OnceLock::new();
static ON_ADD: OnceLock<AddFn> = OnceLock::new();

struct Staging {
   /// The account whose message box they go to.
   account: Option<u64>,
   channel: u64,
   pasted:  bool,
   paths:   Vec<PathBuf>,
}

static STAGING: Mutex<Vec<Staging>> = Mutex::new(Vec::new());

/// Hooks both from [`crate::prepare`], before Discord's threads run.
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = match crate::located::CHAT_FILES.get(ix) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("chat files: {err}, plugins don't see dropped files");
         return;
      },
   };
   // SAFETY: runs before Discord's threads, and the locator matched both
   // methods, whose arguments the detours take and pass on.
   unsafe {
      if let Some(original) = crate::hook::<AddFn>(
         image,
         found.add_files,
         added as *const () as usize,
         "pasted files",
      ) {
         let _ = ON_ADD.set(original);
      }
      if let Some(original) = crate::hook::<DroppedFn>(
         image,
         found.files_dropped,
         dropped as *const () as usize,
         "dropped files",
      ) {
         let _ = ON_DROP.set(original);
      }
   }
   if ready() {
      log::info!("chat files: hooked drops and pastes");
   }
}

/// Whether drops and pastes are seen, and staging finds the pane's draw.
pub fn ready() -> bool {
   ON_DROP.get().is_some() && ON_ADD.get().is_some() && crate::composer::input::located()
}

/// # Safety
///
/// `pane` is the live `ChatPaneView` of the call.
unsafe fn channel_of(pane: *const u8) -> Option<u64> {
   // SAFETY: the pane opens with its `Option<ChannelId>`.
   unsafe {
      (pane.cast::<u32>().read_unaligned() == CHANNEL_SOME)
         .then(|| pane.add(CHANNEL_ID).cast::<u64>().read_unaligned())
         .filter(|&channel| channel != 0)
   }
}

/// The paths in the vector, `None` when it reads as none.
///
/// # Safety
///
/// `paths` is the live vector passed to the call.
unsafe fn read(paths: *const RawVec) -> Option<Vec<PathBuf>> {
   // SAFETY: the caller's vector.
   let paths = unsafe { &*paths };
   if paths.len == 0 || paths.len > paths.cap || paths.len > MAX_PATHS || paths.ptr.is_null() {
      return None;
   }
   // SAFETY: a live `Vec` holds `len` elements at `ptr`.
   unsafe { std::slice::from_raw_parts(paths.ptr, paths.len) }
      .iter()
      .map(|path| {
         if path.ptr.is_null() || path.len > path.cap || path.len > MAX_PATH {
            return None;
         }
         // SAFETY: a live path's bytes, which are an `OsStr`'s own encoding.
         let bytes = unsafe { std::slice::from_raw_parts(path.ptr, path.len) };
         // SAFETY: as above, from the same encoding on the same system.
         Some(PathBuf::from(unsafe {
            OsStr::from_encoded_bytes_unchecked(bytes)
         }))
      })
      .collect()
}

/// Offers the files to the plugins and empties the vector when one took them.
///
/// # Safety
///
/// The live pane and vector of a hooked call.
unsafe fn offer(pane: *const u8, paths: *mut RawVec, pasted: bool) -> bool {
   if pane.is_null() || paths.is_null() || !phoenix_runtime::wants_dropped_files() {
      return false;
   }
   catch_unwind(AssertUnwindSafe(|| {
      // SAFETY: forwarded from the caller.
      let (Some(channel), Some(files)) = (unsafe { channel_of(pane) }, unsafe { read(paths) })
      else {
         return false;
      };
      if !phoenix_runtime::offer_dropped_files(channel, pasted, &files) {
         return false;
      }
      // The original frees the buffer. The few path strings in it leak, since
      // only Discord's allocator could free them.
      // SAFETY: the call owns the vector, and nothing else reads it.
      unsafe { (*paths).len = 0 };
      true
   }))
   .unwrap_or(false)
}

/// Has [`crate::sent_files`] note what the pane's tray takes.
///
/// # Safety
///
/// As [`offer`].
unsafe fn note(pane: *const u8, paths: *const RawVec) {
   if pane.is_null() || paths.is_null() {
      return;
   }
   let noted = catch_unwind(AssertUnwindSafe(|| {
      // SAFETY: forwarded from the caller.
      if let (Some(channel), Some(files)) = unsafe { (channel_of(pane), read(paths)) } {
         crate::sent_files::staged(channel, &files);
      }
   }));
   if noted.is_err() {
      log::error!("chat files: the files added could not be noted");
   }
}

unsafe extern "C" fn dropped(
   pane: *mut u8,
   paths: *mut RawVec,
   shift: bool,
   window: usize,
   cx: usize,
) {
   // The jump goes in just before its original is set, both before Discord runs.
   let original = ON_DROP.wait();
   // SAFETY: Discord's own live arguments.
   let taken = unsafe { offer(pane, paths, false) };
   if !taken {
      // SAFETY: as above.
      unsafe { note(pane, paths) };
   }
   // SAFETY: forwards Discord's arguments. Shift sends at once, which nothing
   // is left for.
   unsafe { original(pane, paths, shift && !taken, window, cx) };
}

unsafe extern "C" fn added(
   pane: *mut u8,
   paths: *mut RawVec,
   source: *const u8,
   len: usize,
   cx: usize,
) -> bool {
   let original = ON_ADD.wait();
   // SAFETY: an `Option<&'static str>`, `None` with a null pointer.
   let pasted = !source.is_null()
      && len == PASTED.len()
      && unsafe { std::slice::from_raw_parts(source, len) } == PASTED.as_bytes();
   if pasted {
      // SAFETY: Discord's own live arguments.
      unsafe { offer(pane, paths, true) };
   }
   // SAFETY: as above. The vector is empty once a plugin took the files.
   unsafe { note(pane, paths) };
   // SAFETY: forwards Discord's arguments.
   unsafe { original(pane, paths, source, len, cx) }
}

/// Stages `paths` when `channel`'s pane next draws.
pub fn stage(channel: u64, pasted: bool, paths: Vec<PathBuf>) -> Result<(), UiRefusal> {
   if !ready() {
      return Err(UiRefusal::NotFoundInThisBuild);
   }
   STAGING
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .push(Staging {
         account: phoenix_runtime::account::current_user(),
         channel,
         pasted,
         paths,
      });
   crate::composer::redraw();
   Ok(())
}

/// Adds what waits for `channel` to `pane`, which just drew its message box.
///
/// # Safety
///
/// The render's live pane, Window and Context, with its leases returned, on
/// GPUI's thread.
pub unsafe fn drawn(pane: usize, channel: u64, window: usize, cx: usize) {
   let (Some(drop), Some(add)) = (ON_DROP.get(), ON_ADD.get()) else {
      return;
   };
   let waiting = {
      let mut staging = STAGING.lock().unwrap_or_else(PoisonError::into_inner);
      if !staging.iter().any(|files| files.channel == channel) {
         return;
      }
      staging
         .extract_if(.., |files| files.channel == channel)
         .collect::<Vec<_>>()
   };
   let pane = std::ptr::with_exposed_provenance_mut::<u8>(pane);
   // SAFETY: the caller's live pane.
   if unsafe { channel_of(pane) } != Some(channel) {
      log::warn!("chat files: the pane drawn is not the channel's, files are left out");
      return;
   }
   let front = phoenix_runtime::account::current_user();
   for Staging {
      account,
      pasted,
      paths,
      ..
   } in waiting
   {
      if account != front {
         log::warn!("chat files: another account is signed in now, files are left out");
         continue;
      }
      crate::sent_files::staged(channel, &paths);
      let Some(mut paths) = to_host(&paths) else {
         log::warn!("chat files: Discord's allocator is not located, files are left out");
         return;
      };
      // A drop goes the whole way of one, which checks that the user may
      // attach files here.
      // SAFETY: the pane, Window and Context of the render that just returned,
      // and a vector in Discord's own memory that the call owns from here on.
      // The source is static.
      unsafe {
         if pasted {
            add(pane, &raw mut paths, PASTED.as_ptr(), PASTED.len(), cx);
         } else {
            drop(pane, &raw mut paths, false, window, cx);
         }
      }
   }
   // The files show from the next draw on.
   crate::composer::redraw();
}

/// `paths` as a vector Discord can free.
#[expect(clippy::cast_ptr_alignment, reason = "the allocation is aligned for them")]
fn to_host(paths: &[PathBuf]) -> Option<RawVec> {
   let buffer = crate::gpui::host_alloc(
      (paths.len() * size_of::<RawPath>()).max(1),
      align_of::<RawPath>(),
   )?
   .cast::<RawPath>();
   for (index, path) in paths.iter().enumerate() {
      let bytes = path.as_os_str().as_encoded_bytes();
      let ptr = crate::gpui::host_alloc(bytes.len().max(1), 1)?;
      // SAFETY: `ptr` holds `bytes` and `buffer` every path, both fresh.
      unsafe {
         ptr.copy_from_nonoverlapping(bytes.as_ptr(), bytes.len());
         buffer.add(index).write(RawPath {
            cap: bytes.len().max(1),
            ptr,
            len: bytes.len(),
            utf8: path.to_str().is_some(),
         });
      }
   }
   Some(RawVec {
      cap: paths.len(),
      ptr: buffer,
      len: paths.len(),
   })
}

#[cfg(test)]
mod tests {
   use super::*;

   fn raw(path: &mut PathBuf) -> RawPath {
      let text = path.as_mut_os_string();
      let len = text.len();
      RawPath {
         cap: len,
         ptr: text.as_encoded_bytes().as_ptr().cast_mut(),
         len,
         utf8: true,
      }
   }

   /// The layout Discord's code reads: 32 bytes a path, its pointer at 8, its
   /// length at 16 and the flag at 24.
   #[test]
   fn paths_are_laid_out_as_discords() {
      assert_eq!(size_of::<RawPath>(), 32);
      assert_eq!(std::mem::offset_of!(RawPath, ptr), 8);
      assert_eq!(std::mem::offset_of!(RawPath, len), 16);
      assert_eq!(std::mem::offset_of!(RawPath, utf8), 24);
      assert_eq!(std::mem::offset_of!(RawVec, ptr), 8);
      assert_eq!(std::mem::offset_of!(RawVec, len), 16);
      assert_eq!(size_of::<PathBuf>(), size_of::<RawPath>());
   }

   #[test]
   fn reads_paths_and_refuses_what_is_none() {
      let mut files = [
         PathBuf::from("C:\\a\\one.txt"),
         PathBuf::from("C:\\ü\\two"),
      ];
      let wanted = files.to_vec();
      let mut paths = files.each_mut().map(raw);
      let mut list = RawVec {
         cap: 2,
         ptr: paths.as_mut_ptr(),
         len: 2,
      };
      // SAFETY: a live vector over `files`.
      assert_eq!(unsafe { read(&raw const list) }, Some(wanted));
      list.len = 3;
      // SAFETY: as above, refused before its elements are read.
      assert_eq!(unsafe { read(&raw const list) }, None);
      list.len = 0;
      // SAFETY: as above.
      assert_eq!(unsafe { read(&raw const list) }, None);
   }

   #[test]
   fn a_pane_without_a_channel_has_none() {
      let pane = |tag: u64, id: u64| [tag, id];
      // SAFETY: both words `channel_of` reads.
      let of = |pane: [u64; 2]| unsafe { channel_of(pane.as_ptr().cast()) };
      assert_eq!(of(pane(1, 42)), Some(42));
      assert_eq!(of(pane(0, 42)), None);
      assert_eq!(of(pane(1, 0)), None);
   }
}
