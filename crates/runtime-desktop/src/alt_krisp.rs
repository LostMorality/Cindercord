//! Turns the noise suppression popout's Krisp switch into a switch between
//! Krisp and no noise suppression, for the `alt-krisp` tweak
//! ([`phoenix_sigs::locate::alt_krisp`]).
//!
//! The switch's change handler is hooked. While held it skips Discord's
//! Krisp-only write and calls the setter that takes every voice processing
//! field, with Krisp as switched and Standard noise suppression off, applying
//! both to the engine. Otherwise the original handler runs.

use std::sync::{
   OnceLock,
   atomic::{
      AtomicBool,
      Ordering,
   },
};

use phoenix_hook::image::Image;
use phoenix_sigs::locate::alt_krisp::{
   self,
   AltKrisp,
};

/// `fn(checked: bool, cx: &mut App)`.
type OnChangeFn = unsafe extern "C" fn(bool, *mut u8);
/// `fn(cx: &mut App, apply: u32, location: u8, value: &u32)`.
type SetFlagsFn = unsafe extern "C" fn(*mut u8, u32, u8, *const u32);

/// The analytics location the popout reports.
const POPOUT: u8 = 1;

static ORIGINAL: OnceLock<(OnChangeFn, SetFlagsFn)> = OnceLock::new();
static ON: AtomicBool = AtomicBool::new(false);

pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = match crate::located::get("alt_krisp::alt_krisp", || alt_krisp::alt_krisp(ix)) {
      Ok(found) => found,
      Err(err) => return log::warn!("alt krisp: {err}"),
   };
   // SAFETY: `set_flags` is the located setter, whose ABI `SetFlagsFn` names.
   let set_flags = unsafe { std::mem::transmute::<usize, SetFlagsFn>(found.set_flags) };
   // SAFETY: runs before Discord's threads, and the detour has the handler's
   // two-argument ABI.
   let hooked = unsafe {
      crate::hook::<OnChangeFn>(
         image,
         found.on_change,
         on_change as *const () as usize,
         "alt krisp switch",
      )
   };
   if let Some(original) = hooked {
      let _ = ORIGINAL.set((original, set_flags));
      log::info!(
         "alt krisp: hooked {:#x}, setter {:#x}",
         found.on_change,
         found.set_flags
      );
   }
}

pub fn ready() -> bool {
   ORIGINAL.get().is_some()
}

pub fn enable(on: bool) {
   ON.store(on, Ordering::Release);
}

extern "C" fn on_change(checked: bool, cx: *mut u8) {
   let &(original, set_flags) = ORIGINAL.wait();
   if !ON.load(Ordering::Acquire) {
      // SAFETY: the trampoline runs the original handler with its arguments.
      return unsafe { original(checked, cx) };
   }
   let value = AltKrisp::value(checked);
   // SAFETY: `cx` is the `App` the handler was given, and `value` outlives
   // the call, which reads it as four `Option<bool>` bytes.
   unsafe { set_flags(cx, AltKrisp::APPLY, POPOUT, &raw const value) };
}
