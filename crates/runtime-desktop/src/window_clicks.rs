//! The `window` surface: left clicks anywhere in Discord's windows.
//!
//! GPUI's input dispatcher ([`crate::gpui_shortcuts`]) shows every press and
//! release here before Discord gets it, which it always does. A click is a
//! release of the left button in the window it was pressed in, as the web's
//! `click` event on a document is.

use phoenix_runtime::{
   Surface,
   SurfaceCall,
   SurfaceError,
   SurfaceListener,
};

use crate::surfaces::unhooked;

const AREA: Surface = Surface::Window;

pub fn call(call: &SurfaceCall<'_>) -> Result<String, SurfaceError> {
   Err(unhooked(AREA, call.op))
}

pub fn listened(listener: &SurfaceListener) -> Result<(), SurfaceError> {
   if listener.kind == "click" && input::ready() {
      Ok(())
   } else {
      Err(unhooked(AREA, &listener.kind))
   }
}

pub const fn unlistened(_listener: &SurfaceListener) {}

#[cfg(not(all(x86_desktop, any(windows, target_os = "linux"))))]
mod input {
   pub const fn ready() -> bool {
      false
   }
}

#[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
pub use input::{
   install,
   see,
};

#[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
mod input {
   use std::sync::{
      OnceLock,
      atomic::{
         AtomicUsize,
         Ordering,
      },
      mpsc,
   };

   use phoenix_sigs::locate::mouse_input::MouseInput;

   use crate::double_click::{
      BUTTON,
      LEFT,
   };

   /// `PlatformInput`'s cases go press, release.
   const PRESS_BEFORE_RELEASE: u32 = 1;

   static MOUSE: OnceLock<MouseInput> = OnceLock::new();
   /// The window the left button is down in, 0 for none.
   static PRESSED: AtomicUsize = AtomicUsize::new(0);

   /// Finds the mouse events' layout from [`crate::prepare`].
   pub fn install(ix: &crate::located::LazyIndex<'_>) {
      match crate::located::MOUSE_INPUT.get(ix) {
         // A press's button is measured on one build: the modifiers must
         // follow it.
         Ok(mouse) if mouse.up.modifiers == mouse.up.position + BUTTON + 1 => {
            let _ = MOUSE.set(mouse);
         },
         Ok(_) => log::warn!("window clicks: a release's button is not where a press keeps it"),
         Err(err) => log::warn!("window clicks: {err}, plugins don't see clicks"),
      }
   }

   pub fn ready() -> bool {
      MOUSE.get().is_some() && crate::gpui_shortcuts::ready()
   }

   /// Sends clicks off GPUI's thread, which must never wait for a JS engine a
   /// waiting caller holds.
   fn send(position: [f32; 2]) {
      static WORKER: OnceLock<mpsc::Sender<[f32; 2]>> = OnceLock::new();
      let worker = WORKER.get_or_init(|| {
         let (tx, rx) = mpsc::channel::<[f32; 2]>();
         let _ = std::thread::Builder::new()
            .name("sunbird-window-clicks".to_owned())
            .spawn(move || {
               while let Ok([x, y]) = rx.recv() {
                  let payload = serde_json::json!({ "x": x, "y": y }).to_string();
                  crate::surfaces::emit(super::AREA, "click", &payload);
               }
            });
         tx
      });
      let _ = worker.send(position);
   }

   /// Whether the event `tag` with `button` at `position` ends a click in
   /// `window`, `pressed` holding where the button went down.
   fn clicked(
      pressed: &AtomicUsize,
      window: usize,
      release: bool,
      button: u8,
      position: [f32; 2],
   ) -> bool {
      if button != LEFT {
         return false;
      }
      if !release {
         pressed.store(window, Ordering::Relaxed);
         return false;
      }
      // Windows keep the mouse while a button is down, so a release beside
      // the window comes here too. Past its far edges it still counts.
      pressed.swap(0, Ordering::Relaxed) == window
         && position.iter().all(|&at| at.is_finite() && at >= 0.0)
   }

   /// Sees one input before GPUI does, and leaves it alone.
   ///
   /// # Safety
   ///
   /// `event` is null or the live `PlatformInput` being dispatched to
   /// `window`.
   pub unsafe fn see(window: usize, event: *const u8) {
      if event.is_null() {
         return;
      }
      let Some(MouseInput { up, .. }) = MOUSE.get() else {
         return;
      };
      // SAFETY: every `PlatformInput` starts with its tag.
      let tag = unsafe { event.cast::<u32>().read_unaligned() };
      let release = tag == up.tag;
      if !release && tag.wrapping_add(PRESS_BEFORE_RELEASE) != up.tag
         || !crate::surfaces::any(super::AREA, "click")
      {
         return;
      }
      // SAFETY: a press or a release, which the locator found laid out alike.
      let (button, position) = unsafe {
         (
            event.add(up.position + BUTTON).read(),
            event.add(up.position).cast::<[f32; 2]>().read_unaligned(),
         )
      };
      if clicked(&PRESSED, window, release, button, position) {
         send(position);
      }
   }

   #[cfg(test)]
   mod tests {
      use super::*;

      #[test]
      fn a_click_ends_where_it_began() {
         let pressed = AtomicUsize::new(0);
         let at = [5.0, 6.0];
         let see = |window, release, button, at| clicked(&pressed, window, release, button, at);
         assert!(!see(1, false, LEFT, at));
         assert!(see(1, true, LEFT, at));
         // A release without its press, as after a drag in from outside.
         assert!(!see(1, true, LEFT, at));
         // Another window, another button, beside the window.
         assert!(!see(1, false, LEFT, at));
         assert!(!see(2, true, LEFT, at));
         assert!(!see(1, false, crate::double_click::RIGHT, at));
         assert!(!see(1, true, crate::double_click::RIGHT, at));
         assert!(!see(1, false, LEFT, at));
         assert!(!see(1, true, LEFT, [-3.0, 6.0]));
         // Every click of a fast run.
         for _ in 0..3 {
            see(1, false, LEFT, at);
            assert!(see(1, true, LEFT, at));
         }
      }
   }
}
