//! Where our windows go among Discord's own: over those that were open when
//! ours opened, and under any that opens later.
//!
//! Discord draws each of its dialogs, popovers and layers over the page as a
//! `Deferred` element ([`crate::deferred`]) whose priority grows by two with
//! every one it opens. One of ours takes the odd number after the highest it
//! opened over.
//!
//! Layers like Settings are among them, and draw our window themselves
//! ([`crate::modal`]), so only what is there besides them moves a window here.

use std::{
   ffi::c_void,
   sync::{
      Mutex,
      MutexGuard,
      PoisonError,
   },
};

#[cfg(any(x86_desktop, target_os = "macos"))]
type View = crate::redraw::EntityId;
/// Nothing tells one layer's view from another there, so all count as one.
#[cfg(not(any(x86_desktop, target_os = "macos")))]
type View = ();

struct Stack {
   /// The priorities of what Discord last drew over the page.
   windows: Vec<usize>,
   /// The views of the layers, and whether each last drew anything.
   layers:  Vec<(View, bool)>,
}

static STACK: Mutex<Stack> = Mutex::new(Stack::new());

impl Stack {
   const fn new() -> Self {
      Self {
         windows: Vec::new(),
         layers:  Vec::new(),
      }
   }

   fn layer(&mut self, view: View, open: bool) {
      match self.layers.iter_mut().find(|layer| layer.0 == view) {
         Some(layer) => layer.1 = open,
         None => self.layers.push((view, open)),
      }
   }

   /// The highest of Discord's windows, `None` while only layers are open.
   fn top(&self) -> Option<usize> {
      let layers = self.layers.iter().filter(|layer| layer.1).count();
      (self.windows.len() > layers)
         .then(|| self.windows.iter().copied().max())
         .flatten()
   }
}

fn stack() -> MutexGuard<'static, Stack> {
   STACK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Called with the priorities of what Discord drew over the page.
///
/// # Safety
///
/// `app` is null or the live App, on the UI thread.
pub unsafe fn windows_drew(mut windows: Vec<usize>, app: *mut c_void) {
   windows.sort_unstable();
   windows.dedup();
   let mut stack = stack();
   stack.windows = windows;
   #[cfg(any(x86_desktop, target_os = "macos"))]
   if !app.is_null() {
      // SAFETY: the caller's App and an id this owns. A layer that closed goes
      // without another render.
      stack
         .layers
         .retain(|(view, _)| unsafe { crate::redraw::is_entity_live(app, view) });
   }
   #[cfg(not(any(x86_desktop, target_os = "macos")))]
   let _ = app;
}

/// Called when a layer like Settings rendered in `window`, `open` when it drew
/// anything.
///
/// # Safety
///
/// `window` is null or the live Window of the render, on the UI thread.
pub unsafe fn layer_drew(window: *mut c_void, open: bool) {
   #[cfg(any(x86_desktop, target_os = "macos"))]
   // SAFETY: the caller's guarantee.
   let view = unsafe { crate::redraw::read_current_view(window) };
   #[cfg(not(any(x86_desktop, target_os = "macos")))]
   let view = {
      let _ = window;
      Some(())
   };
   if let Some(view) = view {
      stack().layer(view, open);
   }
}

/// The priority over every window Discord has open, for what closes on the next
/// press anyway. `None` while there is none besides layers.
pub fn top() -> Option<usize> {
   stack().top().map(over)
}

/// Whether nothing of Discord's is over `priority`.
pub fn topmost(priority: usize) -> bool {
   stack().windows.iter().all(|window| *window <= priority)
}

const fn over(window: usize) -> usize {
   window.saturating_add(1)
}

/// The place of a window of ours that stays open.
pub struct Place(Mutex<Opened>);

struct Opened {
   /// Which opening of the window the rest is for.
   opening: u64,
   /// The highest of Discord's windows it opened over.
   above:   Option<usize>,
}

impl Place {
   pub const fn new() -> Self {
      Self(Mutex::new(Opened {
         opening: 0,
         above:   None,
      }))
   }

   /// Called as the window opens for the `opening`th time, over what is there
   /// now.
   pub fn open(&self, opening: u64) {
      self.among(&stack(), opening);
   }

   /// The priority the window goes at since its `opening`, counted from 1, and
   /// `None` when it was not opened over one of Discord's windows or those have
   /// closed.
   pub fn of(&self, opening: u64) -> Option<usize> {
      self.among(&stack(), opening)
   }

   fn among(&self, stack: &Stack, opening: u64) -> Option<usize> {
      let mut opened = self.0.lock().unwrap_or_else(PoisonError::into_inner);
      opened.above = if opened.opening == opening {
         opened.above.and_then(|above| {
            stack
               .windows
               .iter()
               .copied()
               .filter(|window| *window <= above)
               .max()
         })
      } else {
         opened.opening = opening;
         stack.top()
      };
      opened.above.map(over)
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[cfg(any(x86_desktop, target_os = "macos"))]
   const VIEW: View = View::new(1, 7);
   #[cfg(not(any(x86_desktop, target_os = "macos")))]
   const VIEW: View = ();

   fn drawn(windows: &[usize]) -> Stack {
      Stack {
         windows: windows.to_vec(),
         layers:  Vec::new(),
      }
   }

   #[test]
   fn a_window_stays_between_those_before_and_after_it() {
      let place = Place::new();
      assert_eq!(place.among(&drawn(&[0x404, 0x400]), 1), Some(0x405));
      // One that opened later goes over it.
      assert_eq!(place.among(&drawn(&[0x400, 0x404, 0x406]), 1), Some(0x405));
      // The one right under it closed.
      assert_eq!(place.among(&drawn(&[0x400, 0x406]), 1), Some(0x401));
      // Opened again from the one over it.
      assert_eq!(place.among(&drawn(&[0x400, 0x406]), 2), Some(0x407));
      // Nothing it opened over is left.
      assert_eq!(place.among(&drawn(&[0x408]), 2), None);
      assert_eq!(place.among(&drawn(&[]), 2), None);
   }

   #[test]
   fn a_window_opened_over_the_page_stays_there() {
      let place = Place::new();
      assert_eq!(place.among(&drawn(&[]), 1), None);
      assert_eq!(place.among(&drawn(&[0x402]), 1), None);
   }

   #[test]
   fn layers_draw_what_opens_over_them() {
      let place = Place::new();
      let mut stack = drawn(&[0x400]);
      stack.layer(VIEW, true);
      assert_eq!(place.among(&stack, 1), None);
      // A dialog over Settings.
      stack.windows.push(0x402);
      assert_eq!(place.among(&stack, 2), Some(0x403));
      // Settings closed.
      stack.windows.remove(0);
      stack.layer(VIEW, false);
      assert_eq!(stack.layers.len(), 1);
      assert_eq!(place.among(&stack, 3), Some(0x403));
   }
}
