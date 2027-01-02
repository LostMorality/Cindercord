//! Panels under Discord's row with the game or stream you share, in its card
//! over the voice panel (`window` `panels-under-activity`).
//!
//! The row is a view of its own, whose render returns a finished
//! `AnyElement`. The detour puts that in a column and the panels after it, so
//! the card around the view grows with them.

use std::{
   panic::{
      self,
      AssertUnwindSafe,
   },
   ptr,
   sync::{
      OnceLock,
      PoisonError,
   },
};

use phoenix_hook::image::Image;
use phoenix_runtime::PanelPlace;

use super::{
   PANELS,
   Panel,
   button_row,
   lines,
   progress_bar,
};
use crate::{
   gpui::{
      RawAnyElement,
      RawDiv,
      W_FULL,
      div_any,
      gpui_px,
      push_any,
      push_div,
      style_div,
      v_stack,
   },
   headers::chrome_px,
   mana_theme,
};

/// `(out, props, &mut Window, &mut App) -> AnyElement`.
type RenderFn = unsafe extern "C" fn(*mut RawAnyElement, usize, usize, usize) -> *mut RawAnyElement;

static ORIG: OnceLock<RenderFn> = OnceLock::new();

/// The room around a panel, whose text starts where the row's icon does, and
/// its title, a large semibold heading. All in px at 100% zoom.
const TOP_PX: f32 = 4.0;
const SIDE_PX: f32 = 12.0;
const BOTTOM_PX: f32 = 10.0;
const GAP_PX: f32 = 2.0;
const TITLE_PX: f32 = 20.0;
const TEXT_PX: f32 = 14.0;
const LINE_PX: f32 = 1.0;

/// Hooks the row's render from [`crate::prepare`].
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   if !crate::gpui::supports_push_any() {
      log::warn!("activity row: Div::child for elements was not found, no panels go under it");
      return;
   }
   let render = match crate::located::get("user_panel::activity_row", || {
      phoenix_sigs::locate::user_panel::activity_row(ix)
   }) {
      Ok(render) => render,
      Err(err) => {
         log::warn!("activity row: {err}, no panels go under it");
         return;
      },
   };
   // SAFETY: runs from `prepare` before Discord's threads, and `detour` has the
   // render's signature with the return slot first.
   let Some(orig) = (unsafe {
      crate::hook_sret::<RenderFn>(image, render, detour as *const () as usize, "activity row")
   }) else {
      return;
   };
   let _ = ORIG.set(orig);
   log::info!("activity row: hooked the render @ {render:#x}");
}

/// Whether panels can go under the row.
pub fn hooked() -> bool {
   ORIG.get().is_some()
}

unsafe extern "C" fn detour(
   out: *mut RawAnyElement,
   props: usize,
   window: usize,
   app: usize,
) -> *mut RawAnyElement {
   let orig = *ORIG.wait();
   // SAFETY: forwards the render's own arguments.
   let ret = unsafe { orig(out, props, window, app) };
   if out.is_null() {
      return ret;
   }
   let under = panic::catch_unwind(AssertUnwindSafe(|| {
      crate::gpui::with_app(ptr::with_exposed_provenance_mut(app), under)
   }))
   .unwrap_or_else(|_| {
      log::warn!("activity row: drawing the panels under it failed");
      None
   });
   if let Some(Under {
      column,
      clip,
      mut inner,
      panels,
   }) = under
   {
      // SAFETY: `out` holds the element the render just returned. It moves into
      // `inner`, which only fails where `install` refused to hook, and what it
      // ends up in takes its place.
      unsafe {
         let mut row = out.read();
         if push_any(&mut inner, &mut row) {
            let column = push_div(column, push_div(clip, inner));
            if let Some(all) = div_any(panels.into_iter().fold(column, push_div)) {
               out.write(all);
            }
         }
      }
   }
   ret
}

/// What the row goes in once a panel goes under it, all made before the row is
/// taken apart.
struct Under {
   column: RawDiv,
   /// Cuts off the line the row ends in, which goes under the last panel.
   clip:   RawDiv,
   inner:  RawDiv,
   panels: Vec<RawDiv>,
}

/// The panels to go after the row and what holds them, `None` without any.
fn under() -> Option<Under> {
   let panels = PANELS.lock().unwrap_or_else(PoisonError::into_inner);
   let mut drawn = panels
      .iter()
      .filter(|panel| panel.place == PanelPlace::Activity)
      .filter_map(draw)
      .collect::<Vec<_>>();
   drop(panels);
   let border = mana_theme::color_to_hsla(mana_theme::sunbird_palette().border, None);
   let line = crate::popout::token("border-subtle", border);
   style_div(drawn.last_mut()?, |s| {
      s.length(s.at.border_widths[2], gpui_px(LINE_PX));
      s.hsla(s.at.border_color, line);
   });
   let mut column = v_stack(0.0)?;
   style_div(&mut column, |s| s.length(s.at.size[0], W_FULL));
   let mut clip = v_stack(0.0)?;
   style_div(&mut clip, |s| {
      s.length(s.at.size[0], W_FULL);
      s.set(s.at.overflow_x, super::OVERFLOW_HIDDEN);
      s.set(s.at.overflow_y, super::OVERFLOW_HIDDEN);
   });
   let mut inner = v_stack(0.0)?;
   style_div(&mut inner, |s| {
      s.length(s.at.size[0], W_FULL);
      s.length(s.at.margin[2], gpui_px(-LINE_PX));
   });
   Some(Under {
      column,
      clip,
      inner,
      panels: drawn,
   })
}

fn draw(panel: &Panel) -> Option<RawDiv> {
   let palette = mana_theme::sunbird_palette();
   let text = mana_theme::color_to_hsla(palette.text, None);
   let muted = mana_theme::color_to_hsla(palette.text_muted, None);
   let mut part = v_stack(chrome_px(GAP_PX))?;
   style_div(&mut part, |s| {
      s.length(s.at.size[0], W_FULL);
      s.length(s.at.padding[0], super::scaled(TOP_PX));
      s.length(s.at.padding[1], super::scaled(SIDE_PX));
      s.length(s.at.padding[2], super::scaled(BOTTOM_PX));
      s.length(s.at.padding[3], super::scaled(SIDE_PX));
   });
   let side = super::scaled(-super::CELL_PX);
   part = push_div(
      part,
      lines(&panel.title, text, chrome_px(TITLE_PX), Some(600.0))?,
   );
   if !panel.subtitle.is_empty() {
      part = push_div(
         part,
         lines(&panel.subtitle, text, chrome_px(TEXT_PX), None)?,
      );
   }
   if let Some(progress) = &panel.progress {
      let track = mana_theme::color_to_hsla(palette.border, None);
      let fill = mana_theme::color_to_hsla(palette.accent, None);
      part = push_div(part, progress_bar(progress, track, fill, muted)?);
   }
   if !panel.buttons.is_empty() {
      let mut row = button_row(&panel.buttons)?;
      style_div(&mut row, |s| s.length(s.at.margin[3], side));
      part = push_div(part, row);
   }
   Some(part)
}
