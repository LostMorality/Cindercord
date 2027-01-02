//! Clicking a call's big stream shows the grid, as on the web.
//!
//! In a DM call Discord picks a stream to show big until someone chooses, and
//! a second click on a stream only takes the choice back. Discord then picks
//! the same stream again, so the click looks dead. A second click on a person
//! also asks for the grid, so it is done here for streams too.

use std::{
   cell::Cell,
   sync::OnceLock,
};

use phoenix_hook::image::Image;
use phoenix_sigs::locate::call_grid::{
   self,
   CLICKS,
};

/// A tile's click, three to six arguments. Forwarding six words is safe.
type ClickFn = unsafe extern "C" fn(usize, usize, usize, usize, usize, usize);
/// `set_focused_stream(key: &mut Option<String>, &mut App)`.
type FocusFn = unsafe extern "C" fn(*mut i64, usize);
/// `(out, &Client, channel) -> out`, what a call shows big.
type ShownFn = unsafe extern "C" fn(usize, usize, u64) -> usize;
/// `(&Client, channel) -> bool`, shows the call as a grid.
type GridFn = unsafe extern "C" fn(usize, u64) -> bool;

/// `None` in the first word of an `Option<String>`.
const NONE: i64 = -1;

static CLICKED: [OnceLock<ClickFn>; CLICKS] = [const { OnceLock::new() }; CLICKS];
static FOCUS: OnceLock<FocusFn> = OnceLock::new();
static SHOWN: OnceLock<ShownFn> = OnceLock::new();
static GRID: OnceLock<GridFn> = OnceLock::new();

/// A call, as Discord passes it to what looks one up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Call {
   client:  usize,
   channel: u64,
}

/// How far the click running on this thread got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Click {
   None,
   Started,
   /// It looked up what this call shows big.
   Looked(Call),
}

impl Click {
   /// After the click set the focused stream to `key`, with the call to show
   /// as a grid. A click that watches the stream first focuses it and takes
   /// that back, which is no second click.
   const fn focused(self, key: i64) -> (Self, Option<Call>) {
      match self {
         Self::Looked(call) if key == NONE => (Self::None, Some(call)),
         _ => (Self::None, None),
      }
   }
}

thread_local! {
   static CLICK: Cell<Click> = const { Cell::new(Click::None) };
}

/// Hooks the clicks from [`crate::prepare`], before Discord's threads run.
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = match crate::located::get("call_grid::call_grid", || call_grid::call_grid(ix)) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("call grid: {err}, clicks on a big stream stay as they are");
         return;
      },
   };
   // SAFETY: runs before Discord's threads, and both detours keep the ABI of
   // what they hook.
   let hooked = unsafe {
      let shown = shown_detour as *const () as usize;
      let focus = focus_detour as *const () as usize;
      crate::hook_sret::<ShownFn>(image, found.shown, shown, "call grid")
         .is_some_and(|orig| SHOWN.set(orig).is_ok())
         && crate::hook::<FocusFn>(image, found.focus, focus, "call grid")
            .is_some_and(|orig| FOCUS.set(orig).is_ok())
   };
   if !hooked {
      return;
   }
   // SAFETY: located as the function of this type, which Discord calls with
   // the same arguments.
   let grid = unsafe { std::mem::transmute::<usize, GridFn>(found.grid) };
   let _ = GRID.set(grid);
   for (slot, &click) in found.clicks.iter().enumerate() {
      // SAFETY: as above, and each detour forwards six argument words, at
      // least as many as a click reads.
      if let Some(orig) =
         unsafe { crate::hook::<ClickFn>(image, click, DETOURS[slot] as usize, "call grid") }
      {
         let _ = CLICKED[slot].set(orig);
      }
   }
}

const DETOURS: [ClickFn; CLICKS] = [
   click_detour::<0>,
   click_detour::<1>,
   click_detour::<2>,
];

unsafe extern "C" fn click_detour<const SLOT: usize>(
   key: usize,
   multiple: usize,
   a: usize,
   b: usize,
   c: usize,
   d: usize,
) {
   let Some(orig) = CLICKED[SLOT].get() else {
      return;
   };
   CLICK.set(Click::Started);
   // SAFETY: the trampoline, with the arguments Discord passed.
   unsafe { orig(key, multiple, a, b, c, d) };
   CLICK.set(Click::None);
}

unsafe extern "C" fn shown_detour(out: usize, client: usize, channel: u64) -> usize {
   if CLICK.get() != Click::None {
      CLICK.set(Click::Looked(Call { client, channel }));
   }
   // SAFETY: the trampoline, with the arguments Discord passed. It is set
   // before Discord's threads run.
   SHOWN
      .get()
      .map_or(out, |orig| unsafe { orig(out, client, channel) })
}

unsafe extern "C" fn focus_detour(key: *mut i64, app: usize) {
   let Some(orig) = FOCUS.get() else { return };
   // SAFETY: `key` is the live `Option<String>` Discord passed, whose first
   // word tells `None`.
   let (click, grid) = CLICK.get().focused(unsafe { key.read() });
   CLICK.set(click);
   // SAFETY: the trampoline, with the arguments Discord passed.
   unsafe { orig(key, app) };
   if let (Some(call), Some(show)) = (grid, GRID.get()) {
      // SAFETY: the client the click looked this call up in, still inside that
      // click.
      unsafe { show(call.client, call.channel) };
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   const CALL: Call = Call {
      client:  8,
      channel: 7,
   };
   const LOOKED: Click = Click::Looked(CALL);

   #[test]
   fn taking_the_choice_back_shows_the_grid() {
      assert_eq!(LOOKED.focused(NONE), (Click::None, Some(CALL)));
   }

   #[test]
   fn choosing_a_stream_shows_no_grid_even_when_it_is_taken_back() {
      let (click, grid) = LOOKED.focused(24);
      assert_eq!(grid, None);
      assert_eq!(click.focused(NONE), (Click::None, None));
   }

   #[test]
   fn losing_the_stream_outside_a_click_shows_no_grid() {
      assert_eq!(Click::None.focused(NONE), (Click::None, None));
      assert_eq!(Click::Started.focused(NONE), (Click::None, None));
   }
}
