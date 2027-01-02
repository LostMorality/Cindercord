//! Which nodes the pointer is over, for what a plugin shows only meanwhile.
//!
//! GPUI tells a listener of every move, but not of one that leaves the window,
//! so the pointer is watched from outside while it is over any of them.

use std::{
   ffi::c_void,
   sync::{
      Mutex,
      MutexGuard,
      PoisonError,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
   time::Duration,
};

use super::{
   ModalAction,
   OUTSIDE_MODAL,
   PHASE_BUBBLE,
   hovered,
   listen_mouse_move_as,
   lookup_modal_action,
   register_modal_action,
};
use crate::{
   gpui::{
      RawDiv,
      RcFnVtbl,
   },
   popout,
};

const POLL: Duration = Duration::from_millis(100);

struct Over {
   page:   u64,
   node:   u32,
   bounds: [f32; 4],
}

static OVER: Mutex<Vec<Over>> = Mutex::new(Vec::new());
static WATCHING: AtomicBool = AtomicBool::new(false);
static MOVE_VTBL: RcFnVtbl = RcFnVtbl::zst(moved as *const c_void);

fn held() -> MutexGuard<'static, Vec<Over>> {
   OVER.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether [`listen`] can follow the pointer on this build.
pub(super) fn ready() -> bool {
   popout::ready()
}

/// Whether the pointer was last over `node` of wasm page `page`.
pub fn is_over(page: u64, node: u32) -> bool {
   bounds(page, node).is_some()
}

/// Where `node` of `page` is while the pointer is over it, as left, top, width
/// and height.
pub fn bounds(page: u64, node: u32) -> Option<[f32; 4]> {
   let page = page & !OUTSIDE_MODAL;
   held()
      .iter()
      .find(|over| (over.page, over.node) == (page, node))
      .map(|over| over.bounds)
}

/// Has `div`, drawn for `node` of `page`, tell whether the pointer is over it.
pub(super) fn listen(div: &mut RawDiv, page: u64, node: u32) {
   let Some(moves) = popout::moves() else {
      return;
   };
   let action = register_modal_action(ModalAction::Over(page & !OUTSIDE_MODAL, node));
   listen_mouse_move_as(div, moves, (action + 1) as *mut u8, &MOVE_VTBL);
}

/// Notes `at` as where `node` is under the pointer, or that it left, and
/// returns whether that is new.
fn note(over: &mut Vec<Over>, page: u64, node: u32, at: Option<[f32; 4]>) -> bool {
   let known = over
      .iter()
      .position(|over| (over.page, over.node) == (page, node));
   match (known, at) {
      (Some(known), Some(bounds)) => {
         over[known].bounds = bounds;
         false
      },
      (Some(known), None) => {
         over.swap_remove(known);
         true
      },
      (None, Some(bounds)) => {
         over.push(Over { page, node, bounds });
         true
      },
      (None, None) => false,
   }
}

/// Draws page `page` again, wherever it is.
pub(super) fn redraw(page: u64) {
   if crate::user_panel::nodes::holds(page) {
      crate::user_panel::nodes::redraw();
      return;
   }
   super::refresh_overlays();
   if crate::settings_pages::inside_id().is_some() {
      crate::settings::refresh();
   }
}

/// Whether the pointer, none once it left the window, is still in `bounds`.
fn stays(bounds: [f32; 4], pointer: Option<(f32, f32)>) -> bool {
   pointer.is_some_and(|at| popout::inside(bounds, at))
}

fn watch() {
   // Where there is no reader, or the hover is not the real pointer's, only
   // moves tell.
   if phoenix_ui_desktop::pointer_in_window().is_none() || WATCHING.swap(true, Ordering::AcqRel) {
      return;
   }
   let spawned = std::thread::Builder::new()
      .name("sunbird-node-hover".to_owned())
      .spawn(move || {
         loop {
            std::thread::sleep(POLL);
            let mut left = Vec::new();
            let pointer = phoenix_ui_desktop::pointer_in_window();
            let mut over = held();
            over.retain(|over| {
               let stays = stays(over.bounds, pointer);
               if !stays {
                  left.push(over.page);
               }
               stays
            });
            let done = over.is_empty();
            if done {
               // Under the lock, so a node entered from now on gets a thread
               // of its own.
               WATCHING.store(false, Ordering::Release);
            }
            drop(over);
            left.into_iter().for_each(redraw);
            if done {
               return;
            }
         }
      });
   if spawned.is_err() {
      WATCHING.store(false, Ordering::Release);
   }
}

/// # Safety
/// Called by GPUI with the Rust ABI of a mouse-move listener.
unsafe fn moved(
   data: *const u8,
   _event: *const u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   _app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase != PHASE_BUBBLE {
         return;
      }
      let Some(ModalAction::Over(page, node)) = lookup_modal_action((data as u64).wrapping_sub(1))
      else {
         return;
      };
      // SAFETY: this listener's live hitbox.
      let at = hovered(hitbox, window).then(|| unsafe { popout::bounds(hitbox) }).flatten();
      let changed = note(&mut held(), page, node, at);
      if changed {
         redraw(page);
         if at.is_some() {
            watch();
         }
      }
   });
}

#[cfg(test)]
mod tests {
   use super::{
      note,
      stays,
   };

   #[test]
   fn a_pointer_out_of_the_window_is_over_nothing() {
      let bounds = [10.0, 10.0, 20.0, 20.0];
      assert!(stays(bounds, Some((15.0, 15.0))));
      assert!(!stays(bounds, Some((5.0, 15.0))));
      assert!(!stays(bounds, None));
   }

   #[test]
   fn only_entering_and_leaving_are_news() {
      let mut over = Vec::new();
      let (at, moved) = ([0.0, 0.0, 9.0, 9.0], [0.0, 5.0, 9.0, 9.0]);
      assert!(!note(&mut over, 1, 2, None));
      assert!(note(&mut over, 1, 2, Some(at)));
      assert!(!note(&mut over, 1, 2, Some(moved)));
      assert_eq!(over[0].bounds, moved);
      assert!(note(&mut over, 1, 3, Some(at)));
      assert!(note(&mut over, 1, 2, None));
      assert_eq!(over.len(), 1);
   }
}
