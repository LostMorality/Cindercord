//! The bar at the top of the window, as Discord's Electron client draws its
//! notices: one line of text with a button after it and a cross at its end,
//! over the full width under the title bar. One shows at a time, the others
//! wait in the order they came.

use std::{
   collections::VecDeque,
   ffi::c_void,
   sync::{
      Mutex,
      MutexGuard,
      PoisonError,
   },
};

use super::{
   CURSOR_POINTING_HAND,
   POSITION_ABSOLUTE,
   noop_drop,
};
use crate::gpui::{
   self,
   RawDiv,
   RcFnVtbl,
   gpui_px,
};

/// The title bar the bar sits under, and the bar's own height.
const TITLE_BAR: f32 = 36.0;
const HEIGHT: f32 = 36.0;
const BUTTON_HEIGHT: f32 = 24.0;
const FONT: f32 = 14.0;
const WHITE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
/// Bars kept, the shown one too: past it a new one is refused.
const MAX_KEPT: usize = 20;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
   #[default]
   Default,
   Warning,
   Danger,
   Info,
   Success,
}

impl Kind {
   /// The theme's colors for its background and text, `None` for the accent
   /// under white.
   const fn tokens(self) -> Option<[&'static str; 2]> {
      match self {
         Self::Default => None,
         Self::Warning => Some(["notice-background-warning", "notice-text-warning"]),
         Self::Danger => Some(["notice-background-critical", "notice-text-critical"]),
         Self::Info => Some(["notice-background-info", "notice-text-info"]),
         Self::Success => Some(["notice-background-positive", "notice-text-positive"]),
      }
   }

   /// Its background and text.
   fn colors(self) -> [[f32; 4]; 2] {
      let hsla = |color| crate::mana_theme::color_to_hsla(color, None);
      let read = self.tokens().and_then(|[back, text]| {
         Some([
            hsla(crate::mana_theme::read_token(back)?),
            hsla(crate::mana_theme::read_token(text)?),
         ])
      });
      let pal = crate::mana_theme::sunbird_palette();
      read.unwrap_or_else(|| {
         let back = if self == Self::Danger { pal.danger } else { pal.accent };
         [hsla(back), WHITE]
      })
   }
}

#[derive(Clone, Debug)]
pub struct Bar {
   pub plugin: String,
   pub text:   String,
   pub button: String,
   /// The button is the plugin's to answer, else it closes the bar.
   pub action: bool,
   pub kind:   Kind,
}

static BARS: Mutex<VecDeque<(u64, Bar)>> = Mutex::new(VecDeque::new());

fn bars() -> MutexGuard<'static, VecDeque<(u64, Bar)>> {
   BARS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Shows `bar`, or queues it behind the one shown. `None` when nothing can be
/// drawn over Discord on this build or too many wait.
pub fn show(bar: Bar) -> Option<u64> {
   if !super::ready() {
      return None;
   }
   let id = super::next_id();
   {
      let mut bars = bars();
      if bars.len() >= MAX_KEPT {
         return None;
      }
      bars.push_back((id, bar));
   }
   crate::modal::refresh_overlays();
   Some(id)
}

pub fn is_empty() -> bool {
   bars().is_empty()
}

/// Takes `plugin`'s bar `id` away, `false` when it has none.
pub fn close(plugin: &str, id: u64) -> bool {
   take(|(held, bar)| *held == id && bar.plugin == plugin).is_some()
}

fn take(is: impl Fn(&(u64, Bar)) -> bool) -> Option<Bar> {
   let taken = {
      let mut bars = bars();
      let at = bars.iter().position(is)?;
      bars.remove(at)
   };
   crate::modal::refresh_overlays();
   taken.map(|(_, bar)| bar)
}

/// Takes every bar away whose plugin `gone` names.
pub fn retain(gone: impl Fn(&str) -> bool) {
   let changed = {
      let mut bars = bars();
      let before = bars.len();
      bars.retain(|(_, bar)| !gone(&bar.plugin));
      bars.len() != before
   };
   if changed {
      crate::modal::refresh_overlays();
   }
}

/// The button was pressed: the plugin answers, or the bar closes.
fn pressed(id: u64) {
   let found = bars().iter().find(|(held, _)| *held == id).cloned();
   match found {
      Some((_, bar)) if bar.action => super::surface::bar_pressed(&bar.plugin, id),
      Some(_) => closed(id),
      None => {},
   }
}

fn closed(id: u64) {
   if let Some(bar) = take(|(held, _)| *held == id) {
      super::surface::bar_closed(&bar.plugin, id);
   }
}

/// A zero-sized listener for `call`, the bar's id riding in its data pointer
/// as on [`super::CLOSE_VTBL`].
const fn vtbl(call: *const c_void) -> RcFnVtbl {
   RcFnVtbl {
      drop_in_place: noop_drop as *const c_void,
      size:          0,
      align:         1,
      call_once:     call,
      call_mut:      call,
      call,
      extra:         std::ptr::null(),
   }
}

static PRESS_VTBL: RcFnVtbl = vtbl(on_press as *const c_void);
static CLOSE_VTBL: RcFnVtbl = vtbl(on_close as *const c_void);

/// Rust ABI like the `Fn::call` slot it fills, see `modal::scrim_press`.
unsafe fn on_press(
   data: *const u8,
   _event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   _app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase == crate::modal::PHASE_BUBBLE && crate::modal::hovered(hitbox, window) {
         pressed(data as u64);
      }
   });
}

/// [`on_press`] for the cross.
unsafe fn on_close(
   data: *const u8,
   _event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   _app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase == crate::modal::PHASE_BUBBLE && crate::modal::hovered(hitbox, window) {
         closed(data as u64);
      }
   });
}

/// The shown bar, laid under the title bar, or `None` when there is none.
pub fn build() -> Option<RawDiv> {
   const ALIGN_CENTER: u8 = 4;
   const JUSTIFY_CENTER: u8 = 4;
   let (id, bar) = bars().front().cloned()?;
   let [back, ink] = bar.kind.colors();
   let mut row = gpui::h_row(12.0, false)?;
   gpui::style_div(&mut row, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.length(s.at.inset[0], gpui_px(TITLE_BAR));
      s.lengths(&[s.at.inset[1], s.at.inset[3]], gpui_px(0.0));
      s.length(s.at.size[1], gpui_px(HEIGHT));
      // Room for the cross on both sides, so the words stay centered.
      s.pad_xy(40.0, 0.0);
      s.set(s.at.align_items, ALIGN_CENTER);
      s.set(s.at.justify_content, JUSTIFY_CENTER);
      s.solid_background(back);
   });
   crate::modal::swallow_presses(&mut row);

   let mut words = gpui::text_line(&bar.text, ink, FONT, Some(500.0))?;
   // A text too long for the window is cut off before the button.
   gpui::style_div(&mut words, gpui::Style::clip_name_suffix);
   row = gpui::push_div(row, words);

   let mut button = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut button, |s| {
      s.length(s.at.size[1], gpui_px(BUTTON_HEIGHT));
      s.pad_xy(8.0, 0.0);
      s.float(s.at.flex_shrink, 0.0);
      s.set(s.at.align_items, ALIGN_CENTER);
      s.set(s.at.justify_content, JUSTIFY_CENTER);
      s.lengths(&s.at.corner_radii, gpui_px(4.0));
      s.lengths(&s.at.border_widths, gpui_px(1.0));
      s.hsla(s.at.border_color, ink);
      s.set(s.at.mouse_cursor, CURSOR_POINTING_HAND);
   });
   if crate::modal::listen_mouse_down(&mut button, id as *mut u8, &PRESS_VTBL) {
      let label = gpui::text_line(&bar.button, ink, FONT, Some(500.0))?;
      row = gpui::push_div(row, gpui::push_div(button, label));
   }

   let mut cross = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut cross, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.lengths(&[s.at.inset[0], s.at.inset[1]], gpui_px(0.0));
      s.lengths(&s.at.size, gpui_px(HEIGHT));
      s.set(s.at.align_items, ALIGN_CENTER);
      s.set(s.at.justify_content, JUSTIFY_CENTER);
      s.set(s.at.mouse_cursor, CURSOR_POINTING_HAND);
   });
   match gpui::svg_any("icons/XSmall.svg", gpui_px(18.0), ink) {
      Some(mut glyph) => gpui::push_any(&mut cross, &mut glyph).then_some(())?,
      None => cross = gpui::push_div(cross, gpui::text_line("\u{d7}", ink, 20.0, None)?),
   }
   crate::modal::listen_mouse_down(&mut cross, id as *mut u8, &CLOSE_VTBL)
      .then(|| gpui::push_div(row, cross))
}

#[cfg(test)]
mod tests {
   use super::*;

   fn bar(plugin: &str) -> Bar {
      Bar {
         plugin: plugin.to_owned(),
         text:   "text".to_owned(),
         button: "Dismiss".to_owned(),
         action: false,
         kind:   Kind::Default,
      }
   }

   #[test]
   fn a_bar_is_closed_by_its_own_plugin_only() {
      bars().extend([(1, bar("a")), (2, bar("b")), (3, bar("a"))]);
      assert!(!close("b", 1));
      assert!(close("a", 1));
      assert_eq!(bars().front().map(|(id, _)| *id), Some(2));
      retain(|plugin| plugin == "a");
      assert_eq!(bars().iter().map(|(id, _)| *id).collect::<Vec<_>>(), [2]);
      pressed(2);
      assert!(bars().is_empty());
   }
}
