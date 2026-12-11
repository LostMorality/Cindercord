//! Runs the composer's `paste` filter for pastes that do not come from a
//! key: the message box's right-click Paste reads the clipboard through
//! GPUI's platform `read_from_clipboard` while the click is dispatched, so a
//! detour there answers with an empty clipboard when a plugin replaced or
//! cancelled the paste, and Discord inserts nothing. Ctrl+V and Shift+Insert
//! are filtered earlier, in the key-down, and never reach this.
//!
//! Only reads made on GPUI's thread inside a pointer dispatch are touched;
//! anything else, or no composer to paste into, gets Discord's own read.

use std::{
   cell::Cell,
   ffi::c_void,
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
use phoenix_runtime::Surface;

use crate::composer::draft;

/// `fn(out: *mut Option<ClipboardItem>, &self) -> out`.
type Read = unsafe extern "C" fn(*mut u64, *const c_void) -> *mut u64;

static ORIGINAL: OnceLock<Read> = OnceLock::new();
static SKIPPED: AtomicBool = AtomicBool::new(false);

thread_local! {
   /// The window a non-key input is being dispatched to on this thread.
   static WINDOW: Cell<*const c_void> = const { Cell::new(ptr::null()) };
   /// The focus id a pointer input moved the focus to from a message box,
   /// and that box's channel: a context menu opened over it.
   static HANDOFF: Cell<Option<(u64, u64)>> = const { Cell::new(None) };
}

pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let func = match crate::located::get("clipboard::clipboard_read", || {
      phoenix_sigs::locate::clipboard::clipboard_read(ix)
   }) {
      Ok(func) => func,
      Err(err) => {
         log::warn!("clipboard paste: {err}, right-click paste is not filtered");
         return;
      },
   };
   // SAFETY: installed before Discord runs; the locator matched the
   // method's `(out, &self) -> out` shape and its `None` stores.
   if let Some(original) =
      unsafe { crate::hook::<Read>(image, func, detour as *const () as usize, "clipboard paste") }
   {
      let _ = ORIGINAL.set(original);
      log::info!("clipboard paste: hooked the clipboard read");
   }
}

/// Marks a non-key input dispatch to `window` until dropped.
pub struct Dispatching {
   window: *const c_void,
   outer:  *const c_void,
   /// The message box focused when the dispatch started, with its focus id.
   from:   Option<(u64, u64)>,
}

impl Dispatching {
   /// # Safety
   ///
   /// `window` is null or the live `Window` being dispatched to, and stays
   /// live until this is dropped.
   pub unsafe fn enter(window: *const c_void) -> Self {
      let from = if window.is_null() || !tracking() {
         None
      } else {
         // SAFETY: as the caller vouches.
         let focus = unsafe { draft::window_focus(window) };
         draft::focused_channel(focus).map(|channel| (focus, channel))
      };
      Self {
         window,
         outer: WINDOW.replace(window),
         from,
      }
   }
}

impl Drop for Dispatching {
   fn drop(&mut self) {
      WINDOW.set(self.outer);
      if let Some((before, channel)) = self.from {
         // SAFETY: `enter`'s caller keeps the window live until this drop.
         let after = unsafe { draft::window_focus(self.window) };
         if after != 0 && after != before && draft::focused_channel(after).is_none() {
            HANDOFF.set(Some((after, channel)));
         }
      }
   }
}

/// Whether pointer dispatches are worth watching: drafts are located and a
/// plugin filters pastes.
fn tracking() -> bool {
   draft::located() && crate::surfaces::any(Surface::Composer, "paste")
}

/// The channel a paste during this dispatch would land in: the focused
/// message box, or the one a context menu holding the focus was opened from.
fn target() -> Option<u64> {
   let window = WINDOW.get();
   if window.is_null() || !draft::located() {
      return None;
   }
   // SAFETY: the live window this thread is dispatching to.
   let focus = unsafe { draft::window_focus(window) };
   if focus == 0 {
      return None;
   }
   draft::focused_channel(focus).or_else(|| {
      HANDOFF
         .get()
         .filter(|&(menu, _)| menu == focus)
         .map(|(_, channel)| channel)
   })
}

unsafe extern "C" fn detour(out: *mut u64, this: *const c_void) -> *mut u64 {
   let original = *ORIGINAL.wait();
   if crate::surfaces::any(Surface::Composer, "paste") {
      if let Some(channel) = target() {
         if crate::composer::surface::paste(channel) == Some(true) {
            // SAFETY: the caller's `Option<ClipboardItem>`, `None` as
            // `u64::MAX` in its first word, as the original writes it.
            unsafe { out.write(u64::MAX) };
            return out;
         }
      } else if !WINDOW.get().is_null() && !SKIPPED.swap(true, Ordering::Relaxed) {
         log::info!("clipboard paste: no message box for a pointer paste, Discord's own read used");
      }
   }
   // SAFETY: forwards the caller's arguments unchanged.
   unsafe { original(out, this) }
}
