//! The sliders in rows of the `menus` surface, for listeners whose options say
//! `"sliders":true`.
//!
//! Discord's own menu sliders keep an entity each, so a row stays a plain one
//! with its label, made taller, and the slider goes on the row's box. Nothing
//! names that box on every build, so the row is told twice: its icon's number
//! ([`crate::mana_icons::sliding`]) says which slider it has while Discord
//! draws it into a node, and the node's height, whose last bits [`mark`] picks,
//! says so again once the node is a `Div`, as GPUI's elements only go into
//! that. Dragging follows the OS pointer as [`crate::slider`] does.

use std::{
   collections::HashMap,
   ffi::c_void,
   sync::{
      LazyLock,
      Mutex,
      MutexGuard,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
   time::{
      Duration,
      Instant,
   },
};

use serde::Deserialize;

use crate::{
   gpui::{
      self,
      NodeStyleFn,
      RawAnyElement,
      RawDiv,
      RcFnVtbl,
      Style,
      gpui_px,
   },
   modal,
   popout,
};

/// Between looks at the pointer in a drag.
const LOOK: Duration = Duration::from_millis(16);
/// How long a value stands still before the plugin hears it.
const STILL: Duration = Duration::from_millis(100);
/// How long a released thumb keeps its value, until the plugin's row has it.
const SETTLE: Duration = Duration::from_millis(500);
/// The rows kept before the ones that no longer stand for a press go.
const KEPT: usize = 64;
/// The label has the upper part and the slider the lower one, clear of the
/// label even where the row centers that over its whole height.
const HEIGHT: f32 = 58.0;
const LOWER: f32 = 20.0;
const SIDE: f32 = 8.0;
const BELOW: f32 = 4.0;
const THUMB: f32 = 14.0;
const RAIL: f32 = 6.0;
const ITEMS_CENTER: u8 = 4;
/// The sliders the open menus have at most, one per place.
const PLACES: usize = 32;
/// Set in the last bits of a marked height, above those of the place.
const MARK: u32 = 0x20;
const MARKED: u32 = 0x3F;
/// The largest height of a row that ends in a radio button, far past any it
/// has, one more when the button is on.
const RADIO: f32 = 60_000.0;

/// A row's slider, as the plugin answers it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Spec {
   min:      f64,
   max:      f64,
   value:    f64,
   /// The digits after the point of the value beside the label.
   #[serde(default)]
   decimals: u8,
   /// What follows that value.
   #[serde(default)]
   unit:     String,
}

impl Spec {
   pub fn valid(&self) -> bool {
      [self.min, self.max, self.value].iter().all(|number| number.is_finite())
         && self.min < self.max
         && (self.max - self.min).is_finite()
         && self.decimals <= 6
         && self.unit.len() <= 8
   }

   fn text(&self, value: f64) -> String {
      format!("{value:.*}{}", usize::from(self.decimals), self.unit)
   }

   #[expect(clippy::cast_possible_truncation, reason = "a share from 0 to 1")]
   fn share(&self, value: f64) -> f32 {
      ((value - self.min) / (self.max - self.min)).clamp(0.0, 1.0) as f32
   }

   fn at(&self, share: f32) -> f64 {
      f64::from(share.clamp(0.0, 1.0)).mul_add(self.max - self.min, self.min)
   }
}

struct Drag {
   token: u64,
   spec:  Spec,
   value: f64,
   /// When the button came up.
   done:  Option<Instant>,
}

static WANTED: AtomicBool = AtomicBool::new(false);
static ROWS: LazyLock<Mutex<HashMap<u64, Spec>>> = LazyLock::new(Mutex::default);
static DRAG: Mutex<Option<Drag>> = Mutex::new(None);
static PRESS_VTBL: RcFnVtbl = RcFnVtbl::zst(press as *const c_void);
static RELEASE_VTBL: RcFnVtbl = RcFnVtbl::zst(release as *const c_void);
static NODE_STYLE: OnceLock<NodeStyleFn> = OnceLock::new();
/// Whether a row had a slider yet.
static SHOWN: AtomicBool = AtomicBool::new(false);
static TOKENS: Mutex<Places> = Mutex::new(Places {
   tokens: [0; PLACES],
   next:   0,
});

/// The press token of the row at each place, the oldest replaced first.
struct Places {
   tokens: [u64; PLACES],
   next:   usize,
}

impl Places {
   fn place(&mut self, token: u64) -> u8 {
      let at = self
         .tokens
         .iter()
         .position(|held| *held == token)
         .unwrap_or_else(|| {
            let at = self.next;
            self.tokens[at] = token;
            self.next = (at + 1) % PLACES;
            at
         });
      u8::try_from(at).unwrap_or_default()
   }
}

fn places() -> MutexGuard<'static, Places> {
   TOKENS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn rows() -> MutexGuard<'static, HashMap<u64, Spec>> {
   ROWS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn drag() -> MutexGuard<'static, Option<Drag>> {
   DRAG.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Takes what a row's node is styled through.
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   match crate::located::NODE_STYLE.get(ix) {
      Ok(style) => {
         // SAFETY: the locator found the getter, which takes a handle's
         // address.
         let style = unsafe { std::mem::transmute::<usize, NodeStyleFn>(style) };
         let _ = NODE_STYLE.set(style);
      },
      Err(err) => log::warn!("menu sliders: {err}, rows show their values as submenus"),
   }
}

/// Whether a menu's rows can have sliders.
pub fn ready() -> bool {
   crate::pins::ready()
      && crate::mana_icons::draws_rows()
      && NODE_STYLE.get().is_some()
      && popout::moves().is_some()
      && phoenix_ui_desktop::has_pointer()
}

/// Whether a box may be a row's with a slider, cheap enough for each of them.
pub fn shown() -> bool {
   SHOWN.load(Ordering::Relaxed) && wanted()
}

/// Whether a listener may answer rows with sliders.
pub fn wanted() -> bool {
   WANTED.load(Ordering::Acquire)
}

/// Has the hook on Discord's boxes go in or out at the next flush.
pub fn want(on: bool) {
   let on = on && ready();
   if WANTED.swap(on, Ordering::AcqRel) != on {
      crate::mana_theme::request_apply();
   }
   if !on {
      rows().clear();
   }
}

/// Keeps the slider of the row with press token `token`.
pub fn keep(token: u64, spec: &Spec) {
   let mut rows = rows();
   if rows.len() >= KEPT && !rows.contains_key(&token) {
      rows.retain(|&token, _| crate::menus::holds(token));
   }
   rows.insert(token, spec.clone());
}

/// Forgets the slider of the row with press token `token`.
pub fn forget(token: u64) {
   rows().remove(&token);
}

/// The number of the icon on the row with press token `token`, `icon` unless
/// it has a slider.
pub fn icon(token: u64, icon: Option<u16>) -> Option<u16> {
   if !rows().contains_key(&token) {
      return icon;
   }
   let place = places().place(token);
   crate::mana_icons::sliding(icon, place).or(icon)
}

/// `px` at Discord's zoom, as its menu rows are drawn.
#[cfg(x86_desktop)]
fn zoomed(px: f32) -> f32 {
   crate::headers::zoom_px(px)
}

/// `px` as it is, where no row can have a slider.
#[cfg(not(x86_desktop))]
const fn zoomed(px: f32) -> f32 {
   px
}

fn px(px: f32) -> u64 {
   gpui_px(zoomed(px))
}

/// A row's `height` whose last bits say its slider is at `place`, too little
/// to see.
fn marked(height: f32, place: u8) -> u64 {
   gpui_px(f32::from_bits(
      height.to_bits() & !MARKED | MARK | u32::from(place),
   ))
}

/// The place `size` was [`marked`] with on a row of `height`.
fn place_in(size: u64, height: f32) -> Option<usize> {
   let place = usize::try_from(size.checked_sub(marked(height, 0))? >> 32).ok()?;
   (size << 32 == 0 && place < PLACES).then_some(place)
}

/// Makes room for the slider at `place` on the row `node` and has the row's
/// box say so. Returns the node.
///
/// # Safety
/// `node` is the row's live node, which the caller owns, on the UI thread.
pub unsafe fn mark(node: usize, place: u8) -> usize {
   let (Some(&getter), Some(layout)) = (NODE_STYLE.get(), gpui::layout()) else {
      return node;
   };
   if node == 0 || !wanted() {
      return node;
   }
   let mut node = std::ptr::with_exposed_provenance_mut::<c_void>(node);
   // SAFETY: the getter Discord's own setters call on the handle, which it
   // may replace by one of a copy.
   let style = unsafe { getter((&raw mut node).cast_const()) };
   if !style.is_null() {
      // SAFETY: that node's live `StyleRefinement`, laid out as GPUI's.
      let style = unsafe { Style::at(style, &layout.style) };
      let height = marked(zoomed(HEIGHT), place);
      style.length(style.at.size[1], height);
      style.length(style.at.min_size[1], height);
      style.length(style.at.padding[2], px(LOWER));
      SHOWN.store(true, Ordering::Relaxed);
   }
   node.expose_provenance()
}

/// Has the box of the row `node` say it ends in a radio button, `on` or not.
/// Returns the node.
///
/// # Safety
/// As [`mark`].
pub unsafe fn mark_radio(node: usize, on: bool) -> usize {
   let (Some(&getter), Some(layout)) = (NODE_STYLE.get(), gpui::layout()) else {
      return node;
   };
   if node == 0 || !wanted() {
      return node;
   }
   let mut node = std::ptr::with_exposed_provenance_mut::<c_void>(node);
   // SAFETY: as in `mark`.
   let style = unsafe { getter((&raw mut node).cast_const()) };
   if !style.is_null() {
      // SAFETY: as in `mark`.
      let style = unsafe { Style::at(style, &layout.style) };
      style.length(style.at.max_size[1], radio_height(on));
      // Keeps a long label clear of the button.
      style.length(style.at.padding[1], px(SIDE.mul_add(2.0, 18.0)));
      SHOWN.store(true, Ordering::Relaxed);
   }
   node.expose_provenance()
}

fn radio_height(on: bool) -> u64 {
   gpui_px(RADIO + f32::from(u8::from(on)))
}

/// Whether the button of a row whose largest height is `size` is on, when it
/// has one.
fn radio_in(size: u64) -> Option<bool> {
   [false, true].into_iter().find(|&on| size == radio_height(on))
}

/// The radio button at a row's end, over the space its label leaves.
fn draw_radio(on: bool) -> Option<RawAnyElement> {
   let mut end = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut end, |s| {
      s.set(s.at.position, gpui::POSITION_ABSOLUTE);
      s.lengths(&[s.at.inset[0], s.at.inset[2]], px(0.0));
      s.length(s.at.inset[1], px(SIDE));
      s.set(s.at.align_items, ITEMS_CENTER);
   });
   let button = crate::plugin_menu::radio(on, &popout::Colors::now(), px)?;
   gpui::div_any(gpui::push_div(end, button))
}

/// Puts the slider on a row [`mark`] made room on, or the radio button on one
/// [`mark_radio`] marked.
///
/// # Safety
/// `div` is a live `Div` whose layout begins, on the UI thread.
pub unsafe fn lay_out(div: *mut u8) {
   let mut place = None;
   let mut radio = None;
   // SAFETY: the caller's live `Div`.
   unsafe {
      gpui::restyle(div, |s| {
         let size = s.read::<u64>(s.at.size[1]);
         if size == s.read::<u64>(s.at.min_size[1]) {
            place = size.and_then(|size| place_in(size, zoomed(HEIGHT)));
         }
         radio = s.read::<u64>(s.at.max_size[1]).and_then(radio_in);
      });
   }
   if let Some(on) = radio {
      if let Some(drawn) = gpui::with_app(gpui::known_app(), || draw_radio(on)) {
         // SAFETY: the caller's live `Div`, before it reads its children.
         unsafe { crate::views::fill(div, Vec::new(), vec![drawn], false) };
      }
      return;
   }
   let Some(token) = place.map(|place| places().tokens[place]) else {
      return;
   };
   let Some(spec) = rows().get(&token).cloned() else {
      return;
   };
   let value = drag()
      .as_ref()
      .filter(|drag| {
         drag.token == token && drag.done.is_none_or(|done| done.elapsed() < SETTLE)
      })
      .map_or(spec.value, |drag| drag.value);
   let Some(drawn) = gpui::with_app(gpui::known_app(), || draw(token, &spec, value)) else {
      return;
   };
   // SAFETY: the caller's live `Div`, before it reads its children.
   unsafe { crate::views::fill(div, Vec::new(), vec![drawn], false) };
}

/// The value in the row's upper corner and the slider along its foot. A press
/// on any of the row stays here, so the menu stays open.
fn draw(token: u64, spec: &Spec, value: f64) -> Option<RawAnyElement> {
   let colors = popout::Colors::now();
   let share = spec.share(value);
   let mut over = gpui::raw_div()?;
   gpui::style_div(&mut over, |s| {
      s.set(s.at.position, gpui::POSITION_ABSOLUTE);
      s.lengths(&s.at.inset, px(0.0));
   });
   modal::swallow_presses(&mut over);
   if let Some(moves) = popout::moves() {
      modal::listen_mouse_up(&mut over, moves, &RELEASE_VTBL);
   }

   let mut readout = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut readout, |s| {
      s.set(s.at.position, gpui::POSITION_ABSOLUTE);
      s.length(s.at.inset[0], px(0.0));
      s.length(s.at.inset[1], px(SIDE));
      s.length(s.at.size[1], px(HEIGHT - LOWER));
      s.set(s.at.align_items, ITEMS_CENTER);
   });
   let text = gpui::text_line(&spec.text(value), colors.muted, zoomed(12.0), Some(500.0))?;
   over = gpui::push_div(over, gpui::push_div(readout, text));

   let mut track = gpui::raw_div()?;
   gpui::style_div(&mut track, |s| {
      s.set(s.at.position, gpui::POSITION_ABSOLUTE);
      s.lengths(&[s.at.inset[1], s.at.inset[3]], px(SIDE + THUMB / 2.0));
      s.length(s.at.inset[2], px(BELOW));
      s.length(s.at.size[1], px(THUMB));
   });
   gpui::pointing(&mut track);
   let groove = popout::token("slider-track-background", colors.border);
   let filled = popout::token(
      "slider-indicator-background",
      crate::mana_theme::color_to_hsla(crate::mana_theme::sunbird_palette().accent, None),
   );
   track = gpui::push_div(track, rail(1.0, groove)?);
   track = gpui::push_div(track, rail(share, filled)?);
   let mut thumb = gpui::raw_div()?;
   gpui::style_div(&mut thumb, |s| {
      s.set(s.at.position, gpui::POSITION_ABSOLUTE);
      s.length(s.at.inset[0], px(0.0));
      s.length(s.at.inset[3], gpui::fraction(share));
      s.length(s.at.margin[3], px(-THUMB / 2.0));
      s.lengths(&s.at.size, px(THUMB));
      s.lengths(&s.at.corner_radii, px(THUMB / 2.0));
      s.solid_background([0.0, 0.0, 1.0, 1.0]);
   });
   track = gpui::push_div(track, thumb);
   let data = std::ptr::without_provenance_mut(usize::try_from(token).ok()?);
   modal::listen_mouse_down(&mut track, data, &PRESS_VTBL);
   gpui::div_any(gpui::push_div(over, track))
}

/// The groove, or the share of it up to the thumb.
fn rail(share: f32, color: [f32; 4]) -> Option<RawDiv> {
   let mut part = gpui::raw_div()?;
   gpui::style_div(&mut part, |s| {
      s.set(s.at.position, gpui::POSITION_ABSOLUTE);
      s.length(s.at.inset[0], px((THUMB - RAIL) / 2.0));
      s.length(s.at.inset[3], px(0.0));
      s.length(s.at.size[0], gpui::fraction(share));
      s.length(s.at.size[1], px(RAIL));
      s.lengths(&s.at.corner_radii, px(RAIL / 2.0));
      s.solid_background(color);
   });
   Some(part)
}

/// Keeps a release on the row, or anywhere at the end of a drag, from picking
/// a row.
///
/// # Safety
/// Called by GPUI with the Rust ABI of a mouse-up listener.
unsafe fn release(
   _data: *const u8,
   _event: *const c_void,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      let keep = if phase == modal::PHASE_CAPTURE {
         drag()
            .as_ref()
            .is_some_and(|drag| drag.done.is_none_or(|done| done.elapsed() < STILL))
      } else {
         phase == modal::PHASE_BUBBLE && modal::hovered(hitbox, window)
      };
      if keep {
         // SAFETY: GPUI hands mouse listeners the live `&mut App`.
         unsafe { modal::stop_propagation(app) };
      }
   });
}

/// Starts a drag on the slider of the row `data`, its thumb where the press
/// was.
///
/// # Safety
/// Called by GPUI with the Rust ABI of a mouse-down listener.
unsafe fn press(
   data: *const u8,
   event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase != modal::PHASE_BUBBLE
         || !modal::hovered(hitbox, window)
         || !crate::double_click::primary_press(event.cast())
      {
         return;
      }
      // SAFETY: GPUI hands mouse listeners the live `&mut App`.
      unsafe { modal::stop_propagation(app) };
      // SAFETY: this listener's live hitbox.
      let Some([left, _, width, _]) = (unsafe { popout::bounds(hitbox) }) else {
         return;
      };
      let (Ok(token), Some((x, _)), Some(from)) = (
         u64::try_from(data.addr()),
         crate::double_click::press_position(event.cast()),
         phoenix_ui_desktop::pointer(),
      ) else {
         return;
      };
      let Some(spec) = rows().get(&token).cloned().filter(|_| width > 0.0) else {
         return;
      };
      let share = (x - left) / width;
      let value = spec.at(share);
      let busy = drag()
         .replace(Drag {
            token,
            spec,
            value,
            done: None,
         })
         .is_some_and(|drag| drag.done.is_none());
      crate::accessories::invalidate_discord_windows();
      if !busy {
         let _ = std::thread::Builder::new()
            .name("sunbird-menu-slider".to_owned())
            .spawn(move || follow(from.x, share, width));
      }
   });
}

/// Moves the thumb from `share` with the pointer, which was at `from` then,
/// along a track `width` wide, and tells the plugin when it stands still.
fn follow(from: f32, share: f32, width: f32) {
   let mut told = None;
   let mut moved = Instant::now();
   loop {
      std::thread::sleep(LOOK);
      let pointer = phoenix_ui_desktop::pointer();
      let down = pointer.as_ref().is_some_and(|pointer| pointer.primary_down);
      let mut held = drag();
      let Some(drag) = held.as_mut() else {
         return;
      };
      let mut redraw = false;
      if let Some(pointer) = pointer.filter(|pointer| pointer.primary_down) {
         let value = drag.spec.at(share + (pointer.x - from) / width);
         if value.to_bits() != drag.value.to_bits() {
            drag.value = value;
            moved = Instant::now();
            redraw = true;
         }
      } else {
         drag.done = Some(Instant::now());
      }
      let (token, value) = (drag.token, drag.value);
      drop(held);
      if told != Some(value.to_bits()) && (!down || moved.elapsed() >= STILL) {
         told = Some(value.to_bits());
         crate::menus::slid(token, value);
      }
      if redraw {
         crate::accessories::invalidate_discord_windows();
      }
      if !down {
         return;
      }
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   fn zoom() -> Spec {
      serde_json::from_str(r#"{"min":1,"max":50,"value":2,"decimals":3,"unit":"x"}"#).unwrap()
   }

   #[test]
   fn a_value_goes_along_the_track_and_back() {
      let zoom = zoom();
      assert!(zoom.valid());
      assert!((zoom.at(0.5) - 25.5).abs() < 1e-9);
      assert!((zoom.share(25.5) - 0.5).abs() < 1e-6);
      assert_eq!((zoom.at(-1.0), zoom.at(2.0)), (1.0, 50.0));
      assert_eq!((zoom.share(0.0), zoom.share(99.0)), (0.0, 1.0));
      assert_eq!(zoom.text(2.0), "2.000x");
   }

   #[test]
   fn a_slider_needs_a_range() {
      assert!(!Spec { max: 1.0, ..zoom() }.valid());
      assert!(!Spec { value: f64::NAN, ..zoom() }.valid());
      assert!(
         !Spec {
            min: -f64::MAX,
            max: f64::MAX,
            ..zoom()
         }
         .valid()
      );
   }

   #[test]
   fn a_row_is_told_by_its_height() {
      for height in [HEIGHT, HEIGHT * 1.5, HEIGHT * 0.9] {
         for place in 0..32 {
            let size = marked(height, place);
            assert_eq!(place_in(size, height), Some(usize::from(place)));
            assert_eq!(place_in(size | 1, height), None);
            assert_eq!(place_in(size, height + 1.0), None);
         }
         assert_eq!(place_in(gpui_px(height.round()), height), None);
      }
      assert_eq!(place_in(0, HEIGHT), None);
      assert_eq!(place_in(u64::MAX, HEIGHT), None);
   }

   #[test]
   fn a_radio_button_is_told_by_the_largest_height() {
      for on in [false, true] {
         assert_eq!(radio_in(radio_height(on)), Some(on));
         assert_eq!(place_in(radio_height(on), HEIGHT), None);
      }
      for size in [0, u64::MAX, gpui_px(HEIGHT), marked(HEIGHT, 1)] {
         assert_eq!(radio_in(size), None);
      }
   }

   #[test]
   fn a_row_keeps_its_place_until_others_need_it() {
      let mut places = Places {
         tokens: [0; PLACES],
         next:   0,
      };
      assert_eq!(
         (places.place(7), places.place(8), places.place(7)),
         (0, 1, 0)
      );
      for token in 100..130 {
         places.place(token);
      }
      assert_eq!(places.place(7), 0);
      assert_eq!(places.place(200), 0);
      assert_eq!(places.place(7), 1);
   }
}
