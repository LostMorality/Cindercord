//! Hides the simplified card on a channel's permission page for the
//! `hide-simplified-permissions` tweak
//! ([`phoenix_sigs::locate::hide_simplified_permissions`]).
//!
//! Redirects only the page builder's call that adds the card. While enabled,
//! the card's `AnyElement` is moved into a `display: none` holder and the
//! holder is added in its place, so the builder still owns and drops the card
//! as before and lays it out at no size. Every other caller of the shared
//! child adder is untouched.

use std::{
   ptr,
   sync::{
      OnceLock,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
};

use phoenix_hook::image::Image;
use phoenix_sigs::locate::hide_simplified_permissions;

use crate::gpui::RawAnyElement;

/// The page builder's child adder, `fn(self, child: AnyElement) -> Self` for
/// its 0x88-byte builder: `rcx` is the returned builder's slot, `rdx` the
/// builder moved in by address and `r8` the child moved in by address. It
/// returns `rcx`.
type AddFn = unsafe extern "C" fn(*mut u8, *mut u8, *mut RawAnyElement) -> *mut u8;

static ADD: OnceLock<AddFn> = OnceLock::new();
static READY: AtomicBool = AtomicBool::new(false);
static ON: AtomicBool = AtomicBool::new(false);

pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = match crate::located::get("hide_simplified_permissions::simple_view", || {
      hide_simplified_permissions::simple_view(ix)
   }) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("simplified permissions: {err}");
         return;
      },
   };
   let detour = add_detour as *const () as usize;
   // SAFETY: runs before Discord's threads; `detour` takes the adder's
   // arguments, decoded by the locator from the call site and the adder.
   let Some(orig) = (unsafe {
      crate::hook_call::<AddFn>(image, found.add, detour, "simplified permissions card")
   }) else {
      return;
   };
   // The call now reaches the detour, which forwards to `orig`: set it even
   // if it is not the adder the locator checked, and only stay off then.
   let _ = ADD.set(orig);
   if orig as usize != found.adder {
      log::warn!(
         "simplified permissions: call @ {:#x} reaches {:#x}, not the adder {:#x}",
         found.add,
         orig as usize,
         found.adder
      );
      return;
   }
   READY.store(true, Ordering::Release);
   log::info!("simplified permissions: hooked the card's add @ {:#x}", found.add);
}

pub fn ready() -> bool {
   READY.load(Ordering::Acquire)
}

pub fn enable(on: bool) {
   ON.store(on, Ordering::Release);
}

/// Adds the card, inside a hidden holder while the tweak is on.
extern "C" fn add_detour(out: *mut u8, builder: *mut u8, child: *mut RawAnyElement) -> *mut u8 {
   let add = *ADD.wait();
   if ON.load(Ordering::Acquire) && !child.is_null() {
      // SAFETY: `child` is the caller's temporary holding the card's moved
      // `AnyElement`, which the adder would take; the holder takes it instead
      // (or it is handed back unchanged), and the result goes back in the same
      // slot for the adder to take.
      unsafe { ptr::write(child, crate::views::hide(ptr::read(child))) };
   }
   // SAFETY: forwards the caller's own arguments to the original adder.
   unsafe { add(out, builder, child) }
}
