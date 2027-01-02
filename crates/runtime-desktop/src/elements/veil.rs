//! `filter: blur() brightness()` on `::text` and `::image`. GPUI has no filter,
//! so a letter is painted many times over, each a little off its place and
//! faint, which leaves about what a blur would.
//!
//! What a filter covers shows while the pointer is on the container it is in.
//! GPUI alone knows that, so the container says it through its opacity: one
//! that is no whole percent, like `0.998`, while the pointer is elsewhere, and
//! a whole one under it.

use std::{
   cell::RefCell,
   collections::HashMap,
   ffi::c_void,
   hash::{
      DefaultHasher,
      Hash as _,
      Hasher as _,
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_themes::wallpaper::WallpaperFilter;

use super::{
   Call,
   gray,
   layout::at_zoom,
   path::Stack,
};

/// `transition: filter .2s ease-in-out`.
const EASE: Duration = Duration::from_millis(200);
/// Letters painted this far apart are of two frames.
const FRAME: Duration = Duration::from_millis(3);
/// How often a letter is painted, and how often in a long text.
const TIMES: u16 = 20;
const FEWER: u16 = 9;
const LONG: u32 = 600;

/// How much is blurred, in pixels, and how bright it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Look {
   blur:   f32,
   bright: f32,
}

impl Look {
   const CLEAR: Self = Self {
      blur:   0.0,
      bright: 1.0,
   };

   fn is_clear(self) -> bool {
      self.blur < 0.25 && (self.bright - 1.0).abs() < 0.01
   }

   fn between(self, to: Self, share: f32) -> Self {
      let mix = |from: f32, to: f32| (to - from).mul_add(share, from);
      Self {
         blur:   mix(self.blur, to.blur),
         bright: mix(self.bright, to.bright),
      }
   }
}

/// One container's filter on its way.
struct Veil {
   from:    Look,
   to:      Look,
   since:   Option<Instant>,
   seen:    Instant,
   /// Letters painted in this frame, and in the one before.
   letters: [u32; 2],
}

impl Veil {
   fn now(&self, now: Instant) -> Look {
      let Some(since) = self.since else {
         return self.to;
      };
      let gone = now.saturating_duration_since(since).as_secs_f32() / EASE.as_secs_f32();
      self.from.between(self.to, ease(gone.min(1.0)))
   }

   fn turn(&mut self, to: Look, now: Instant) -> Look {
      if self.to != to {
         self.from = self.now(now);
         self.to = to;
         self.since = Some(now);
      }
      self.now(now)
   }

   fn moves(&self, now: Instant) -> bool {
      self
         .since
         .is_some_and(|since| now.saturating_duration_since(since) < EASE)
   }
}

thread_local! {
   static VEILS: RefCell<HashMap<u64, Veil>> = RefCell::default();
}

/// CSS's `ease-in-out`, `cubic-bezier(.42, 0, .58, 1)`, at `x`.
fn ease(x: f32) -> f32 {
   let at = |t: f32, a: f32, b: f32| {
      let u = 1.0 - t;
      let near = 3.0 * u * u * t;
      let far = 3.0 * u * t * t;
      (t * t).mul_add(t, near.mul_add(a, far * b))
   };
   let (mut low, mut high) = (0.0f32, 1.0f32);
   for _ in 0..16 {
      let middle = f32::midpoint(low, high);
      if at(middle, 0.42, 0.58) < x {
         low = middle;
      } else {
         high = middle;
      }
   }
   at(f32::midpoint(low, high), 0.0, 1.0)
}

/// Whether the opacity a container paints with says the pointer is on it.
fn pointed(opacity: f32) -> bool {
   let percent = opacity * 100.0;
   (percent - percent.round()).abs() < 0.01
}

/// `color` as `brightness()` makes it.
fn dimmed([hue, saturation, lightness, alpha]: [f32; 4], bright: f32) -> [f32; 4] {
   let wide = |lightness: f32| 1.0 - 2.0f32.mul_add(lightness, -1.0).abs();
   let chroma = wide(lightness) * saturation * bright;
   let lightness = (lightness * bright).clamp(0.0, 1.0);
   let room = wide(lightness);
   let saturation = if room > 0.0 { (chroma / room).min(1.0) } else { 0.0 };
   [hue, saturation, lightness, alpha]
}

/// How much of `filter` what is painted in `stack` has now, and how often its
/// letters are painted. `None` where the window's opacity can't be read.
///
/// # Safety
/// `window` is the live window being painted.
pub(super) unsafe fn look(
   filter: &WallpaperFilter,
   stack: Stack<'_>,
   window: usize,
) -> Option<(Look, u16)> {
   const KEPT: Duration = Duration::from_secs(5);
   const MOST: usize = 256;
   // SAFETY: the caller's window.
   let opacity = unsafe { gray::opacity(window) }?;
   let to = if pointed(opacity) {
      Look::CLEAR
   } else {
      Look {
         blur:   at_zoom(filter.blur),
         bright: filter.brightness,
      }
   };
   let mut hasher = DefaultHasher::new();
   stack.names(0).for_each(|name| name.hash(&mut hasher));
   let key = hasher.finish();
   let now = Instant::now();
   let (look, times, again) = VEILS
      .try_with(|veils| {
         let mut veils = veils.borrow_mut();
         if veils.len() >= MOST && !veils.contains_key(&key) {
            veils.retain(|_, veil| now.saturating_duration_since(veil.seen) < KEPT);
         }
         let veil = veils.entry(key).or_insert_with(|| {
            Veil {
               from:    to,
               to,
               since:   None,
               seen:    now,
               letters: [0; 2],
            }
         });
         let look = veil.turn(to, now);
         let fresh = now.saturating_duration_since(veil.seen) > FRAME || veil.letters[0] == 0;
         if fresh {
            veil.letters = [0, veil.letters[0]];
         }
         veil.seen = now;
         veil.letters[0] = veil.letters[0].saturating_add(1);
         let long = veil.letters.iter().any(|&letters| letters > LONG);
         (look, if long { FEWER } else { TIMES }, fresh && veil.moves(now))
      })
      .ok()?;
   if again {
      let (window, app) = (window as *mut c_void, crate::gpui::known_app());
      // SAFETY: the window being painted, in the view that paints it, and the
      // one live app.
      if !unsafe { crate::modal::request_animation_frame(window, app) } {
         crate::accessories::invalidate_discord_windows();
      }
   }
   Some((look, times))
}

/// Hands the picture being painted its `look`, which [`gray::blurred`] draws.
pub(super) fn picture(look: Look) {
   if !look.is_clear() {
      gray::cover(look.blur, look.bright);
   }
}

/// Paints the letter of `call` in `look`, `times` over, and whether it did.
///
/// # Safety
/// `call` is Discord's, of the hooked `paint_glyph`, not passed on yet, its
/// color at `subject`.
pub(super) unsafe fn letter(call: &Call, subject: usize, look: Look, times: u16) -> bool {
   if look.is_clear() || call.x[subject] == 0 {
      return false;
   }
   // SAFETY: the color `paint_glyph` reads, four floats.
   let color = unsafe { (call.x[subject] as *const [f32; 4]).read_unaligned() };
   let mut color = dimmed(color, look.bright);
   let mut again = *call;
   if look.blur < 0.25 {
      again.x[subject] = (&raw const color).expose_provenance();
      // SAFETY: the caller's call with another color, which it only reads.
      unsafe { super::paint::HOOKS[super::paint::GLYPH].pass(&again) };
      return true;
   }
   let (left, top) = (call.float(0, 1), call.float(1, 1));
   // Where all lie over each other they are nearly as opaque as one.
   let whole = 4.0 / look.blur.mul_add(look.blur, 1.0) + 2.0;
   color[3] *= (whole / f32::from(times)).min(1.0);
   again.x[subject] = (&raw const color).expose_provenance();
   for [dx, dy] in gray::spread_over(look.blur, times) {
      // Whole pixels, so the letter's own picture serves for each.
      again.set_float(0, 1, left + dx.round());
      again.set_float(1, 1, top + dy.round());
      // SAFETY: the caller's call at another place, whose arguments own
      // nothing.
      unsafe { super::paint::HOOKS[super::paint::GLYPH].pass(&again) };
   }
   true
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn a_whole_percent_is_the_pointer() {
      for still in [0.998, 0.998 * 0.5, 0.998 * 0.7] {
         assert!(!pointed(still), "{still}");
      }
      for over in [1.0, 0.5, 0.7, 0.06] {
         assert!(pointed(over), "{over}");
      }
   }

   #[test]
   fn turns_from_where_it_is_and_ends_where_it_goes() {
      let covered = Look {
         blur:   5.0,
         bright: 0.3,
      };
      let start = Instant::now();
      let mut veil = Veil {
         from:    covered,
         to:      covered,
         since:   None,
         seen:    start,
         letters: [0; 2],
      };
      assert_eq!(veil.turn(covered, start), covered);
      assert_eq!(veil.turn(Look::CLEAR, start), covered);
      let half = veil.turn(Look::CLEAR, start + EASE / 2);
      assert!((half.blur - 2.5).abs() < 0.01, "{half:?}");
      // Back again from there.
      assert_eq!(veil.turn(covered, start + EASE / 2), half);
      assert_eq!(veil.turn(covered, start + EASE * 2), covered);
      assert!(!veil.moves(start + EASE * 2));
   }

   #[test]
   fn brightness_scales_the_color_itself() {
      let white = dimmed([0.0, 0.0, 1.0, 1.0], 0.3);
      assert!((white[2] - 0.3).abs() < 1e-6 && white[1] == 0.0);
      // `#ff8080` is `#4d2626` at 30%.
      let [_, saturation, lightness, _] = dimmed([0.0, 1.0, 0.75, 1.0], 0.3);
      assert!((lightness - 0.225).abs() < 1e-3);
      assert!((saturation - 0.333).abs() < 1e-2, "{saturation}");
   }
}
