//! `background-image`: a picture of the theme's drawn by GPUI's own image
//! element, or a video by Discord's, added first among a container's children
//! so it lies under them.
//!
//! GPUI fits an image inside its box. `cover::paint` widens it to cover the
//! box, as CSS `background-size: cover` does, and picks the frame of a GIF:
//! GPUI plays one by drawing the window again at every refresh of the screen.

use std::{
   fs,
   io::{
      Cursor,
      Read as _,
   },
   path::Path,
};

use phoenix_themes::elements::{
   Elements,
   Sheet,
   props::{
      Edges,
      Prop,
   },
};

use super::layout::absolute_word;
use crate::{
   gpui::{
      self,
      RawAnyElement,
   },
   icons::ThemeImages,
};

/// The pictures whose files were read.
pub type Images = Vec<Picture>;

#[derive(Clone, PartialEq, Eq)]
pub struct Picture {
   url:   String,
   /// The asset path it is served at, and the ID of the box it fills.
   path:  String,
   /// When each frame of a GIF ends, in milliseconds from its start. Empty
   /// for a still picture.
   ends:  Vec<u64>,
   /// What Discord's player opens a video by.
   video: Option<String>,
}

/// The largest file read.
const LARGEST: u64 = 32 << 20;
/// The most a GIF's frames take decoded. GPUI keeps them all, and again on the
/// GPU once shown.
const MOST_DECODED: u64 = 256 << 20;

#[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
use crate::{
   elements::{
      gray::supported,
      video::{
         element as video,
         plays,
         source,
      },
   },
   redraw::rendering_app as app,
};

#[cfg(not(all(x86_desktop, any(windows, target_os = "linux"))))]
const fn app() -> Option<*mut std::ffi::c_void> {
   None
}

#[cfg(not(all(x86_desktop, any(windows, target_os = "linux"))))]
const fn supported() -> bool {
   false
}

#[cfg(not(all(x86_desktop, any(windows, target_os = "linux"))))]
const fn plays() -> bool {
   false
}

#[cfg(not(all(x86_desktop, any(windows, target_os = "linux"))))]
const fn source(_: &str) -> String {
   String::new()
}

#[cfg(not(all(x86_desktop, any(windows, target_os = "linux"))))]
const fn video(_: &str, _: usize, _: *mut std::ffi::c_void) -> Option<RawAnyElement> {
   None
}

/// Whether `sheet` gives a container a background image.
pub fn wanted(sheet: &Sheet) -> bool {
   sheet.rules.iter().any(|rule| {
      rule
         .props
         .iter()
         .any(|prop| matches!(prop, Prop::BackgroundImage(_)))
   })
}

/// Reads the pictures `elements` name, those inside the folder of theme
/// `file`, and the bytes to serve at their asset paths.
pub fn read(elements: &Elements, file: &str, home: Option<&Path>) -> (Images, ThemeImages) {
   let images = elements.images();
   if images.is_empty() {
      return Default::default();
   }
   if !supported() {
      log::warn!("element rules: {file}: background-image is not drawn on this build");
      return Default::default();
   }
   let picture = |url: &str| {
      let path = super::contained(url, file, home).ok_or("no such file in the themes folder")?;
      if let Some(webm) = video_type(&path) {
         if !plays() {
            return Err("this Discord can't loop a video".to_owned());
         }
         if webm && cfg!(target_os = "linux") {
            return Err("Discord loops no WebM on Linux, only MP4".to_owned());
         }
         let source = source(path.to_str().ok_or("its path is not Unicode")?);
         // Nothing is served at its path, which still tells videos apart.
         return Ok((source.clone().into_bytes(), Vec::new(), Some(source)));
      }
      let size = fs::metadata(&path).map_err(|err| err.to_string())?.len();
      if size > LARGEST {
         return Err(format!("larger than {} MiB", LARGEST >> 20));
      }
      let bytes = fs::read(&path).map_err(|err| err.to_string())?;
      let ends = if bytes.starts_with(b"GIF8") {
         frame_ends(&bytes)?
      } else if known(&bytes) {
         Vec::new()
      } else {
         return Err("not a PNG, JPEG, WebP, GIF, MP4 or WebM file".to_owned());
      };
      Ok((bytes, ends, None))
   };
   images
      .into_iter()
      .filter_map(|url| {
         let (bytes, ends, video) = picture(url)
            .inspect_err(|err| log::warn!("element rules: {file}: background-image {url}: {err}"))
            .ok()?;
         let path = crate::icons::image_path(&bytes);
         let picture = Picture {
            url: url.to_owned(),
            path: path.clone(),
            ends,
            video,
         };
         Some((picture, (path, bytes.into())))
      })
      .unzip()
}

/// When each frame of the GIF in `bytes` ends, empty for one with a single
/// frame. Read with the crate Discord decodes it with, so both count the same
/// frames.
fn frame_ends(bytes: &[u8]) -> Result<Vec<u64>, String> {
   let mut options = gif::DecodeOptions::new();
   options.skip_frame_decoding(true);
   let mut decoder = options
      .read_info(Cursor::new(bytes))
      .map_err(|err| err.to_string())?;
   let frame = u64::from(decoder.width()) * u64::from(decoder.height()) * 4;
   let (mut ends, mut end) = (Vec::new(), 0);
   while let Some(info) = decoder.next_frame_info().map_err(|err| err.to_string())? {
      // As browsers do, a delay under 20 ms plays as 100.
      end += if info.delay < 2 {
         100
      } else {
         u64::from(info.delay) * 10
      };
      ends.push(end);
      if ends.len() as u64 * frame > MOST_DECODED {
         return Err(format!(
            "its frames take over {} MiB decoded: make it smaller or shorter",
            MOST_DECODED >> 20
         ));
      }
   }
   if ends.len() < 2 {
      ends.clear();
   }
   Ok(ends)
}

/// Whether the video at `path` is a `WebM`, else an MP4 or `QuickTime`. `None`
/// for anything else.
fn video_type(path: &Path) -> Option<bool> {
   let mut start = [0; 8];
   fs::File::open(path).ok()?.read_exact(&mut start).ok()?;
   let webm = start.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]);
   (webm || start.ends_with(b"ftyp")).then_some(webm)
}

/// Whether `bytes` are a still picture in a format read.
fn known(bytes: &[u8]) -> bool {
   bytes.starts_with(b"\x89PNG\r\n\x1a\n")
      || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
      || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"))
}

/// What a container's rules say of its background image.
#[derive(Default)]
pub struct Layer {
   url:   Option<String>,
   radii: [u64; 4],
}

impl Layer {
   /// Takes what `props`, of a later rule, set.
   pub fn read(&mut self, props: &[Prop]) {
      for prop in props {
         match prop {
            Prop::BackgroundImage(url) => self.url = Some(url.clone()),
            // GPUI clips to rectangles, so the picture rounds its own corners.
            Prop::Edge(Edges::Radius, corner, len) => {
               if let Some(radius) = absolute_word(*len) {
                  self.radii[usize::from(*corner)] = radius;
               }
            },
            _ => {},
         }
      }
   }

   /// The element, once the picture was read.
   pub fn build(self, images: &Images, window: usize) -> Option<RawAnyElement> {
      let url = self.url?;
      let picture = images.iter().find(|picture| picture.url == url)?;
      // The picture too, as a share of a box Discord gave no height is the
      // picture's own unless it is out of the flow.
      let fill = |s: &gpui::Style| {
         s.set(s.at.position, gpui::POSITION_ABSOLUTE);
         s.lengths(&s.at.inset, gpui::gpui_px(0.0));
      };
      let mut layer = gpui::raw_div()?;
      gpui::style_div(&mut layer, |s| {
         fill(s);
         s.set(s.at.overflow_x, gpui::OVERFLOW_HIDDEN);
         s.set(s.at.overflow_y, gpui::OVERFLOW_HIDDEN);
         if picture.video.is_some() {
            // Until its first frame, else a translucent theme shows the desktop.
            s.solid_background([0.0, 0.0, 0.0, 1.0]);
         }
      });
      if !crate::modal::set_div_id(&mut layer, &picture.path) {
         return None;
      }
      let app = app()?;
      let mut image = if let Some(source) = &picture.video {
         video(source, window, app)?
      } else {
         gpui::with_app(app, || {
            gpui::image_styled(&picture.path, |s| {
               fill(s);
               s.lengths(&s.at.size, gpui::W_FULL);
               for (field, radius) in s.at.corner_radii.into_iter().zip(self.radii) {
                  s.length(field, radius);
               }
            })
         })?
      };
      gpui::push_any(&mut layer, &mut image);
      gpui::div_any(layer)
   }
}

#[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
pub mod cover {
   use std::{
      cell::Cell,
      ffi::c_void,
      sync::{
         OnceLock,
         mpsc::{
            self,
            Sender,
         },
      },
      time::{
         Duration,
         Instant,
      },
   };

   use crate::{
      elements::{
         INTS,
         gray,
         path::Stack,
         sheet,
      },
      gpui::now_ms,
      icons::IMAGES,
      redraw::{
         self,
         Target,
      },
   };

   type Bounds = [f32; 4];

   thread_local! {
      static COVER: Cell<[Bounds; 2]> = const { Cell::new([[0.0; 4]; 2]) };
   }

   /// Widens a background image among the arguments of `paint_image` to cover
   /// its box, and has it paint the frame a GIF is at.
   ///
   /// # Safety
   /// `x` are the arguments of Discord's call of `paint_image`.
   pub unsafe fn paint(stack: Stack<'_>, x: &mut [usize; INTS]) {
      let own = stack.len().checked_sub(1).and_then(|last| stack.name(last));
      let (Some(at), Some(path)) = (
         gray::picture(),
         own.filter(|name| name.starts_with(IMAGES.as_bytes())),
      ) else {
         return;
      };
      // SAFETY: the locator checked that these arguments are read as `Bounds`.
      let [shown, all] = at
         .bounds
         .map(|index| unsafe { (x[index] as *const Bounds).read_unaligned() });
      COVER.with(|cell| {
         cell.set([shown, cover(shown, all)]);
         let first = cell.as_ptr().cast::<Bounds>();
         x[at.bounds[0]] = first.expose_provenance();
         x[at.bounds[1]] = first.wrapping_add(1).expose_provenance();
      });
      let Some(sheet) = sheet(|_| true) else {
         return;
      };
      let picture = sheet
         .images
         .iter()
         .find(|picture| picture.path.as_bytes() == path);
      let Some(ends) = picture
         .map(|picture| &picture.ends)
         .filter(|ends| !ends.is_empty())
      else {
         return;
      };
      let Some(frames) = gray::frames() else {
         return;
      };
      // SAFETY: the picture's live `Arc`, which the call hands over.
      if unsafe { count(x[at.image] as *const u8, frames.at) } != ends.len() {
         return;
      }
      let (frame, left) = frame_at(ends, now_ms());
      x[frames.index] = frame;
      // SAFETY: the window being painted, on its thread.
      unsafe { redraw::capture(Target::Background, x[0] as *mut c_void) };
      redraw_in(left);
   }

   /// `picture` at the size that covers `within`, centered on it.
   fn cover(within: Bounds, picture: Bounds) -> Bounds {
      let [left, top, width, height] = within;
      let [_, _, wide, tall] = picture;
      if wide <= 0.0 || tall <= 0.0 {
         return picture;
      }
      let scale = (width / wide).max(height / tall);
      let (wide, tall) = (wide * scale, tall * scale);
      [
         left + (width - wide) / 2.0,
         top + (height - tall) / 2.0,
         wide,
         tall,
      ]
   }

   /// The frame showing at `now`, and how long it still does.
   fn frame_at(ends: &[u64], now: u64) -> (usize, Duration) {
      let now = now % ends.last().copied().unwrap_or(1).max(1);
      let frame = ends.partition_point(|&end| end <= now);
      let left = ends.get(frame).map_or(0, |end| end - now);
      (frame, Duration::from_millis(left))
   }

   /// How many frames the picture at `image` holds, its `SmallVec` at `at`:
   /// painting one past its last ends Discord.
   ///
   /// # Safety
   /// `image` is a live `Arc<RenderImage>`, and `at` was decoded from it.
   const unsafe fn count(image: *const u8, at: usize) -> usize {
      // SAFETY: the vector's words. The last is its length once its frames are
      // on the heap, and part of its inline frame before.
      let [capacity, _, len] = unsafe { image.add(at).cast::<[usize; 3]>().read_unaligned() };
      if capacity > 1 { len } else { capacity }
   }

   /// Draws the views with a GIF again in `left`, or sooner if one painted
   /// meanwhile is due before. Nothing painted, as while the window is
   /// minimized, asks for nothing.
   fn redraw_in(left: Duration) {
      static WORKER: OnceLock<Sender<Instant>> = OnceLock::new();
      let worker = WORKER.get_or_init(|| {
         let (tx, rx) = mpsc::channel::<Instant>();
         let spawned = std::thread::Builder::new()
            .name("sunbird-background".to_owned())
            .spawn(move || {
               while let Ok(mut due) = rx.recv() {
                  while let Ok(other) =
                     rx.recv_timeout(due.saturating_duration_since(Instant::now()))
                  {
                     due = due.min(other);
                  }
                  redraw::invalidate(&[Target::Background]);
               }
            });
         if let Err(err) = spawned {
            log::warn!("element rules: no thread to play a background GIF: {err}");
         }
         tx
      });
      let _ = worker.send(Instant::now() + left);
   }

   #[cfg(test)]
   mod tests {
      use super::*;

      #[test]
      fn a_picture_covers_its_box_in_its_own_shape() {
         // A 2:1 picture fitted in a square fills its width, then its height.
         let square = [10.0, 20.0, 100.0, 100.0];
         assert_eq!(cover(square, [10.0, 45.0, 100.0, 50.0]), [
            -40.0, 20.0, 200.0, 100.0
         ]);
         assert_eq!(cover(square, [35.0, 20.0, 50.0, 100.0]), [
            10.0, -30.0, 100.0, 200.0
         ]);
         assert_eq!(cover(square, square), square);
      }

      #[test]
      fn a_gif_shows_each_frame_for_its_time_and_starts_over() {
         let at = |now| {
            let (frame, left) = frame_at(&[50, 150, 350], now);
            (frame, left.as_millis())
         };
         assert_eq!([0, 49, 50, 149, 150, 349].map(at), [
            (0, 50),
            (0, 1),
            (1, 100),
            (1, 1),
            (2, 200),
            (2, 1)
         ]);
         assert_eq!(at(350), (0, 50));
         assert_eq!(at(350 * 7 + 60), (1, 90));
      }

      #[test]
      fn frames_are_counted_inline_and_on_the_heap() {
         let held = |words: [usize; 4]| unsafe { count(words.as_ptr().cast(), 8) };
         assert_eq!(held([9, 128, 0x7F00_1000, 120]), 120);
         assert_eq!(held([9, 1, 0x7F00_1000, 120]), 1);
      }
   }
}

#[cfg(test)]
mod tests {
   use super::frame_ends;

   /// A GIF of `side` squared with a frame for each of `delays`.
   fn gif(side: u16, delays: &[u16]) -> Vec<u8> {
      let mut out = Vec::new();
      let mut encoder =
         gif::Encoder::new(&mut out, side, side, &[0, 0, 0, 9, 9, 9]).expect("header");
      for &delay in delays {
         let frame = gif::Frame {
            width: 1,
            height: 1,
            delay,
            buffer: [1_u8].as_slice().into(),
            ..gif::Frame::default()
         };
         encoder.write_frame(&frame).expect("frame");
      }
      drop(encoder);
      out
   }

   #[test]
   fn a_gifs_frames_end_at_the_sum_of_its_delays() {
      assert_eq!(frame_ends(&gif(2, &[5, 0, 20])), Ok(vec![50, 150, 350]));
      assert_eq!(frame_ends(&gif(2, &[5])), Ok(Vec::new()));
      assert!(frame_ends(b"GIF89a").is_err());
   }

   #[test]
   fn a_gif_too_large_decoded_is_refused() {
      // 16 MiB a frame.
      assert_eq!(
         frame_ends(&gif(2048, &[5; 16])).map(|ends| ends.len()),
         Ok(16)
      );
      assert!(frame_ends(&gif(2048, &[5; 17])).is_err());
   }
}
