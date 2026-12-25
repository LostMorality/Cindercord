//! Keeps Krisp from starting, for the `block-krisp` tweak
//! ([`phoenix_sigs::locate::block_krisp`]).
//!
//! While held:
//! - the app hears from its media engine that noise cancellation is not
//!   supported, so its voice settings leave Krisp out,
//! - `krispGlobalInit` fails, in the media library once the app has loaded it
//!   or in the app where that library is linked in,
//! - the media process gets a folder that is not there for Krisp's models, and
//! - the notice that Krisp is unavailable stays away.
//!
//! Krisp starts with the engine, so letting go of the hold needs a restart.

use std::{
   ffi::{
      c_int,
      c_void,
   },
   path::Path,
   ptr,
   slice,
   sync::{
      OnceLock,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
};

use phoenix_hook::image::Image;
use phoenix_sigs::{
   index::Isa,
   locate::block_krisp::{
      self,
      Init,
      MODEL_DIR,
   },
};

use crate::health;

/// `fn(&MediaEngine) -> bool`.
type SupportedFn = unsafe extern "C" fn(*const c_void) -> bool;
/// `fn(failure, cx: &mut App)`.
type NoticeFn = unsafe extern "C" fn(usize, *mut c_void);
/// `fn(folder: *const wchar_t, log, level) -> c_int`, 0 when Krisp started.
type InitFn = unsafe extern "C" fn(*const c_void, *const c_void, c_int) -> c_int;
/// `fn(&mut Option<impl FnOnce()>, &OnceState)`.
type LoadFn = unsafe extern "C-unwind" fn(*mut c_void, *const c_void);
/// `fn(out, options, name: &str, value: &Option<PathBuf>) -> out`, in x86
/// order.
type PathOptionFn = unsafe extern "C" fn(
   *mut c_void,
   *mut c_void,
   *const u8,
   usize,
   *const PathValue,
) -> *mut c_void;

/// A `PathBuf` as Discord lays it out, or `None` with a capacity of all ones.
/// Windows keeps whether the path is UTF-8 after its bytes.
#[repr(C)]
struct PathValue {
   capacity: usize,
   bytes:    &'static str,
   utf8:     bool,
}

/// What `krispGlobalInit` answers when it could not start.
const INIT_FAILED: c_int = 1;
/// A folder that cannot be: neither a device nor a missing file has any.
#[cfg(windows)]
const NO_FOLDER: &str = r"\\.\NUL\krisp";
#[cfg(not(windows))]
const NO_FOLDER: &str = "/dev/null/krisp";

static NO_MODELS: PathValue = PathValue {
   capacity: 0,
   bytes:    NO_FOLDER,
   utf8:     true,
};

const LIBRARIES: [&str; 3] = [
   "discord_media_core.dll",
   "libdiscord_media_core.dylib",
   "libdiscord_media_core.so",
];

static SUPPORTED: OnceLock<SupportedFn> = OnceLock::new();
static NOTICE: OnceLock<NoticeFn> = OnceLock::new();
static PATH_OPTION: OnceLock<PathOptionFn> = OnceLock::new();
static INIT: OnceLock<InitFn> = OnceLock::new();
static LOAD: OnceLock<LoadFn> = OnceLock::new();
static READY: AtomicBool = AtomicBool::new(false);
static ON: AtomicBool = AtomicBool::new(false);

pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = match crate::located::get("block_krisp::block_krisp", || {
      block_krisp::block_krisp(ix)
   }) {
      Ok(found) => found,
      Err(err) => return log::warn!("block krisp: {err}"),
   };
   // SAFETY: all of these run before Discord's threads, and each detour has
   // the ABI the locator documents.
   let hooked = unsafe {
      set(&SUPPORTED, image, found.supported, supported as *const () as usize)
         && set(&NOTICE, image, found.notice, notice as *const () as usize)
         && crate::hook_sret::<PathOptionFn>(
            image,
            found.path_option,
            path_option as *const () as usize,
            "block krisp",
         )
         .is_some_and(|original| PATH_OPTION.set(original).is_ok())
         && match found.init {
            Init::Linked(start) => set(&INIT, image, start, init as *const () as usize),
            Init::Library(loader) => set(&LOAD, image, loader, load as *const () as usize),
         }
   };
   if hooked {
      READY.store(true, Ordering::Release);
      log::info!("block krisp: hooked {found:x?}");
   }
}

/// Hooks `target` and keeps its trampoline in `original`.
///
/// # Safety
///
/// As for [`crate::hook`].
unsafe fn set<F: Copy>(
   original: &OnceLock<F>,
   image: &Image<'static>,
   target: usize,
   detour: usize,
) -> bool {
   // SAFETY: forwarded from the caller.
   unsafe { crate::hook::<F>(image, target, detour, "block krisp") }
      .is_some_and(|trampoline| original.set(trampoline).is_ok())
}

pub fn ready() -> bool {
   READY.load(Ordering::Acquire)
}

/// Does nothing where only some of the hooks landed.
pub fn enable(on: bool) {
   ON.store(on && ready(), Ordering::Release);
}

fn on() -> bool {
   ON.load(Ordering::Acquire)
}

unsafe extern "C" fn supported(engine: *const c_void) -> bool {
   // SAFETY: Discord's own argument.
   !on() && unsafe { SUPPORTED.wait()(engine) }
}

unsafe extern "C" fn notice(failure: usize, cx: *mut c_void) {
   if !on() {
      // SAFETY: Discord's own arguments.
      unsafe { NOTICE.wait()(failure, cx) };
   }
}

unsafe extern "C" fn init(folder: *const c_void, log: *const c_void, level: c_int) -> c_int {
   if on() {
      log::info!("block krisp: Krisp didn't start");
      return INIT_FAILED;
   }
   // SAFETY: Discord's own arguments.
   unsafe { INIT.wait()(folder, log, level) }
}

unsafe extern "C" fn path_option(
   out: *mut c_void,
   options: *mut c_void,
   name: *const u8,
   len: usize,
   value: *const PathValue,
) -> *mut c_void {
   // SAFETY: an option's name, a live `&str`.
   let models = on() && unsafe { slice::from_raw_parts(name, len) } == MODEL_DIR;
   let value = if models { ptr::from_ref(&NO_MODELS) } else { value };
   // SAFETY: Discord's own arguments, or in place of a path it only reads
   // another laid out the same.
   unsafe { PATH_OPTION.wait()(out, options, name, len, value) }
}

/// Hooks `krispGlobalInit` in the library Discord just loaded. Its thread is
/// the only one that knows the library, and waits for this.
unsafe extern "C-unwind" fn load(closure: *mut c_void, once: *const c_void) {
   // SAFETY: Discord's own arguments.
   unsafe { LOAD.wait()(closure, once) };
   // A hold taken after Krisp started changes nothing until the next start.
   if !on() || INIT.get().is_some() {
      return;
   }
   let hooked = hook_library();
   if hooked.is_ok() {
      log::info!("block krisp: hooked krispGlobalInit in the media library");
   }
   health::record("block_krisp_library", health::Kind::Feature, hooked);
}

fn hook_library() -> Result<(), String> {
   // SAFETY: loaded modules, which only this thread looks at here.
   let library = unsafe { Image::loaded() }
      .into_iter()
      .find(|image| {
         Path::new(&image.path)
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| LIBRARIES.iter().any(|known| name.eq_ignore_ascii_case(known)))
      })
      .ok_or("the media library is not loaded")?;
   let start = block_krisp::library_init(&library, Isa::HOST)?;
   // SAFETY: no thread is in the library yet, and `init` has the function's
   // C signature.
   if unsafe { set(&INIT, &library, start, init as *const () as usize) } {
      Ok(())
   } else {
      Err(format!("krispGlobalInit @ {start:#x} was not hooked, see the log"))
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn the_model_folder_reads_as_a_path_and_is_not_there() {
      // SAFETY: a `PathValue` is at least three words.
      let [capacity, bytes, len] = unsafe { ptr::from_ref(&NO_MODELS).cast::<[usize; 3]>().read() };
      assert_eq!((capacity, len), (0, NO_FOLDER.len()));
      // SAFETY: a `&'static str`'s own address and length.
      let read = unsafe { slice::from_raw_parts(bytes as *const u8, len) };
      assert_eq!(read, NO_FOLDER.as_bytes());
      assert!(!Path::new(NO_FOLDER).exists());
   }
}
