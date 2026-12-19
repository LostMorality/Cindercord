//! The server list as a row across the top of the window, for the
//! `horizontal-servers` tweak.
//!
//! The workspace lays the rail's view out in a box at the left of its body.
//! While the tweak is held, the call boxing it places that box over the body's
//! top edge instead, as wide as the body and as tall as [`SHARE`] of the rail's
//! width, and the body's layout gets that much padding on top
//! ([`crate::elements::set_top`]), which moves everything else below it. The
//! rail's render then shows a row that scrolls sideways in place of its list,
//! which only runs downwards. The row draws every entry through the list's own
//! drawer, so clicks, drags and menus there are the rail's own.
//!
//! The drawer takes some of an entry's badges as arguments, the one for voice,
//! video and events among them. They come from a small view the list keeps per
//! server, which follows the server's state by itself. So the list stays laid
//! out, all of it below the row's clipped edge, [`saw`] keeps what its views
//! hand the drawer, and the rail renders again when that changes.
//!
//! The channel column takes the width the rail left ([`crate::sidebar`]), so
//! the sidebar's edge, its resize handle and the user panel stay where they
//! are. An open folder shows its servers beside its tile, so the column of the
//! `folder-column` tweak stays away meanwhile.

use std::{
   cell::{
      Cell,
      RefCell,
   },
   ffi::c_void,
   mem::MaybeUninit,
   sync::atomic::{
      AtomicBool,
      AtomicU32,
      AtomicUsize,
      Ordering,
   },
};

use crate::{
   elements,
   folder_column,
   gpui::{
      self,
      DISPLAY_NONE,
      LENGTH_AUTO,
      POSITION_ABSOLUTE,
      RawAnyElement,
      RawDiv,
      Style,
      W_FULL,
      gpui_px,
      push_any,
      push_div,
      style_div,
   },
   views,
};

/// The row's height as a share of the rail's width, which follows the zoom.
const SHARE: f32 = 0.875;
/// The space Home's entry keeps below its icon, as a share of the row's
/// height.
const HOME_GAP: f32 = 8.0 / 63.0;
/// `AlignItems::Center`.
const ALIGN_CENTER: u8 = 4;
const OVERFLOW_HIDDEN: u8 = 2;
const OVERFLOW_SCROLL: u8 = 3;
const DISPLAY_FLEX: u8 = 1;
const FLEX_ROW: u8 = 0;
/// `Length`'s tag for pixels, in the low word of an `Option<Length>`.
const PIXELS: u64 = 0;
/// As tall as the list is laid out unseen, so it draws every entry.
const LIST_PX: f32 = 100_000.0;

/// What the list hands its drawer about an entry's badges.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct State {
   /// The number on the entry's purple badge.
   count:  usize,
   /// Whether the entry has the badge with the wand.
   marked: bool,
   /// An `Arc` of the server's media state or null. The drawer takes a
   /// reference, whatever the entry is.
   media:  usize,
}

impl State {
   /// The drawer's three arguments.
   pub fn arguments(self) -> [usize; 3] {
      [self.count, usize::from(self.marked), self.media]
   }

   /// Takes another reference to the media state.
   fn share(self) -> Self {
      if self.media != 0 {
         // SAFETY: the count opens the `Arc`'s allocation, which a reference
         // the caller has keeps alive.
         let count = unsafe { &*std::ptr::with_exposed_provenance::<AtomicUsize>(self.media) };
         count.fetch_add(1, Ordering::Relaxed);
      }
      self
   }
}

/// Whether a plugin holds the tweak.
static HELD: AtomicBool = AtomicBool::new(false);
/// The row's height in pixels as `f32` bits, 0 while the rail keeps its box.
static PLACED: AtomicU32 = AtomicU32::new(0);

thread_local! {
   /// Inside the drawer's call for an entry of the row.
   static DRAWING: Cell<bool> = const { Cell::new(false) };
   /// The `Interactivity` of the last server area turned, which tells its
   /// `Div` among the folder's children.
   static AREA: Cell<usize> = const { Cell::new(0) };
   /// What the list last handed its drawer for each entry.
   static STATES: RefCell<Vec<State>> = const { RefCell::new(Vec::new()) };
   /// States the list moved on from. The next render has the drawer take their
   /// references.
   static SPENT: RefCell<Vec<State>> = const { RefCell::new(Vec::new()) };
   /// The window the row was last drawn in.
   static WINDOW: Cell<usize> = const { Cell::new(0) };
}

/// Whether the row can be drawn on this build.
pub fn ready() -> bool {
   folder_column::ready()
      && folder_column::sees_areas()
      && crate::modal::supports_div_id()
      && folder_column::corrects()
      && crate::sidebar::ready()
      && elements::supported()
}

/// Turns the row on or off as the holds say.
pub fn enable(on: bool) {
   if HELD.swap(on, Ordering::AcqRel) != on {
      elements::pad_top(on);
      // The list measured each open folder with or without its servers.
      crate::server_list::remeasure();
      crate::mana_theme::repaint_all();
      crate::accessories::invalidate_discord_windows();
   }
}

/// Whether the tweak is held and the body can make room for the row. The hook
/// that does goes in at the next flush, and comes out for good if it fails.
pub fn active() -> bool {
   HELD.load(Ordering::Acquire) && elements::pads_top()
}

/// Whether an entry of the row is being drawn.
pub fn drawing() -> bool {
   DRAWING.get()
}

/// Keeps what the list hands its drawer for entry `index`, for the row.
/// `window` is the drawer's argument after the media state: builds without
/// that one have the window in its place, and are left alone.
pub fn saw(index: usize, count: usize, marked: usize, media: usize, window: usize) {
   if !active() || window == 0 || window != WINDOW.get() {
      return;
   }
   if !media.is_multiple_of(align_of::<usize>()) {
      return;
   }
   let state = State {
      // The small arguments ride in whole registers, their rest stale.
      count: count & 0xFFFF_FFFF,
      marked: marked & 0xFF != 0,
      media,
   };
   let changed = STATES.with_borrow_mut(|states| {
      if states.len() <= index {
         states.resize(index + 1, State::default());
      }
      if states[index] == state {
         return false;
      }
      let old = std::mem::replace(&mut states[index], state.share());
      if old.media != 0 {
         SPENT.with_borrow_mut(|spent| spent.push(old));
      }
      true
   });
   if changed {
      crate::server_list::invalidate();
   }
}

/// Places the rail's box, laid out by `style`, over the body's top edge, or
/// leaves it where it is.
pub fn place(style: *mut u8) {
   let height = placed_height(style).unwrap_or(0.0);
   elements::set_top(height);
   PLACED.store(height.to_bits(), Ordering::Release);
}

fn placed_height(style: *mut u8) -> Option<f32> {
   if !active() || style.is_null() {
      return None;
   }
   let at = &gpui::layout()?.style;
   // SAFETY: the workspace hands the box its live `StyleRefinement`.
   let style = unsafe { Style::at(style, at) };
   let Some(height) = style.read::<u64>(at.size[0]).and_then(row_height) else {
      static WARNED: AtomicBool = AtomicBool::new(false);
      if !WARNED.swap(true, Ordering::Relaxed) {
         log::warn!("server row: the rail's width is no pixel length, it stays at the side");
      }
      return None;
   };
   style.set(at.position, POSITION_ABSOLUTE);
   // The box's parent starts below the padding.
   style.length(at.inset[0], gpui_px(-height));
   style.length(at.inset[3], gpui_px(0.0));
   style.length(at.size[0], W_FULL);
   style.length(at.size[1], gpui_px(height));
   Some(height)
}

/// Fits the user panel's box, laid out by `style`, to the channel column. The
/// workspace hangs it one rail left of the column, and makes it a rail wider
/// than the column, which covers the rail's width already.
pub fn place_panel(style: *mut u8) {
   if !active() || style.is_null() {
      return;
   }
   let (Some(layout), Some(rail)) = (gpui::layout(), crate::sidebar::rail_width()) else {
      return;
   };
   let at = &layout.style;
   // SAFETY: the workspace hands the box its live `StyleRefinement`.
   let style = unsafe { Style::at(style, at) };
   if let Some(width) = style.read::<u64>(at.size[0]).and_then(pixels) {
      style.length(at.size[0], gpui_px((width - rail).max(0.0)));
      style.length(at.inset[3], gpui_px(rail));
   }
}

/// The row's height for a rail `width` wide, in whole pixels.
fn row_height(width: u64) -> Option<f32> {
   pixels(width)
      .filter(|&px| px > 0.0)
      .map(|px| (px * SHARE).round())
}

/// The pixels `length` is, unless it is of another kind.
fn pixels(length: u64) -> Option<f32> {
   (length & 0xFFFF_FFFF == PIXELS)
      .then(|| f32::from_bits((length >> 32) as u32))
      .filter(|px| px.is_finite())
}

/// Puts a row of the rail's entries, which `draw` draws as the list would, in
/// place of the rail's `Div` at `out`, inside the rail's render. Whether it
/// did.
pub fn wrap(
   out: *mut u8,
   rail: *mut u8,
   window: *mut c_void,
   draw: impl Fn(*mut RawAnyElement, usize, State) -> bool,
) -> bool {
   if out.is_null() || rail.is_null() {
      return false;
   }
   if !active() {
      // SAFETY: the render's finished `Div`.
      unsafe { let_go(out, &draw) };
      return false;
   }
   let height = f32::from_bits(PLACED.load(Ordering::Acquire));
   if height <= 0.0 {
      return false;
   }
   WINDOW.set(window.expose_provenance());
   build(out, rail, height, &draw).is_some()
}

fn build(
   out: *mut u8,
   rail: *mut u8,
   height: f32,
   draw: &impl Fn(*mut RawAnyElement, usize, State) -> bool,
) -> Option<()> {
   let count = folder_column::count(rail)?;
   let size = gpui::layout()?.div.size;
   if size > size_of::<RawDiv>() {
      return None;
   }
   let mut row = gpui::flex(gpui::raw_div()?)?;
   let mut frame = gpui::raw_div()?;
   let mut list = RawDiv::zeroed();
   // SAFETY: `out` holds the render's finished `Div`, `size` bytes.
   unsafe { std::ptr::copy_nonoverlapping(out, list.as_mut_ptr(), size) };
   let mut background = None;
   style_div(&mut list, |s| {
      background = s.read::<[u8; 0x48]>(s.at.background);
      // The frame clips it there, but its entries still draw for `saw`.
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.length(s.at.inset[0], gpui_px(height));
      s.length(s.at.inset[3], gpui_px(0.0));
      s.length(s.at.size[0], gpui_px(height / SHARE));
      s.length(s.at.size[1], gpui_px(LIST_PX));
   });
   style_div(&mut row, |s| {
      s.lengths(&s.at.size, W_FULL);
      s.set(s.at.align_items, ALIGN_CENTER);
   });
   // Without the id the servers past the window's edge are out of reach, so
   // `ready` asks for what it needs.
   if crate::modal::set_div_id(&mut row, "sunbird-server-row") {
      // The wheel scrolls a box that only scrolls sideways along it.
      style_div(&mut row, |s| s.set(s.at.overflow_x, OVERFLOW_SCROLL));
   }
   let states = STATES.with_borrow_mut(|states| {
      let gone = states.drain(count.min(states.len())..);
      SPENT.with_borrow_mut(|spent| spent.extend(gone.filter(|state| state.media != 0)));
      states.clone()
   });
   for index in 0..count {
      let state = states.get(index).copied().unwrap_or_default().share();
      let Some(mut element) = entry(draw, index, state) else {
         continue;
      };
      if folder_column::is_open(rail, index) {
         // SAFETY: the element just drawn, which nothing else holds.
         unsafe { sideways(&element) };
      }
      let mut cell = gpui::raw_div()?;
      style_div(&mut cell, |s| {
         s.float(s.at.flex_shrink, 0.0);
         if index == 0 {
            // As much above Home as below, to level it with the rest.
            s.length(s.at.padding[0], gpui_px(height * HOME_GAP));
         }
      });
      // A `Div` takes any element, so the push only fails without the
      // primitive, which `server_list` checked before hooking.
      let _ = push_any(&mut cell, &mut element);
      row = push_div(row, cell);
   }
   style_div(&mut frame, |s| {
      s.lengths(&s.at.size, W_FULL);
      s.set(s.at.overflow_x, OVERFLOW_HIDDEN);
      s.set(s.at.overflow_y, OVERFLOW_HIDDEN);
      if let Some(background) = background {
         s.raw(s.at.background, background);
      }
   });
   let mut frame = push_div(push_div(frame, list), row);
   if let Some(bin) = empty_spent(draw) {
      frame = push_div(frame, bin);
   }
   // SAFETY: the frame is a `Div` of the same `size` bytes, which takes the
   // rail's place in the render's return slot.
   unsafe { std::ptr::copy_nonoverlapping(frame.as_ptr(), out, size) };
   Some(())
}

/// Draws entry `index` with a reference to `state`'s media state, which the
/// drawer takes.
fn entry(
   draw: &impl Fn(*mut RawAnyElement, usize, State) -> bool,
   index: usize,
   state: State,
) -> Option<RawAnyElement> {
   let mut element = MaybeUninit::<RawAnyElement>::uninit();
   AREA.set(0);
   let outer = DRAWING.replace(true);
   let drawn = draw(element.as_mut_ptr(), index, state);
   DRAWING.set(outer);
   // SAFETY: the drawer wrote the whole element.
   drawn.then(|| unsafe { element.assume_init() })
}

/// Has the drawer take the references of the spent states, in a box that
/// shows nothing.
fn empty_spent(draw: &impl Fn(*mut RawAnyElement, usize, State) -> bool) -> Option<RawDiv> {
   if SPENT.with_borrow(Vec::is_empty) {
      return None;
   }
   let mut bin = gpui::raw_div()?;
   style_div(&mut bin, |s| s.set(s.at.display, DISPLAY_NONE));
   for state in SPENT.take() {
      if let Some(mut element) = entry(draw, 0, state) {
         let _ = push_any(&mut bin, &mut element);
      }
   }
   Some(bin)
}

/// Gives the references kept for the row back once it is off, through a box in
/// the rail's own `Div` at `out` that shows nothing.
///
/// # Safety
///
/// `out` holds the render's finished `Div`.
unsafe fn let_go(out: *mut u8, draw: &impl Fn(*mut RawAnyElement, usize, State) -> bool) {
   let states = STATES.take();
   SPENT.with_borrow_mut(|spent| {
      spent.extend(states.into_iter().filter(|state| state.media != 0));
   });
   let Some(size) = gpui::layout()
      .map(|at| at.div.size)
      .filter(|&size| size <= size_of::<RawDiv>())
   else {
      return;
   };
   if let Some(bin) = empty_spent(draw) {
      let mut rail = RawDiv::zeroed();
      // SAFETY: the caller's `Div` of `size` bytes, moved out and back.
      unsafe {
         std::ptr::copy_nonoverlapping(out, rail.as_mut_ptr(), size);
         let rail = push_div(rail, bin);
         std::ptr::copy_nonoverlapping(rail.as_ptr(), out, size);
      }
   }
}

/// Lays an open folder's tile and servers out beside each other. The drawer
/// stacks the tile and the server area in a column as wide as a tile, inside
/// the entry's box, and the servers in a column of their own in the area.
///
/// # Safety
///
/// `element` is live and no one else touches it during the call.
unsafe fn sideways(element: &RawAnyElement) {
   // SAFETY: the caller's element and its children, all live.
   unsafe {
      let Some(entry) = views::root_div(element) else {
         return;
      };
      let Some(column) = views::children(entry)
         .and_then(<[_]>::first)
         .and_then(|child| views::root_div(child))
      else {
         return;
      };
      restyle(entry, |s| s.length(s.at.size[0], LENGTH_AUTO));
      flip(column);
      let servers = views::children(column)
         .into_iter()
         .flatten()
         .find_map(|child| views::marked_div(child, AREA.get()))
         .and_then(|area| views::children(area));
      for list in servers.into_iter().flatten() {
         if let Some(list) = views::root_div(list) {
            flip(list);
         }
      }
   }
}

/// Turns the `Div` of an open folder's server area at `div`, which the drawer
/// puts its servers in next.
///
/// # Safety
///
/// `div` is a live `Div` no one else touches during the call.
pub unsafe fn turn_area(div: *mut u8) {
   // SAFETY: the caller's `Div`.
   unsafe {
      flip(div);
      AREA.set(views::interactivity(div).unwrap_or(0));
   }
}

/// Has the `Div` at `div` lay its children out in a row, as wide as they are.
///
/// # Safety
///
/// `div` is a live `Div` no one else touches during the call.
unsafe fn flip(div: *mut u8) {
   // SAFETY: the caller's `Div`.
   unsafe {
      restyle(div, |s| {
         s.length(s.at.size[0], LENGTH_AUTO);
         s.set(s.at.display, DISPLAY_FLEX);
         s.set(s.at.flex_direction, FLEX_ROW);
         s.set(s.at.align_items, ALIGN_CENTER);
      });
   }
}

/// Runs `change` on the style of the `Div` at `div`.
///
/// # Safety
///
/// `div` is a live `Div` no one else touches during the call.
unsafe fn restyle(div: *mut u8, change: impl FnOnce(&Style)) {
   let Some(size) = gpui::layout()
      .map(|at| at.div.size)
      .filter(|&size| size <= size_of::<RawDiv>())
   else {
      return;
   };
   let mut held = RawDiv::zeroed();
   // SAFETY: the caller's `Div` of `size` bytes, which stay where they are;
   // only its boxed style changes.
   unsafe { std::ptr::copy_nonoverlapping(div, held.as_mut_ptr(), size) };
   style_div(&mut held, change);
}

#[test]
fn the_row_is_as_tall_as_its_share_of_a_pixel_wide_rail() {
   assert_eq!(row_height(gpui_px(72.0)), Some(63.0));
   assert_eq!(row_height(gpui_px(0.0)), None);
   assert_eq!(row_height(gpui_px(f32::NAN)), None);
   assert_eq!(row_height(W_FULL), None);
}
