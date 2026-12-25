//! Discord's own microphone test ([`phoenix_sigs::locate::mic_test`]), running
//! while a plugin holds the `mic-loopback` tweak. In a call Discord deafens
//! you for it and undoes that at the end.

use std::{
   ffi::c_void,
   sync::{
      OnceLock,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
};

use phoenix_sigs::locate::mic_test;

/// `fn(on: bool, cx: &mut App)`.
type SetFn = unsafe extern "C" fn(bool, *mut c_void);

static SET: OnceLock<SetFn> = OnceLock::new();
/// Whether a plugin holds the test.
static WANTED: AtomicBool = AtomicBool::new(false);
/// Whether the test runs because of a hold. Only the UI thread writes it.
static RUNNING: AtomicBool = AtomicBool::new(false);

pub fn install(ix: &crate::located::LazyIndex<'_>) {
   match crate::located::get("mic_test::set_mic_test", || mic_test::set_mic_test(ix)) {
      Ok(set) => {
         // SAFETY: the located function, whose ABI `SetFn` names.
         let set = unsafe { std::mem::transmute::<usize, SetFn>(set) };
         let _ = SET.set(set);
      },
      Err(err) => log::warn!("mic test: {err}"),
   }
}

/// Whether the test can run here and now.
pub fn ready() -> bool {
   SET.get().is_some() && crate::redraw::with_app(Box::new(sync))
}

/// Starts or ends the test on Discord's UI thread, without waiting for it.
pub fn enable(on: bool) {
   // Also when a switch before never got to the UI thread.
   let stale = WANTED.swap(on, Ordering::AcqRel) != on || RUNNING.load(Ordering::Acquire) != on;
   if stale && !crate::redraw::with_app(Box::new(sync)) {
      log::warn!("mic test: Discord has no window to switch it in");
   }
}

/// Brings the test in line with what is wanted by the time this runs, so an
/// end queued right behind a start is never lost.
fn sync(app: *mut c_void) {
   let on = WANTED.load(Ordering::Acquire);
   if RUNNING.swap(on, Ordering::AcqRel) == on {
      return;
   }
   if let Some(set) = SET.get() {
      // SAFETY: Discord's own function, called with the live App inside an
      // update on the UI thread, as its button does.
      unsafe { set(on, app) };
   }
}
