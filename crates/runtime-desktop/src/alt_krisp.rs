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

/// `fn(&self, checked: bool, cx: &mut App)`, a boxed closure's call.
type OnChangeFn = unsafe extern "C" fn(*const u8, bool, *mut u8);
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
   // closure ABI.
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

extern "C" fn on_change(this: *const u8, checked: bool, cx: *mut u8) {
   let &(original, set_flags) = ORIGINAL.wait();
   if !ON.load(Ordering::Acquire) {
      // SAFETY: the trampoline runs the original handler with its arguments.
      return unsafe { original(this, checked, cx) };
   }
   let value = AltKrisp::value(checked);
   // SAFETY: `cx` is the `App` the handler was given, and `value` outlives
   // the call, which reads it as four `Option<bool>` bytes.
   unsafe { set_flags(cx, AltKrisp::APPLY, POPOUT, &raw const value) };
}

#[cfg(test)]
mod tests {
   use std::sync::Mutex;

   use super::*;

   static CALLS: Mutex<Vec<(usize, u32, u32)>> = Mutex::new(Vec::new());

   extern "C" fn original(this: *const u8, checked: bool, cx: *mut u8) {
      let this = u32::try_from(this.addr()).unwrap();
      CALLS
         .lock()
         .unwrap()
         .push((cx.addr(), this, checked.into()));
   }

   extern "C" fn set_flags(cx: *mut u8, apply: u32, _: u8, value: *const u32) {
      // SAFETY: `on_change` passes the address of its own value.
      CALLS
         .lock()
         .unwrap()
         .push((cx.addr(), apply, unsafe { *value }));
   }

   #[test]
   fn the_switch_passes_the_app_on() {
      let _ = ORIGINAL.set((original, set_flags));
      let (this, cx) = (
         std::ptr::without_provenance(8),
         std::ptr::without_provenance_mut(64),
      );
      on_change(this, true, cx);
      enable(true);
      on_change(this, true, cx);
      on_change(this, false, cx);
      enable(false);
      assert_eq!(*CALLS.lock().unwrap(), [
         (64, 8, 1),
         (64, AltKrisp::APPLY, 0x0201_0002),
         (64, AltKrisp::APPLY, 0x0200_0002),
      ]);
   }
}
