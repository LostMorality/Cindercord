//! Boxes that open and close in place, as CSS animates `grid-template-rows`
//! from `0fr` to `1fr`: their height, their opacity and a short slide down.

use std::{
   collections::HashMap,
   sync::{
      LazyLock,
      Mutex,
      PoisonError,
   },
};

use phoenix_runtime::{
   PageNode,
   Reveal,
};

use super::{
   Tree,
   W_FULL,
   schedule_next_frame,
};
use crate::gpui::{
   self,
   OVERFLOW_HIDDEN,
   RawDiv,
   gpui_px,
};

/// How far above its place an opening box starts.
const SLIDE: f32 = -4.0;
/// Its opacity is done after this share of the time.
const FADE: f32 = 140.0 / 180.0;

/// A box's last turn, by its page and node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Turn {
   open:  bool,
   since: u64,
}

static TURNS: LazyLock<Mutex<HashMap<(u64, u32), Turn>>> = LazyLock::new(Mutex::default);

/// What a box shows of itself: its share of its height, its opacity, and
/// whether it is still on its way.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Shown {
   height:  f32,
   opacity: f32,
   moves:   bool,
}

/// CSS's `ease`, `cubic-bezier(.25, .1, .25, 1)`, at `x`.
fn ease(x: f32) -> f32 {
   let at = |t: f32, one: f32, two: f32| {
      let left = 1.0 - t;
      let near = 3.0 * left * left * t;
      let far = 3.0 * left * t * t;
      (t * t).mul_add(t, near.mul_add(one, far * two))
   };
   let (mut low, mut high) = (0.0f32, 1.0f32);
   for _ in 0..16 {
      let middle = f32::midpoint(low, high);
      if at(middle, 0.25, 0.25) < x {
         low = middle;
      } else {
         high = middle;
      }
   }
   at(f32::midpoint(low, high), 0.1, 1.0)
}

fn shown(turn: Turn, ms: u32, now: u64) -> Shown {
   let gone = u16::try_from(now.saturating_sub(turn.since)).unwrap_or(u16::MAX);
   let ms = f32::from(u16::try_from(ms.max(1)).unwrap_or(u16::MAX));
   let share = |of: f32| {
      let gone = ease((f32::from(gone) / (ms * of)).min(1.0));
      if turn.open { gone } else { 1.0 - gone }
   };
   Shown {
      height:  share(1.0),
      opacity: share(FADE),
      moves:   f32::from(gone) < ms,
   }
}

/// Forgets how the boxes of wasm page `page` stood.
pub fn forget(page: u64) {
   let page = super::page_outside_modal(page);
   TURNS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .retain(|(of, _), _| *of != page);
}

impl Tree<'_> {
   /// `node`, a box, as open as `reveal` has it by now.
   pub(super) fn revealed(&self, node: &PageNode, reveal: Reveal) -> Option<RawDiv> {
      let now = gpui::now_ms();
      // Asked on every draw, so that it is read again before the box turns.
      let still = crate::still::is();
      let mut turns = TURNS.lock().unwrap_or_else(PoisonError::into_inner);
      let turn = turns.entry((self.page, node.key)).or_insert(Turn {
         open:  false,
         since: 0,
      });
      if turn.open != reveal.open {
         *turn = Turn {
            open:  reveal.open,
            since: if still { 0 } else { now },
         };
      }
      let turn = *turn;
      drop(turns);
      let Shown {
         height,
         opacity,
         moves,
      } = shown(turn, reveal.ms, now);
      if !moves {
         if turn.open {
            return self.build_whole(node);
         }
         let mut closed = gpui::raw_div()?;
         gpui::style_div(&mut closed, |s| s.set(s.at.display, gpui::DISPLAY_NONE));
         return Some(closed);
      }
      schedule_next_frame(self.window, self.app);
      let whole = self.build_whole(node)?;
      let mut slide = gpui::raw_div()?;
      gpui::style_div(&mut slide, |s| {
         s.length(s.at.size[0], W_FULL);
         s.length(s.at.margin[0], gpui_px(SLIDE * (1.0 - height)));
         s.float(s.at.opacity, opacity);
      });
      let mut room = gpui::raw_div()?;
      gpui::style_div(&mut room, |s| {
         let whole = f32::from(u16::try_from(reveal.height).unwrap_or(u16::MAX));
         s.length(s.at.size[0], W_FULL);
         s.length(s.at.size[1], gpui_px(whole * height));
         s.float(s.at.flex_shrink, 0.0);
         s.set(s.at.overflow_x, OVERFLOW_HIDDEN);
         s.set(s.at.overflow_y, OVERFLOW_HIDDEN);
      });
      Some(gpui::push_div(room, gpui::push_div(slide, whole)))
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn a_box_opens_and_closes_over_its_time() {
      let opening = Turn {
         open:  true,
         since: 1000,
      };
      let start = shown(opening, 180, 1000);
      assert!(start.moves && start.height < 0.01 && start.opacity < 0.01);
      let half = shown(opening, 180, 1090);
      assert!(half.moves && (0.7..0.9).contains(&half.height) && half.opacity > half.height);
      let end = shown(opening, 180, 1180);
      assert!(!end.moves && end.height > 0.99);
      let closing = Turn {
         open: false,
         ..opening
      };
      assert!(shown(closing, 180, 1000).height > 0.99);
      assert!(shown(closing, 180, 1180).height < 0.01);
   }

   #[test]
   fn a_box_never_seen_starts_closed() {
      let never = Turn {
         open:  false,
         since: 0,
      };
      let shown = shown(never, 180, 5_000_000);
      assert!(!shown.moves && shown.height < 0.01);
   }
}
