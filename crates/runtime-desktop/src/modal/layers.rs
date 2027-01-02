//! What a plugin sets on a node past its kind: a place over the box it is in,
//! showing only under the pointer, and a looped motion.

use std::{
   ffi::c_void,
   sync::Arc,
};

use phoenix_runtime::{
   Layer,
   Motion,
   MotionKind,
   PageEvent,
   PageKind,
   PageNode,
};

use super::{
   ALIGN_CENTER,
   JUSTIFY_CENTER,
   ModalAction,
   PHASE_CAPTURE,
   POSITION_ABSOLUTE,
   Tree,
   avatar_rounded,
   boxes,
   hovered,
   image_rounded,
   listen_mouse_down,
   lookup_modal_action,
   over,
   over_all,
   register_modal_action,
   schedule_next_frame,
   swallow_presses,
   turned,
};
use crate::gpui::{
   self,
   RawDiv,
   RcFnVtbl,
   gpui_px,
};

/// The priority of what floats over a page Discord has no window over.
const OVER_PAGE: usize = 0x7FF_FFFF;

static AWAY_VTBL: RcFnVtbl = RcFnVtbl::zst(away_press as *const c_void);

/// `drawn` out of the layout, in the middle of what it is pushed in.
fn centered(drawn: RawDiv) -> Option<RawDiv> {
   let mut middle = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut middle, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.lengths(&s.at.inset, gpui_px(0.0));
      s.set(s.at.align_items, ALIGN_CENTER);
      s.set(s.at.justify_content, JUSTIFY_CENTER);
   });
   Some(gpui::push_div(middle, drawn))
}

/// `over` in place of `drawn`, which keeps its room.
fn instead(mut drawn: RawDiv, over: RawDiv) -> Option<RawDiv> {
   gpui::style_div(&mut drawn, |s| s.float(s.at.opacity, 0.0));
   let mut wrap = gpui::raw_div()?;
   gpui::style_div(&mut wrap, |s| s.float(s.at.flex_shrink, 0.0));
   Some(gpui::push_div(
      gpui::push_div(wrap, drawn),
      centered(over)?,
   ))
}

/// The nearest size text is drawn in while it grows. Every size of a letter is
/// kept for good once drawn, so a loop has to come back to the same few.
fn text_step(size: f32) -> f32 {
   (size * 4.0).round() / 4.0
}

/// The picture or text `node` is, `times` its size.
fn grown(node: &PageNode, times: f32) -> Option<RawDiv> {
   let px = |length: u32| f32::from(u16::try_from(length).unwrap_or(u16::MAX)) * times;
   match &node.kind {
      PageKind::Image { url, width, height } => {
         let radius = node.extras.image_radius.map(|radius| radius * times);
         image_rounded(url, px(*width), px(*height), radius)
      },
      PageKind::Avatar { url, size } => avatar_rounded(url, px(*size)),
      PageKind::Label(label) => boxes::label_sized(label, text_step(px(label.size))),
      _ => None,
   }
}

impl Tree<'_> {
   /// `drawn`, which is `node`, where its loop has it now.
   pub(super) fn moved(&self, node: &PageNode, motion: &Motion, drawn: RawDiv) -> Option<RawDiv> {
      if crate::still::is() {
         return Some(drawn);
      }
      schedule_next_frame(self.window, self.app);
      let at = motion.at(gpui::now_ms());
      let other = match motion.kind {
         MotionKind::ShiftX | MotionKind::ShiftY => {
            let mut drawn = drawn;
            gpui::style_div(&mut drawn, |s| {
               let [top, _, _, left] = s.at.inset;
               let edge = if motion.kind == MotionKind::ShiftX { left } else { top };
               s.length(edge, gpui_px(at));
            });
            return Some(drawn);
         },
         MotionKind::Scale => grown(node, at),
         MotionKind::Rotate => turned::draw(node, motion, at),
      };
      match other {
         Some(other) => instead(drawn, other),
         None => Some(drawn),
      }
   }

   /// `drawn`, which is `node`, laid over the box it is pushed in.
   pub(super) fn layered(&self, node: &PageNode, layer: Layer, drawn: RawDiv) -> Option<RawDiv> {
      let mut place = gpui::raw_div()?;
      gpui::style_div(&mut place, |s| {
         s.set(s.at.position, POSITION_ABSOLUTE);
         for (edge, inset) in s.at.inset.into_iter().zip(layer.inset) {
            if let Some(inset) = inset {
               s.length(edge, gpui_px(inset));
            }
         }
      });
      place = gpui::push_div(place, drawn);
      if !layer.floats {
         return Some(place);
      }
      swallow_presses(&mut place);
      let on_event = Arc::clone(self.on_event);
      let key = node.key;
      let action = register_modal_action(ModalAction::PageButton(Arc::new(move || {
         on_event(PageEvent::Escaped(key));
      })));
      listen_mouse_down(&mut place, (action + 1) as *mut u8, &AWAY_VTBL);
      // Drawn after the rest of the page but laid out here, over a box as
      // large as the one it is in.
      let mut around = gpui::raw_div()?;
      gpui::style_div(&mut around, |s| {
         s.set(s.at.position, POSITION_ABSOLUTE);
         s.lengths(&s.at.inset, gpui_px(0.0));
      });
      let priority = over_all().map_or(OVER_PAGE, |over| over.saturating_add(2));
      let mut lifted = crate::deferred::overlay(gpui::div_any(place)?, Some(priority));
      gpui::push_any(&mut around, &mut lifted).then_some(around)
   }

   /// `drawn`, a `child` of `node`, seen only while the pointer is over `node`.
   pub(super) fn under_pointer(
      &self,
      node: &PageNode,
      child: &PageNode,
      mut drawn: RawDiv,
   ) -> Option<RawDiv> {
      if child.extras.layer.is_some() {
         // GPUI lights up a layer over all of `node` without another draw.
         let mut around = gpui::raw_div()?;
         gpui::style_div(&mut around, |s| {
            s.set(s.at.position, POSITION_ABSOLUTE);
            s.lengths(&s.at.inset, gpui_px(0.0));
            s.float(s.at.opacity, 0.0);
         });
         if gpui::hover_style(&mut around, &format!("{}-shown", self.id(child)), |s| {
            s.float(s.at.opacity, 1.0);
         }) {
            return Some(gpui::push_div(around, drawn));
         }
      }
      if !over::is_over(self.page, node.key) {
         gpui::style_div(&mut drawn, |s| s.float(s.at.opacity, 0.0));
      }
      Some(drawn)
   }
}

/// A press beside what floats, before what it lands on hears of it.
///
/// # Safety
/// Called by GPUI with the Rust ABI of a mouse-down listener.
unsafe fn away_press(
   data: *const u8,
   _event: *const c_void,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   _app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase == PHASE_CAPTURE
         && !hovered(hitbox, window)
         && let Some(ModalAction::PageButton(close)) =
            lookup_modal_action((data as u64).wrapping_sub(1))
      {
         super::page_work(move || close());
      }
   });
}

#[cfg(test)]
mod tests {
   use super::text_step;

   #[test]
   fn text_grows_through_a_few_sizes() {
      let mut sizes = (0..=1000u16)
         .map(|at| text_step(17.0 * f32::from(at).mul_add(0.000_25, 1.0)).to_bits())
         .collect::<Vec<_>>();
      sizes.dedup();
      assert_eq!(sizes.len(), 18);
      assert_eq!(sizes[0], 17.0f32.to_bits());
   }
}
