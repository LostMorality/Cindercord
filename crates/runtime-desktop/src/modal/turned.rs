//! Pictures and emojis turned by some degrees, which GPUI can't do: each turn
//! is a picture of its own, drawn once and all kept on screen, with only the
//! one of the moment seen, so none has to load while the others move.

use std::{
   collections::HashMap,
   sync::{
      Arc,
      LazyLock,
      Mutex,
      MutexGuard,
      PoisonError,
      mpsc,
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_runtime::{
   Motion,
   PageKind,
   PageNode,
};
use phoenix_themes::decode;

use super::POSITION_ABSOLUTE;
use crate::{
   gpui::{
      self,
      RawDiv,
      gpui_px,
   },
   icons,
};

/// Degrees between two turns, more where a loop would need more of them than
/// [`MOST`].
const APART: f32 = 2.0;
const MOST: f32 = 40.0;
/// How many pixels a picture is drawn with for each of its own.
const SHARP: u32 = 2;
/// The largest picture that is turned.
const LARGEST: u32 = 128;
/// How many pictures' turns are kept.
const KEPT: usize = 24;
/// How long one is not drawn before another may take its place.
const UNSEEN: Duration = Duration::from_secs(1);

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
   /// The address of a picture, or an emoji.
   source: String,
   emoji:  bool,
   size:   (u32, u32),
   /// The first turn, how far they are apart and how many there are.
   turns:  (u32, u32, u32),
   around: (u32, u32),
}

#[derive(Default)]
struct Turns {
   /// Each a PNG twice as wide and high as the picture, and its path.
   drawn: Vec<(Vec<u8>, String)>,
   /// How wide and high the picture is.
   size:  (f32, f32),
}

struct Kept {
   /// `None` while they are drawn or when they can't be.
   turns: Option<Arc<Mutex<Turns>>>,
   /// When they were last asked for.
   asked: Instant,
}

type Ready = HashMap<Key, Kept>;

static READY: LazyLock<Mutex<Ready>> = LazyLock::new(Mutex::default);

fn lock<T>(held: &Mutex<T>) -> MutexGuard<'_, T> {
   held.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The first turn of `motion`, how far they are apart and how many there are.
fn turns(motion: &Motion) -> (f32, f32, u32) {
   let values = motion.frames.iter().map(|(_, value)| *value);
   let least = values.clone().fold(f32::INFINITY, f32::min);
   let most = values.fold(f32::NEG_INFINITY, f32::max);
   let apart = ((most - least) / MOST).max(APART);
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_sign_loss,
      reason = "between 0 and MOST"
   )]
   let count = ((most - least) / apart).ceil().clamp(0.0, MOST) as u32;
   (least, apart, count + 1)
}

/// `node` turned by `degrees` of `motion`, `None` until that is ready.
pub(super) fn draw(node: &PageNode, motion: &Motion, degrees: f32) -> Option<RawDiv> {
   let (source, emoji, size) = match &node.kind {
      PageKind::Image { url, width, height } => (url, false, (*width, *height)),
      PageKind::Label(label) if label.text.chars().count() <= 16 => {
         (&label.text, true, (label.size, label.size))
      },
      _ => return None,
   };
   if size.0 == 0 || size.1 == 0 || size.0.max(size.1) > LARGEST {
      return None;
   }
   let (first, apart, count) = turns(motion);
   let key = Key {
      source: source.clone(),
      emoji,
      size,
      turns: (first.to_bits(), apart.to_bits(), count),
      around: (motion.around.0.to_bits(), motion.around.1.to_bits()),
   };
   let now = Instant::now();
   let mut ready = lock(&READY);
   let Some(held) = ready.get_mut(&key) else {
      if make_room(&mut ready, now) {
         ready.insert(key.clone(), Kept {
            turns: None,
            asked: now,
         });
         drop(ready);
         prepare(&key);
      }
      return None;
   };
   held.asked = now;
   let kept = Arc::clone(held.turns.as_ref()?);
   drop(ready);
   let mut turns = lock(&kept);
   let (width, height) = turns.size;
   let mut stack = gpui::raw_div()?;
   gpui::style_div(&mut stack, |s| {
      s.length(s.at.size[0], gpui_px(width * 2.0));
      s.length(s.at.size[1], gpui_px(height * 2.0));
      s.float(s.at.flex_shrink, 0.0);
   });
   let now = nearest(degrees, first, apart, count);
   for (at, (png, path)) in turns.drawn.iter_mut().enumerate() {
      if !icons::shows_picture(path) {
         *path = icons::show_picture(png.clone())?;
      }
      let mut image = gpui::image_fitted(path, width * 2.0, height * 2.0, 0.0)?;
      let mut turn = gpui::raw_div()?;
      gpui::style_div(&mut turn, |s| {
         s.set(s.at.position, POSITION_ABSOLUTE);
         s.lengths(&s.at.inset, gpui_px(0.0));
         s.float(s.at.opacity, if at == now { 1.0 } else { 0.0 });
      });
      gpui::push_any(&mut turn, &mut image);
      stack = gpui::push_div(stack, turn);
   }
   drop(turns);
   Some(stack)
}

/// Which of `count` turns from `first` on, `apart` from each other, is nearest
/// to `degrees`.
fn nearest(degrees: f32, first: f32, apart: f32, count: u32) -> usize {
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_sign_loss,
      reason = "clamped to a count that fits"
   )]
   let at = ((degrees - first) / apart).round().clamp(0.0, MOST) as usize;
   at.min(count.saturating_sub(1) as usize)
}

/// Whether `ready` has room for one more, once the one unseen the longest is
/// dropped from a full one. Those on screen stay.
fn make_room(ready: &mut Ready, now: Instant) -> bool {
   if ready.len() < KEPT {
      return true;
   }
   let oldest = ready
      .iter()
      .min_by_key(|(_, kept)| kept.asked)
      .filter(|(_, kept)| now.saturating_duration_since(kept.asked) >= UNSEEN)
      .map(|(key, _)| key.clone());
   oldest.is_some_and(|key| ready.remove(&key).is_some())
}

/// Has the turns of `key` drawn off this thread, one picture after another.
fn prepare(key: &Key) {
   static WORKER: Mutex<Option<mpsc::Sender<Key>>> = Mutex::new(None);
   let mut worker = lock(&WORKER);
   if worker.is_none() {
      *worker = start_worker()
         .inspect_err(|err| log::warn!("turned pictures: no thread for them: {err}"))
         .ok();
   }
   let asked = worker
      .as_ref()
      .is_some_and(|worker| worker.send(key.clone()).is_ok());
   if !asked {
      *worker = None;
      drop(worker);
      lock(&READY).remove(key);
   }
}

fn start_worker() -> std::io::Result<mpsc::Sender<Key>> {
   let (sender, keys) = mpsc::channel::<Key>();
   std::thread::Builder::new()
      .name("sunbird-turned-picture".to_owned())
      .spawn(move || {
         for key in keys {
            // Another took its place, or it was asked for twice.
            if lock(&READY).get(&key).is_none_or(|kept| kept.turns.is_some()) {
               continue;
            }
            let made = std::panic::catch_unwind(|| make(&key)).ok().flatten();
            if made.is_none() {
               // Left as it is, so it is not tried again on every frame.
               log::info!("turned pictures: one could not be drawn");
            }
            if let Some(kept) = lock(&READY).get_mut(&key) {
               kept.turns = made.map(|turns| Arc::new(Mutex::new(turns)));
            }
         }
      })?;
   Ok(sender)
}

fn make(key: &Key) -> Option<Turns> {
   let (mut width, mut height) = (key.size.0 * SHARP, key.size.1 * SHARP);
   let px = |length: u32| f32::from(u16::try_from(length).unwrap_or(u16::MAX));
   let mut size = (px(key.size.0), px(key.size.1));
   let picture = if key.emoji {
      let emoji = decode::draw_emoji(&key.source, width.max(height)).ok()?;
      let across = emoji.width * size.0;
      size = (across, across);
      decode::decode(&emoji.png).ok()?
   } else {
      let bytes = phoenix_runtime::fetch::get(&key.source).ok()?;
      decode::decode_for(&bytes, width.max(height)).ok()?
   };
   if key.emoji {
      (width, height) = (picture.width, picture.height);
   }
   let rgba = &picture.frames.first()?.rgba;
   let small = if (picture.width, picture.height) == (width, height) {
      rgba.clone()
   } else {
      decode::downscale(rgba, picture.width, picture.height, width, height)
   };
   let (first, apart, count) = key.turns;
   let around = (f32::from_bits(key.around.0), f32::from_bits(key.around.1));
   let drawn = (0..count)
      .map(|at| {
         let degrees = px(at).mul_add(f32::from_bits(apart), f32::from_bits(first));
         let turned = turn(&small, (width, height), degrees, around);
         let png = decode::encode_png(width * 2, height * 2, &turned).ok()?;
         let path = icons::show_picture(png.clone())?;
         Some((png, path))
      })
      .collect::<Option<Vec<_>>>()?;
   Some(Turns { drawn, size })
}

/// `rgba`, `width` by `height` straight pixels, turned clockwise around a
/// point given as shares of its size, in the middle of a picture twice as
/// large.
fn turn(
   rgba: &[u8],
   (width, height): (u32, u32),
   degrees: f32,
   around: (f32, f32),
) -> Vec<u8> {
   let px = |length: u32| f32::from(u16::try_from(length).unwrap_or(u16::MAX));
   let (sin, cos) = degrees.to_radians().sin_cos();
   let (wide, high) = (px(width), px(height));
   let pivot = (around.0 * wide, around.1 * high);
   let read = |x: i32, y: i32| -> [f32; 4] {
      let inside = u32::try_from(x).ok().filter(|x| *x < width).zip(u32::try_from(y).ok().filter(|y| *y < height));
      let Some((x, y)) = inside else {
         return [0.0; 4];
      };
      let at = (y as usize * width as usize + x as usize) * 4;
      let Some(pixel) = rgba.get(at..at + 4).and_then(|px| px.first_chunk::<4>()) else {
         return [0.0; 4];
      };
      let [red, green, blue, alpha] = pixel.map(f32::from);
      let share = alpha / 255.0;
      [red * share, green * share, blue * share, alpha]
   };
   let mut out = Vec::with_capacity(width as usize * height as usize * 16);
   for y in 0..height * 2 {
      for x in 0..width * 2 {
         // Where the middle of this pixel was before the turn.
         let from = (
            wide.mul_add(-0.5, px(x) + 0.5) - pivot.0,
            high.mul_add(-0.5, px(y) + 0.5) - pivot.1,
         );
         let at = (
            from.0.mul_add(cos, from.1 * sin) + pivot.0 - 0.5,
            from.1.mul_add(cos, -from.0 * sin) + pivot.1 - 0.5,
         );
         #[expect(clippy::cast_possible_truncation, reason = "a few thousand at most")]
         let (left, top) = (at.0.floor() as i32, at.1.floor() as i32);
         let (right, down) = (at.0 - at.0.floor(), at.1 - at.1.floor());
         let mut sum = [0.0f32; 4];
         for (dx, dy, share) in [
            (0, 0, (1.0 - right) * (1.0 - down)),
            (1, 0, right * (1.0 - down)),
            (0, 1, (1.0 - right) * down),
            (1, 1, right * down),
         ] {
            for (sum, part) in sum.iter_mut().zip(read(left + dx, top + dy)) {
               *sum = part.mul_add(share, *sum);
            }
         }
         let alpha = sum[3] / 255.0;
         let byte = |value: f32| {
            #[expect(
               clippy::cast_possible_truncation,
               clippy::cast_sign_loss,
               reason = "within a byte"
            )]
            let byte = value.round().clamp(0.0, 255.0) as u8;
            byte
         };
         let straight = |part: f32| if alpha > 0.0 { byte(part / alpha) } else { 0 };
         out.extend([straight(sum[0]), straight(sum[1]), straight(sum[2]), byte(sum[3])]);
      }
   }
   out
}

#[cfg(test)]
mod tests {
   use phoenix_runtime::{
      Motion,
      MotionKind,
   };

   use super::{
      Instant,
      KEPT,
      Kept,
      Key,
      Ready,
      UNSEEN,
      make_room,
      nearest,
      turn,
      turns,
   };

   fn ring() -> Motion {
      Motion {
         kind:     MotionKind::Rotate,
         frames:   vec![(0.0, 0.0), (0.1, 16.0), (0.2, -14.0), (1.0, 0.0)],
         ms:       1200,
         delay_ms: 0,
         around:   (0.5, 0.15),
      }
   }

   #[test]
   fn only_a_picture_off_screen_makes_room() {
      let start = Instant::now();
      let key = |at: usize| {
         Key {
            source: at.to_string(),
            emoji:  false,
            size:   (1, 1),
            turns:  (0, 0, 0),
            around: (0, 0),
         }
      };
      let mut ready = Ready::new();
      for at in 0..KEPT {
         assert!(make_room(&mut ready, start));
         ready.insert(key(at), Kept {
            turns: None,
            asked: start,
         });
      }
      assert!(!make_room(&mut ready, start), "all are on screen");
      let later = start + UNSEEN;
      for (of, kept) in &mut ready {
         if *of != key(3) {
            kept.asked = later;
         }
      }
      assert!(make_room(&mut ready, later));
      assert!(ready.len() == KEPT - 1 && !ready.contains_key(&key(3)));
   }

   #[test]
   fn turns_cover_the_loop() {
      let (first, apart, count) = turns(&ring());
      assert_eq!((first.to_bits(), apart.to_bits(), count), ((-14.0f32).to_bits(), 2.0f32.to_bits(), 16));
      assert_eq!(nearest(-14.0, first, apart, count), 0);
      assert_eq!(nearest(16.0, first, apart, count), 15);
      assert_eq!(nearest(0.4, first, apart, count), 7);
      assert_eq!(nearest(90.0, first, apart, count), 15);
   }

   /// The place of the one solid pixel in a `side` wide picture.
   fn solid(rgba: &[u8], side: usize) -> Vec<(usize, usize)> {
      rgba
         .as_chunks::<4>()
         .0
         .iter()
         .enumerate()
         .filter(|(_, px)| px[3] > 200)
         .map(|(at, _)| (at % side, at / side))
         .collect()
   }

   #[test]
   fn a_turn_goes_clockwise_around_its_point() {
      // Red at the top left of 4 by 4, clear elsewhere.
      let mut rgba = vec![0; 64];
      rgba[..4].copy_from_slice(&[255, 0, 0, 255]);
      let middle = (0.5, 0.5);
      assert_eq!(solid(&turn(&rgba, (4, 4), 0.0, middle), 8), [(2, 2)]);
      assert_eq!(solid(&turn(&rgba, (4, 4), 90.0, middle), 8), [(5, 2)]);
      assert_eq!(solid(&turn(&rgba, (4, 4), 180.0, middle), 8), [(5, 5)]);
      let turned = turn(&rgba, (4, 4), 90.0, middle);
      let at = (2 * 8 + 5) * 4;
      assert_eq!(turned[at..at + 4], [255, 0, 0, 255]);
   }
}
