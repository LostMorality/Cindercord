//! A slider drawn as a thin bar whose thumb shows under the pointer. A press
//! anywhere on it moves the thumb there and holds it.
//!
//! It follows the OS pointer on a thread of its own, since the views it can be
//! in draw at different times.

use std::{
   ffi::c_void,
   sync::{
      Arc,
      Mutex,
      MutexGuard,
      PoisonError,
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_runtime::{
   PageEvent,
   PageNode,
   SliderBar,
};

use super::{
   ModalAction,
   OUTSIDE_MODAL,
   PHASE_BUBBLE,
   POSITION_ABSOLUTE,
   Tree,
   boxes,
   hovered,
   listen_mouse_down,
   lookup_modal_action,
   over,
   register_modal_action,
};
use crate::{
   gpui::{
      self,
      RawDiv,
      RcFnVtbl,
      gpui_px,
   },
   popout,
   slider::Scale,
};

/// The least a bar is high, thumb or not, so it is easy to press.
const HIGH: f32 = 24.0;
const TICK: Duration = Duration::from_millis(16);
/// How often the plugin hears of a drag.
const TELL: Duration = Duration::from_millis(50);
/// How long the thumb stays where it was dropped before the plugin's own value
/// counts again.
const SETTLE: Duration = Duration::from_millis(400);
/// Where in the fill its second color starts to come in.
const SECOND: f32 = 0.8;
/// The angle of a gradient from the left to the right.
const RIGHT: f32 = 90.0;

/// What a press on a bar needs, kept with the frame that drew it.
#[derive(Clone)]
pub(super) struct Grab {
   page:     u64,
   node:     u32,
   scale:    Scale,
   on_event: Arc<dyn Fn(PageEvent) + Send + Sync>,
}

struct Drag {
   page:  u64,
   node:  u32,
   /// Where the thumb is, as a share of the bar.
   at:    f32,
   /// Tells this drag from the one after it.
   since: Instant,
}

static DRAG: Mutex<Option<Drag>> = Mutex::new(None);
static PRESS_VTBL: RcFnVtbl = RcFnVtbl::zst(press as *const c_void);

fn drag() -> MutexGuard<'static, Option<Drag>> {
   DRAG.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether bars can be pressed on this build.
pub(super) fn ready() -> bool {
   popout::ready() && gpui::supports_hover_style() && phoenix_ui_desktop::has_pointer()
}

fn piece(bar: &SliderBar, high: f32, share: f32, colors: &str) -> Option<RawDiv> {
   let mut piece = gpui::raw_div()?;
   gpui::style_div(&mut piece, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.length(s.at.inset[0], gpui_px((high - bar.height) / 2.0));
      s.length(s.at.inset[3], gpui_px(0.0));
      s.length(s.at.size[0], gpui::fraction(share));
      s.length(s.at.size[1], gpui_px(bar.height));
      s.lengths(&s.at.corner_radii, gpui_px(bar.height / 2.0));
      match boxes::fill(colors) {
         Some((from, Some(to))) => s.gradient_background(RIGHT, [(from, SECOND), (to, 1.0)]),
         Some((color, None)) => s.solid_background(color),
         None => {},
      }
   });
   Some(piece)
}

fn thumb(bar: &SliderBar, high: f32, share: f32) -> Option<RawDiv> {
   let mut dot = gpui::raw_div()?;
   gpui::style_div(&mut dot, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.length(s.at.inset[0], gpui_px((high - bar.thumb) / 2.0));
      s.length(s.at.inset[3], gpui_px(-bar.thumb / 2.0));
      s.lengths(&s.at.size, gpui_px(bar.thumb));
      s.lengths(&s.at.corner_radii, gpui_px(bar.thumb / 2.0));
      if let Some(color) = boxes::variable(&bar.thumb_color) {
         s.solid_background(color);
      }
   });
   let mut anchor = gpui::raw_div()?;
   gpui::style_div(&mut anchor, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.length(s.at.inset[0], gpui_px(0.0));
      s.length(s.at.inset[3], gpui::fraction(share));
      s.length(s.at.size[0], gpui_px(0.0));
      s.length(s.at.size[1], gpui_px(high));
   });
   Some(gpui::push_div(anchor, dot))
}

impl Tree<'_> {
   /// The slider `node` as `bar` says.
   pub(super) fn slider_bar(
      &self,
      node: &PageNode,
      [min, max, step, value]: [f32; 4],
      bar: &SliderBar,
   ) -> Option<RawDiv> {
      // One without a length, like a song nobody knows the length of.
      let scale = Scale::checked(min, max, step);
      let page = self.page & !OUTSIDE_MODAL;
      let dragged = drag()
         .as_ref()
         .filter(|drag| (drag.page, drag.node) == (page, node.key))
         .map(|drag| drag.at);
      let share = dragged
         .or_else(|| Some(scale?.to_fraction(value)))
         .unwrap_or_default();
      let high = bar.thumb.max(HIGH);
      let mut block = gpui::raw_div()?;
      gpui::style_div(&mut block, |s| {
         s.length(s.at.size[0], gpui::W_FULL);
         s.length(s.at.size[1], gpui_px(high));
         s.float(s.at.flex_shrink, 0.0);
      });
      block = gpui::push_div(block, piece(bar, high, 1.0, &bar.track)?);
      block = gpui::push_div(block, piece(bar, high, share, &bar.fill)?);
      let mut lit = gpui::raw_div()?;
      gpui::style_div(&mut lit, |s| {
         s.set(s.at.position, POSITION_ABSOLUTE);
         s.lengths(&s.at.inset, gpui_px(0.0));
         s.float(s.at.opacity, if dragged.is_some() { 1.0 } else { 0.0 });
      });
      gpui::hover_style(&mut lit, &format!("{}-lit", self.id(node)), |s| {
         s.float(s.at.opacity, 1.0);
      });
      lit = gpui::push_div(lit, piece(bar, high, share, &bar.hover_fill)?);
      lit = gpui::push_div(lit, thumb(bar, high, share)?);
      block = gpui::push_div(block, lit);
      crate::floating_panels::leave_press_to_control(&mut block);
      if let Some(scale) = scale {
         gpui::pointing(&mut block);
         let action = register_modal_action(ModalAction::Bar(Grab {
            page,
            node: node.key,
            scale,
            on_event: Arc::clone(self.on_event),
         }));
         listen_mouse_down(&mut block, (action + 1) as *mut u8, &PRESS_VTBL);
      }
      Some(block)
   }
}

/// # Safety
/// Called by GPUI with the Rust ABI of a mouse-down listener.
unsafe fn press(
   data: *const u8,
   event: *const c_void,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   _app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase == PHASE_BUBBLE
         && crate::double_click::primary_press(event)
         && hovered(hitbox, window)
         && let Some(ModalAction::Bar(grab)) = lookup_modal_action((data as u64).wrapping_sub(1))
         && let Some((x, _)) = crate::double_click::press_position(event)
         // SAFETY: this listener's live hitbox.
         && let Some([left, _, width, _]) = unsafe { popout::bounds(hitbox) }
         && width > 0.0
      {
         hold(grab, (x - left) / width, width);
      }
   });
}

/// Moves the thumb to `at` and follows the pointer until its button is up.
fn hold(grab: Grab, at: f32, width: f32) {
   let since = Instant::now();
   let from = phoenix_ui_desktop::pointer();
   let at = at.clamp(0.0, 1.0);
   *drag() = Some(Drag {
      page: grab.page,
      node: grab.node,
      at,
      since,
   });
   crate::floating_panels::cancel_drag();
   let page = grab.page;
   over::redraw(page);
   let spawned = std::thread::Builder::new()
      .name("sunbird-bar-drag".to_owned())
      .spawn(move || follow(&grab, at, width, from, since));
   if spawned.is_err() {
      *drag() = None;
      over::redraw(page);
   }
}

fn follow(
   grab: &Grab,
   start: f32,
   width: f32,
   from: Option<phoenix_ui_desktop::Pointer>,
   since: Instant,
) {
   let ours = |drag: &Drag| drag.since == since;
   let tell = |value: f32| (grab.on_event)(PageEvent::Typed(grab.node, value.to_string()));
   let mut at = start;
   let mut told = grab.scale.to_value(start);
   let mut told_at = Instant::now();
   tell(told);
   while let Some((from, now)) = from.and_then(|from| Some((from, from.during_drag()?)))
      && now.primary_down
   {
      let to = moved(start, now.x - from.x, width);
      if to.to_bits() != at.to_bits() {
         at = to;
         let held = drag()
            .as_mut()
            .filter(|drag| ours(drag))
            .map(|drag| drag.at = at)
            .is_some();
         if !held {
            return;
         }
         over::redraw(grab.page);
      }
      let value = grab.scale.to_value(at);
      if value.to_bits() != told.to_bits() && told_at.elapsed() >= TELL {
         (told, told_at) = (value, Instant::now());
         tell(value);
      }
      std::thread::sleep(TICK);
   }
   let value = grab.scale.to_value(at);
   if value.to_bits() != told.to_bits() {
      tell(value);
   }
   std::thread::sleep(SETTLE);
   let ended = drag().take_if(|drag| ours(drag)).is_some();
   if ended {
      over::redraw(grab.page);
   }
}

/// Where the thumb is once the pointer went `by` pixels from the press that
/// put it at `start`.
fn moved(start: f32, by: f32, width: f32) -> f32 {
   (start + by / width).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
   use super::moved;

   #[test]
   fn a_thumb_stays_on_its_bar() {
      assert!((moved(0.5, 25.0, 100.0) - 0.75).abs() < 0.001);
      assert!(moved(0.5, 80.0, 100.0) >= 1.0);
      assert!(moved(0.5, -80.0, 100.0) <= 0.0);
   }
}
