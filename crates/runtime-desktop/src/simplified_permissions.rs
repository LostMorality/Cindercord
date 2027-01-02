//! Hides or folds the simplified card on a channel's permission page for the
//! `hide-simplified-permissions` and `collapse-simplified-permissions` tweaks
//! ([`phoenix_sigs::locate::hide_simplified_permissions`]).
//!
//! Redirects only the page builder's call that adds the card. While enabled,
//! the card's `AnyElement` is moved into a `display: none` holder and the
//! holder is added in its place, so the builder still owns and drops the card
//! as before and lays it out at no size. Every other caller of the shared
//! child adder is untouched.
//!
//! A folding card goes under a title instead, which opens and closes it. Each
//! page that opens starts it over: the page is told by its view, which the
//! window has on top of its stack while the page is built.

use std::{
   cell::Cell,
   ffi::c_void,
   ptr,
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicBool,
         AtomicUsize,
         Ordering,
      },
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_hook::image::Image;
use phoenix_sigs::locate::hide_simplified_permissions;

use crate::{
   gpui::{
      self,
      RawAnyElement,
      RawDiv,
      RcFnVtbl,
      zoomed,
   },
   redraw::EntityId,
};

/// The page builder's child adder, `fn(self, child: AnyElement) -> Self` for
/// its 0x88-byte builder: `rcx` is the returned builder's slot, `rdx` the
/// builder moved in by address and `r8` the child moved in by address. It
/// returns `rcx`.
type AddFn = unsafe extern "C" fn(*mut u8, *mut u8, *mut RawAnyElement) -> *mut u8;

static ADD: OnceLock<AddFn> = OnceLock::new();
static READY: AtomicBool = AtomicBool::new(false);
static ON: AtomicBool = AtomicBool::new(false);
static FOLDING: AtomicBool = AtomicBool::new(false);
/// Counts the times folding went on: a window seen before may be gone.
static TURNS: AtomicUsize = AtomicUsize::new(0);
static STARTS_CLOSED: AtomicBool = AtomicBool::new(false);
static FOLD: Mutex<Fold> = Mutex::new(Fold {
   page:   None,
   seen:   false,
   open:   true,
   turned: None,
});
static TITLE_VTBL: RcFnVtbl = RcFnVtbl::zst(title_press as *const c_void);

thread_local! {
   /// The window that last began laying out a `Div`, 0 before any, and what
   /// [`TURNS`] was then.
   static WINDOW: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
}

/// The title Equicord gives the card, `text-lg/semibold`.
const TITLE: &str = "Simplified permissions";
const TITLE_SIZE: f32 = 20.0;
const TITLE_LINE: f32 = 24.0;
const TITLE_WEIGHT: f32 = 600.0;
/// Its caret's size, and between the two.
const CARET: f32 = 20.0;
const CARET_GAP: f32 = 4.0;
/// Over the title.
const TOP: f32 = 16.0;
/// How long the caret turns, in how many steps from open to closed.
const TURN: Duration = Duration::from_millis(200);
const STEPS: u8 = 12;

/// Whether the card is open on the page last built, and when that changed.
struct Fold {
   page:   Option<EntityId>,
   seen:   bool,
   open:   bool,
   turned: Option<Instant>,
}

impl Fold {
   /// Whether the card is open on `page`, which starts over when it is new.
   fn on_page(&mut self, page: Option<EntityId>, starts_closed: bool) -> bool {
      if !self.seen || (page.is_some() && page != self.page) {
         *self = Self {
            page,
            seen: true,
            open: !starts_closed,
            turned: None,
         };
      }
      self.open
   }

   /// How far the caret has turned to closed at `now`, in [`STEPS`].
   fn step(&self, now: Instant) -> u8 {
      let gone = self.turned.map_or(1.0, |turned| {
         now.saturating_duration_since(turned).as_secs_f32() / TURN.as_secs_f32()
      });
      let gone = eased(gone.min(1.0));
      let closed = if self.open { 1.0 - gone } else { gone };
      #[expect(
         clippy::cast_possible_truncation,
         clippy::cast_sign_loss,
         reason = "from 0 to STEPS"
      )]
      let step = (closed * f32::from(STEPS)).round() as u8;
      step
   }
}

/// CSS's `ease`, `cubic-bezier(.25, .1, .25, 1)`, at `time` from 0 to 1.
fn eased(time: f32) -> f32 {
   let along = |a: f32, b: f32, t: f32| {
      let left = 1.0 - t;
      (3.0 * left * t).mul_add(left.mul_add(a, t * b), t * t * t)
   };
   let (mut low, mut high) = (0.0_f32, 1.0_f32);
   for _ in 0..16 {
      let middle = f32::midpoint(low, high);
      if along(0.25, 0.25, middle) < time {
         low = middle;
      } else {
         high = middle;
      }
   }
   along(0.1, 1.0, f32::midpoint(low, high))
}

/// Equicord's caret, turned `step` of [`STEPS`] to the left.
fn caret(step: u8) -> String {
   let degrees = -90.0 * f32::from(step) / f32::from(STEPS);
   format!(
      "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><g \
       transform=\"rotate({degrees} 12 12)\"><path d=\"M5.3 9.3a1 1 0 0 1 1.4 0l5.3 5.29 5.3-5.3a1 \
       1 0 1 1 1.4 1.42l-6 6a1 1 0 0 1-1.4 0l-6-6a1 1 0 0 1 0-1.42Z\"/></g></svg>"
   )
}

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

/// Whether the card can fold: a title needs its caret and its press.
pub fn folds() -> bool {
   ready() && crate::icons::ready() && crate::modal::can_listen()
}

pub fn enable(on: bool) {
   ON.store(on, Ordering::Release);
}

/// Has the card fold away, closed at first on `Some(true)`.
pub fn fold(closed: Option<bool>) {
   STARTS_CLOSED.store(closed == Some(true), Ordering::Release);
   if closed.is_some() && !folding() {
      TURNS.fetch_add(1, Ordering::AcqRel);
   }
   if FOLDING.swap(closed.is_some(), Ordering::AcqRel) != closed.is_some() {
      // The layout hook goes in or out as the theme's rules next apply.
      crate::mana_theme::request_apply();
   }
}

pub fn folding() -> bool {
   FOLDING.load(Ordering::Acquire)
}

/// `window` begins laying out a `Div`.
pub fn laying_out(window: usize) {
   let _ = WINDOW.try_with(|cell| cell.set((window, TURNS.load(Ordering::Acquire))));
}

/// The view being built, once the layout hook is in.
fn page() -> Option<EntityId> {
   let (window, turn) = WINDOW.try_with(Cell::get).ok()?;
   if turn != TURNS.load(Ordering::Acquire) {
      return None;
   }
   // SAFETY: on the UI thread, in the layout of the window that last began one:
   // the page is built while its parents are laid out.
   unsafe { crate::redraw::read_current_view(ptr::with_exposed_provenance_mut(window)) }
}

/// `card` under its title, out of sight while closed.
fn folded(card: RawAnyElement) -> RawAnyElement {
   let (open, step) = {
      let mut fold = FOLD.lock().unwrap_or_else(PoisonError::into_inner);
      let open = fold.on_page(page(), STARTS_CLOSED.load(Ordering::Acquire));
      (open, fold.step(Instant::now()))
   };
   let (Some(title), Some(mut column)) = (title(step), gpui::v_stack(0.0)) else {
      return card;
   };
   gpui::style_div(&mut column, |s| {
      s.length(s.at.size[0], gpui::W_FULL);
      s.length(s.at.margin[0], zoomed(TOP));
   });
   column = gpui::push_div(column, title);
   let mut card = if open { card } else { crate::views::hide(card) };
   if !gpui::push_any(&mut column, &mut card) {
      return card;
   }
   gpui::div_any(column).unwrap_or(card)
}

fn title(step: u8) -> Option<RawDiv> {
   let palette = crate::mana_theme::sunbird_palette();
   let color = crate::mana_theme::color_to_hsla(palette.text, None);
   let mut text = gpui::raw_div()?;
   gpui::style_div(&mut text, |s| {
      s.length(s.at.font_size, zoomed(TITLE_SIZE));
      s.length(s.at.line_height, zoomed(TITLE_LINE));
      s.hsla(s.at.text_color, color);
      if let Some(field) = s.at.font_weight {
         s.float(field, TITLE_WEIGHT);
      }
   });
   gpui::push_any(&mut text, &mut gpui::str_to_any(TITLE)?);
   let mut row = gpui::push_div(gpui::h_row(CARET_GAP, false)?, text);
   let path = crate::icons::register(&caret(step))?;
   gpui::push_any(&mut row, &mut gpui::svg_any(path, zoomed(CARET), color)?);
   gpui::pointing(&mut row);
   crate::modal::listen_mouse_down(&mut row, ptr::dangling_mut(), &TITLE_VTBL);
   Some(row)
}


unsafe fn title_press(
   _data: *const u8,
   event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase != crate::modal::PHASE_BUBBLE || !crate::modal::hovered(hitbox, window) {
         return;
      }
      // SAFETY: GPUI hands listeners its live MouseDownEvent.
      let left = event.is_null()
         || unsafe { event.add(crate::profile::MOUSE_BUTTON).read() } == crate::profile::MOUSE_LEFT;
      if !left {
         return;
      }
      // SAFETY: GPUI hands mouse listeners the live `&mut App`.
      unsafe { crate::modal::stop_propagation(app) };
      {
         let mut fold = FOLD.lock().unwrap_or_else(PoisonError::into_inner);
         fold.open = !fold.open;
         fold.turned = Some(Instant::now());
      }
      // The page draws again for each step of the turn, and once past it.
      std::thread::spawn(|| {
         let step = TURN / u32::from(STEPS);
         for _ in 0..=STEPS + 1 {
            crate::modal::force_redraw();
            std::thread::sleep(step);
         }
      });
   });
}

/// Adds the card, inside a hidden holder or under its title while a tweak is
/// on.
extern "C" fn add_detour(out: *mut u8, builder: *mut u8, child: *mut RawAnyElement) -> *mut u8 {
   let add = *ADD.wait();
   if ON.load(Ordering::Acquire) && !child.is_null() {
      // SAFETY: `child` is the caller's temporary holding the card's moved
      // `AnyElement`, which the adder would take; the holder takes it instead
      // (or it is handed back unchanged), and the result goes back in the same
      // slot for the adder to take.
      unsafe { ptr::write(child, crate::views::hide(ptr::read(child))) };
   } else if folding() && !child.is_null() {
      // SAFETY: as above.
      unsafe { ptr::write(child, folded(ptr::read(child))) };
   }
   // SAFETY: forwards the caller's own arguments to the original adder.
   unsafe { add(out, builder, child) }
}

#[cfg(test)]
mod tests {
   use super::*;

   fn fold() -> Fold {
      Fold {
         page:   None,
         seen:   false,
         open:   true,
         turned: None,
      }
   }

   #[test]
   fn a_page_starts_as_the_setting_says_and_keeps_what_was_picked() {
      let mut fold = fold();
      assert!(!fold.on_page(None, true));
      fold.open = true;
      // The setting counts from the next page on.
      assert!(fold.on_page(None, true));
      assert!(fold.on_page(None, false));
   }

   #[test]
   fn the_caret_turns_over_two_tenths_of_a_second() {
      let start = Instant::now();
      let mut fold = fold();
      assert_eq!(fold.step(start), 0);
      fold.open = false;
      fold.turned = Some(start);
      assert_eq!(fold.step(start), 0);
      let half = fold.step(start + TURN / 2);
      assert!((STEPS / 2..STEPS).contains(&half), "{half}");
      assert_eq!(fold.step(start + TURN), STEPS);
      fold.open = true;
      assert_eq!(fold.step(start + TURN * 3), 0);
      assert!(caret(STEPS).contains("rotate(-90 12 12)"));
      assert!(caret(0).contains("rotate(-0 12 12)"));
   }
}
