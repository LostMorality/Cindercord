//! A message's pictures drawn in gray for a plugin's `message-media`
//! decoration, each in color while the pointer is on it. GPUI's `paint_image`
//! takes the flag itself, and the window's ID stack names the message being
//! painted.
//!
//! One a plugin blurs is painted many times over, each a little off its place
//! and fainter than the one before, which leaves the mean of them all: a blur
//! no renderer has to know of.

use std::{
   cell::Cell,
   sync::{
      OnceLock,
      atomic::{
         AtomicUsize,
         Ordering,
      },
   },
};

use phoenix_runtime::Decoration;
use phoenix_sigs::locate::paint::Picture;

use super::path::Stack;

static PICTURE: OnceLock<Picture> = OnceLock::new();
/// Where a `Window` keeps the opacity of what it paints.
static OPACITY: OnceLock<usize> = OnceLock::new();

/// The most times a blurred picture is painted.
const MOST: u16 = 48;

thread_local! {
   /// The pixels the picture being painted is blurred by.
   static BLUR: Cell<u16> = const { Cell::new(0) };
}

#[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   match crate::located::PICTURE.get(ix) {
      Ok(picture) => {
         let _ = PICTURE.set(picture);
      },
      Err(err) => {
         log::warn!("gray pictures: {err}");
         return;
      },
   }
   match crate::located::PICTURE_OPACITY.get(ix) {
      Ok(opacity) => {
         let _ = OPACITY.set(opacity);
      },
      Err(err) => log::warn!("blurred pictures: {err}"),
   }
}

pub fn supported() -> bool {
   PICTURE.get().is_some()
}

/// Whether pictures can be blurred.
pub fn blurs() -> bool {
   supported() && OPACITY.get().is_some()
}

/// Whether pictures may be gray now, which takes the image hook.
pub fn wanted() -> bool {
   supported() && phoenix_runtime::wasm_decorates(Decoration::MessageMedia)
}

/// Sets the flag among the arguments of `paint_image` when the picture is in
/// a message plugins gray and the pointer is not on it, and notes how much they
/// blur it by for [`blurred`].
///
/// # Safety
/// `x` are the arguments of Discord's call of `paint_image`.
pub unsafe fn paint(stack: Stack<'_>, x: &mut [usize; super::PLACES]) {
   let Some(picture) = PICTURE.get() else {
      return;
   };
   // The author's avatar is in a message too, but straight in a container
   // Discord gives no name, `el`, where every picture of the content has one.
   // The message's ID is a number beside a name, so it is one of the words on
   // the stack. No other word is a snowflake some plugin gave.
   BLUR.set(0);
   if stack.names(0).last() == Some(b"el") {
      return;
   }
   let (gray, blur) = crate::accessories::media_look(stack.words());
   if !gray && blur == 0 {
      return;
   }
   // SAFETY: the locator checked that these arguments are read as the four
   // floats of a `Bounds`.
   let bounds = picture
      .bounds
      .map(|index| unsafe { (x[index] as *const [f32; 4]).read_unaligned() });
   let over = phoenix_ui_desktop::pointer_in_window().is_some_and(|(px, py)| {
      bounds.iter().all(|&[left, top, width, height]| {
         (left..left + width).contains(&px) && (top..top + height).contains(&py)
      })
   });
   if !over {
      if gray {
         x[picture.gray] = usize::from(true);
      }
      BLUR.set(blur);
   }
}

/// How often a picture is painted to blur it by `px`, and how far off its
/// place each time: points of a bell curve, spread evenly.
fn spread(px: u16) -> impl ExactSizeIterator<Item = [f32; 2]> {
   /// Turns by the golden angle never line up.
   const TURN: f32 = 2.399_963_2;
   let times = px.saturating_mul(4).clamp(12, MOST);
   (0..times).map(move |at| {
      let share = (f32::from(at) + 0.5) / f32::from(times);
      let far = f32::from(px) * (-2.0 * (1.0 - share).ln()).sqrt();
      let (sin, cos) = (f32::from(at) * TURN).sin_cos();
      [far * cos, far * sin]
   })
}

/// Paints the picture of `call` blurred when [`paint`] said so just before, and
/// whether it did.
///
/// # Safety
/// `call` is Discord's, of the hooked `paint_image`, not passed on yet.
pub(super) unsafe fn blurred(call: &super::Call) -> bool {
   let px = BLUR.take();
   let (Some(picture), Some(&opacity)) = (PICTURE.get(), OPACITY.get()) else {
      return false;
   };
   if px == 0 || call.x[0] == 0 {
      return false;
   }
   let opacity = (call.x[0] + opacity) as *mut f32;
   // SAFETY: the window being painted, at the offset `paint_image` reads its
   // opacity from.
   let own = unsafe { opacity.read_unaligned() };
   if !(0.0..=1.0).contains(&own) {
      return false;
   }
   let [left, top, width, height] =
      // SAFETY: the locator checked that this is read as a `Bounds`.
      unsafe { (call.x[picture.bounds[1]] as *const [f32; 4]).read_unaligned() };
   let places = spread(px);
   let mut last = places.len() - 1;
   for (at, [dx, dy]) in places.enumerate() {
      let mut again = *call;
      // The first is in its place, so nothing shows through the edges.
      let bounds = if at == 0 {
         [left, top, width, height]
      } else {
         [left + dx, top + dy, width, height]
      };
      again.x[picture.bounds[1]] = (&raw const bounds).expose_provenance();
      #[expect(clippy::cast_precision_loss, reason = "at most MOST")]
      let share = own / (at + 1) as f32;
      // SAFETY: the picture's live `Arc`, whose strong count comes first. Each
      // painting gives one count back, and the last one the caller's own. The
      // opacity is as above, and its own again once all are painted.
      let failed = unsafe {
         if at < last {
            AtomicUsize::from_ptr(call.x[picture.image] as *mut usize)
               .fetch_add(1, Ordering::Relaxed);
         }
         opacity.write_unaligned(share);
         let failed = super::paint::HOOKS[super::paint::IMAGE].pass(&again) != 0;
         opacity.write_unaligned(own);
         failed
      };
      if at == last {
         break;
      }
      // One that can't be painted now can't be a moment later: the next is the
      // last, which takes the caller's own count.
      if failed {
         last = at + 1;
      }
   }
   true
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn a_blur_spreads_around_the_middle() {
      for px in [1, 10, 200] {
         let places = spread(px).collect::<Vec<_>>();
         assert!((12..=usize::from(MOST)).contains(&places.len()));
         let count = f32::from(u16::try_from(places.len()).unwrap());
         let mean = |axis: usize| places.iter().map(|at| at[axis]).sum::<f32>() / count;
         let wide = f32::from(px);
         assert!(mean(0).abs() < wide * 0.2 && mean(1).abs() < wide * 0.2);
         // As wide as the bell curve `blur(px)` draws.
         let off = places.iter().map(|at| at[0] * at[0]).sum::<f32>() / count;
         assert!((0.8..1.2).contains(&(off.sqrt() / wide)), "{}", off.sqrt());
      }
   }
}
