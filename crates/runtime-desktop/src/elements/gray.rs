//! A message's pictures drawn in gray for a plugin's `message-media`
//! decoration, each in color while the pointer is on it. GPUI's `paint_image`
//! takes the flag itself, and the window's ID stack names the message being
//! painted.
//!
//! One a plugin blurs is painted many times over, each a little off its place
//! and fainter than the one before, which leaves the mean of them all: a blur
//! no renderer has to know of.

use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::HashMap,
   ffi::c_void,
   sync::{
      OnceLock,
      atomic::{
         AtomicUsize,
         Ordering,
      },
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_runtime::Decoration;
use phoenix_sigs::locate::paint::{
   Frames,
   Picture,
};

use super::{
   INTS,
   path::Stack,
};

static PICTURE: OnceLock<Picture> = OnceLock::new();
/// Where a `Window` keeps the opacity of what it paints.
static OPACITY: OnceLock<usize> = OnceLock::new();
static FRAMES: OnceLock<Frames> = OnceLock::new();

/// The most times a blurred picture is painted.
const MOST: u16 = 48;

/// How long a gray picture takes to its colors under the pointer, and back.
const FADE: Duration = Duration::from_millis(150);

thread_local! {
   /// The pixels the picture being painted is blurred by.
   static BLUR: Cell<u16> = const { Cell::new(0) };
   /// The share of its opacity the blurred picture being painted keeps.
   static DIM: Cell<f32> = const { Cell::new(1.0) };
   /// How much of its colors the gray picture being painted has.
   static COLORS: Cell<f32> = const { Cell::new(0.0) };
   /// The gray pictures on screen by their image and where it is painted, as one
   /// image, like an emoji's, can be there twice.
   static FADES: RefCell<HashMap<(usize, [u32; 2]), Fade>> = RefCell::default();
}

/// A gray picture on its way to its colors, or back.
#[derive(Clone, Copy)]
struct Fade {
   over:  bool,
   /// Its share of color as the pointer came or went, and when that was.
   from:  f32,
   since: Option<Instant>,
   seen:  Instant,
}

impl Fade {
   const fn new(over: bool, now: Instant) -> Self {
      Self {
         over,
         from: 0.0,
         since: None,
         seen: now,
      }
   }

   /// Its share of color at `now`.
   fn share(&self, now: Instant) -> f32 {
      let to = f32::from(u8::from(self.over));
      let Some(since) = self.since else {
         return to;
      };
      let gone = now.saturating_duration_since(since).as_secs_f32() / FADE.as_secs_f32();
      let gone = gone.min(1.0);
      let eased = gone * gone * 2.0f32.mul_add(-gone, 3.0);
      (to - self.from).mul_add(eased, self.from)
   }

   fn point(&mut self, over: bool, now: Instant) -> f32 {
      if self.over != over {
         self.from = self.share(now);
         self.since = Some(now);
         self.over = over;
      }
      self.seen = now;
      self.share(now)
   }
}

/// The share of color of the gray `image` at `place`, with the pointer `over`
/// it or not.
fn colors(image: usize, place: [f32; 2], over: bool) -> f32 {
   const KEPT: Duration = Duration::from_secs(1);
   const PICTURES: usize = 256;
   let now = Instant::now();
   let key = (image, place.map(f32::to_bits));
   FADES
      .try_with(|fades| {
         let mut fades = fades.borrow_mut();
         if fades.len() >= PICTURES && !fades.contains_key(&key) {
            fades.retain(|_, fade| now.saturating_duration_since(fade.seen) < KEPT);
            // Scrolling gives each picture a new place in every frame.
            if fades.len() >= PICTURES {
               fades.clear();
            }
         }
         fades
            .entry(key)
            .or_insert_with(|| Fade::new(over, now))
            .point(over, now)
      })
      .unwrap_or_else(|_| f32::from(u8::from(over)))
}

/// Whether the element names around a picture of `message` say it is one of
/// `only`. Discord names a tile by numbers, among them its attachment or its
/// place in the message.
fn tile<'a>(names: impl Iterator<Item = &'a [u8]>, message: &[u64], only: &[u64]) -> bool {
   const TILES: [&[u8]; 2] = [b"mosaic-hover-", b"media-tile-"];
   names
      .filter_map(|name| TILES.iter().find_map(|tile| name.strip_prefix(*tile)))
      .any(|rest| {
         let numbers = rest
            .split(|&b| b == b'-')
            .filter_map(|part| std::str::from_utf8(part).ok()?.parse::<u64>().ok())
            .filter(|number| !message.contains(number))
            .collect::<Vec<_>>();
         let mut ids = numbers
            .iter()
            .filter(|number| super::layout::SNOWFLAKES.contains(number))
            .peekable();
         if ids.peek().is_some() {
            return ids.any(|id| only.contains(id));
         }
         numbers.last().is_some_and(|place| only.contains(place))
      })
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
   match crate::located::PICTURE_FRAMES.get(ix) {
      Ok(frames) => {
         let _ = FRAMES.set(frames);
      },
      Err(err) => log::warn!("background GIFs: {err}, they stay at their first frame"),
   }
}

/// The arguments of `paint_image`.
pub fn picture() -> Option<&'static Picture> {
   PICTURE.get()
}

/// How `paint_image` picks a frame, where that was found.
pub fn frames() -> Option<&'static Frames> {
   FRAMES.get()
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
pub unsafe fn paint(stack: Stack<'_>, x: &mut [usize; INTS]) {
   let Some(picture) = PICTURE.get() else {
      return;
   };
   // The author's avatar is in a message too, but straight in a container
   // Discord gives no name, `el`, where every picture of the content has one.
   // The message's ID is a number beside a name, so it is one of the words on
   // the stack. No other word is a snowflake some plugin gave.
   BLUR.set(0);
   COLORS.set(0.0);
   if stack.names(0).last() == Some(b"el") {
      return;
   }
   let (gray, blur) = crate::accessories::media_look(stack.words(), |only| {
      let messages = stack
         .words()
         .filter(|word| super::layout::SNOWFLAKES.contains(word) && !only.contains(word))
         .collect::<Vec<_>>();
      tile(stack.names(0), &messages, only)
   });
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
   if gray {
      let share = if OPACITY.get().is_some() {
         let [left, top, ..] = bounds[1];
         colors(x[picture.image], [left, top], over)
      } else {
         f32::from(u8::from(over))
      };
      if share < 1.0 {
         x[picture.gray] = usize::from(true);
      }
      if share > 0.0 && share < 1.0 {
         COLORS.set(share);
         let (window, app) = (x[0] as *mut c_void, crate::gpui::known_app());
         // SAFETY: the window being painted, in the view that paints it, and
         // the one live app.
         if !unsafe { crate::modal::request_animation_frame(window, app) } {
            crate::accessories::invalidate_discord_windows();
         }
      }
   }
   if !over {
      BLUR.set(blur);
   }
}

/// How often a picture is painted to blur it by `px`, and how far off its
/// place each time: points of a bell curve, spread evenly.
fn spread(px: u16) -> impl ExactSizeIterator<Item = [f32; 2]> {
   spread_over(f32::from(px), px.saturating_mul(4).clamp(12, MOST))
}

/// `times` such points for a blur of `px`.
pub(super) fn spread_over(px: f32, times: u16) -> impl ExactSizeIterator<Item = [f32; 2]> {
   /// Turns by the golden angle never line up.
   const TURN: f32 = 2.399_963_2;
   (0..times).map(move |at| {
      let share = (f32::from(at) + 0.5) / f32::from(times);
      let far = px * (-2.0 * (1.0 - share).ln()).sqrt();
      let (sin, cos) = (f32::from(at) * TURN).sin_cos();
      [far * cos, far * sin]
   })
}

/// Blurs the picture being painted by `px` and has it as faint as `bright`,
/// which over Discord's dark chat is about as dark.
#[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
pub(super) fn cover(px: f32, bright: f32) {
   if blurs() {
      #[expect(
         clippy::cast_possible_truncation,
         clippy::cast_sign_loss,
         reason = "a cast out of range saturates"
      )]
      BLUR.set(px.round() as u16);
      DIM.set(bright.clamp(0.0, 1.0));
   }
}

/// The opacity `window` paints with now.
///
/// # Safety
/// `window` is the live window being painted.
#[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
pub(super) unsafe fn opacity(window: usize) -> Option<f32> {
   let at = *OPACITY.get()?;
   // SAFETY: the offset `paint_image` reads the window's opacity from.
   let own = (window != 0).then(|| unsafe { ((window + at) as *const f32).read_unaligned() })?;
   (0.0..=1.0).contains(&own).then_some(own)
}

/// Paints the picture of `call` blurred when [`paint`] said so just before, and
/// whether it did.
///
/// # Safety
/// `call` is Discord's, of the hooked `paint_image`, not passed on yet.
pub(super) unsafe fn blurred(call: &super::Call) -> bool {
   let px = BLUR.take();
   let colors = COLORS.take();
   let dim = DIM.replace(1.0);
   let (Some(picture), Some(&opacity)) = (PICTURE.get(), OPACITY.get()) else {
      return false;
   };
   if (px == 0 && colors <= 0.0 && dim >= 1.0) || call.x[0] == 0 {
      return false;
   }
   let opacity = (call.x[0] + opacity) as *mut f32;
   // SAFETY: the window being painted, at the offset `paint_image` reads its
   // opacity from.
   let own = unsafe { opacity.read_unaligned() };
   if !(0.0..=1.0).contains(&own) {
      return false;
   }
   if px == 0 && dim < 1.0 {
      // SAFETY: as above, and its own again once the picture is painted.
      unsafe {
         opacity.write_unaligned(own * dim);
         super::paint::HOOKS[super::paint::IMAGE].pass(call);
         opacity.write_unaligned(own);
      }
      return true;
   }
   if px == 0 {
      let mut colored = *call;
      colored.x[picture.gray] = usize::from(false);
      // SAFETY: as in the loop below: the first painting gives the added
      // count back, the second the caller's own.
      unsafe {
         AtomicUsize::from_ptr(call.x[picture.image] as *mut usize).fetch_add(1, Ordering::Relaxed);
         super::paint::HOOKS[super::paint::IMAGE].pass(call);
         opacity.write_unaligned(own * colors);
         super::paint::HOOKS[super::paint::IMAGE].pass(&colored);
         opacity.write_unaligned(own);
      }
      return true;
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
      let share = own * dim / (at + 1) as f32;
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
   fn a_tile_is_told_by_its_attachment_or_its_place() {
      const MESSAGE: u64 = 1_583_262_653_936_312_490;
      const FILE: u64 = 1_583_262_653_936_312_999;
      let tell = |name: &str| {
         tile(
            [&b"message-content"[..], name.as_bytes()].into_iter(),
            &[MESSAGE],
            &[FILE, 2],
         )
      };
      assert!(tell(&format!("mosaic-hover-{MESSAGE}-{FILE}")));
      assert!(!tell(&format!("mosaic-hover-{MESSAGE}-1583262653936312111")));
      assert!(tell(&format!("mosaic-hover-{MESSAGE}-2")));
      assert!(!tell(&format!("mosaic-hover-{MESSAGE}-1")));
      assert!(tell("media-tile-2"));
      assert!(!tell("avatar-2"));
   }

   #[test]
   fn colors_come_and_go_over_the_fade() {
      let start = Instant::now();
      let mut fade = Fade::new(false, start);
      assert!(fade.point(false, start) <= 0.0);
      assert!(fade.point(true, start) <= 0.0);
      let half = fade.point(true, start + FADE / 2);
      assert!((half - 0.5).abs() < 0.01);
      // Left halfway, it goes back from there.
      assert!((fade.point(false, start + FADE / 2) - half).abs() < 0.01);
      assert!(fade.point(false, start + FADE * 2) <= 0.0);
      assert!(fade.point(true, start + FADE * 2) <= 0.0);
      assert!(fade.point(true, start + FADE * 4) >= 1.0);
   }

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
