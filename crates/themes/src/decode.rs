//! Wallpaper pictures decoded to pixels.
//!
//! Formats: `PNG`, `JPEG`, `GIF`, `WebP` and
//! `SVG` (animated `GIF` and `WebP` keep every frame with its delay; an `SVG`
//! is drawn once, its text in the system's fonts, without embedded pictures),
//! scaled down to
//! what a window backdrop needs, then put through the theme's
//! `--background-filter`.
//!
//! Pure Rust, so every platform decodes the same way and a broken file can
//! only fail, never take the host down.

use std::io::Cursor;

use crate::{
   images::ImageKind,
   wallpaper::WallpaperFilter,
};

/// The longest side a still picture keeps; larger ones are scaled down.
pub const MAX_SIDE: u32 = 4096;
/// The longest side an animation keeps, since every frame stays in memory.
pub const MAX_ANIMATED_SIDE: u32 = 1280;
/// The most bytes an animation's frames may take together; frames past it are
/// dropped.
pub const MAX_ANIMATION_BYTES: usize = 192 << 20;
/// The most frames an animation keeps.
pub const MAX_FRAMES: usize = 1000;
/// The longest side an `SVG` is drawn at, since it has no pixels of its own.
pub const SVG_SIDE: u32 = 2560;
/// The shortest frame delay, in milliseconds. Browsers treat a `GIF` delay of
/// 0 or 10 ms as 100 ms, and anything up to 10 ms as that.
const MIN_DELAY_MS: u32 = 20;
const BROWSER_DELAY_MS: u32 = 100;

#[derive(Debug, flub::Error)]
pub enum DecodeError {
   #[error("{0:?} pictures can't be drawn as a wallpaper")]
   Unsupported(ImageKind),
   #[error("the picture is damaged: {0}")]
   Corrupt(String),
   #[error("the picture has no pixels")]
   Empty,
}

/// One frame: `width * height` straight (not premultiplied) `RGBA8` pixels.
#[derive(Clone, PartialEq, Eq)]
pub struct Frame {
   pub rgba:     Vec<u8>,
   /// How long it shows, in milliseconds; 0 for a still picture.
   pub delay_ms: u32,
}

/// A decoded picture, every frame the same size.
#[derive(Clone, PartialEq, Eq)]
pub struct Picture {
   pub width:  u32,
   pub height: u32,
   pub frames: Vec<Frame>,
}

impl std::fmt::Debug for Picture {
   fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
      f.debug_struct("Picture")
         .field("width", &self.width)
         .field("height", &self.height)
         .field("frames", &self.frames.len())
         .finish()
   }
}

impl Picture {
   #[must_use]
   pub const fn animated(&self) -> bool {
      self.frames.len() > 1
   }

   /// One loop's length in milliseconds, 0 for a still picture.
   #[must_use]
   pub fn loop_ms(&self) -> u64 {
      if !self.animated() {
         return 0;
      }
      self.frames.iter().map(|frame| u64::from(frame.delay_ms)).sum()
   }

   /// The frame showing `elapsed_ms` after the animation started.
   #[must_use]
   pub fn frame_at(&self, elapsed_ms: u64) -> usize {
      let total = self.loop_ms();
      if total == 0 {
         return 0;
      }
      let mut at = elapsed_ms % total;
      for (index, frame) in self.frames.iter().enumerate() {
         let delay = u64::from(frame.delay_ms);
         if at < delay {
            return index;
         }
         at -= delay;
      }
      self.frames.len() - 1
   }

   /// Milliseconds from `elapsed_ms` until the frame after the one showing.
   #[must_use]
   pub fn until_next(&self, elapsed_ms: u64) -> u64 {
      let total = self.loop_ms();
      if total == 0 {
         return u64::MAX;
      }
      let mut at = elapsed_ms % total;
      for frame in &self.frames {
         let delay = u64::from(frame.delay_ms);
         if at < delay {
            return delay - at;
         }
         at -= delay;
      }
      1
   }
}

/// What the bytes hold, from their signature.
#[must_use]
pub fn kind_of(bytes: &[u8]) -> ImageKind {
   if bytes.starts_with(b"\x89PNG\r\n\x1A\n") {
      ImageKind::Png
   } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
      ImageKind::Jpeg
   } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
      ImageKind::Gif
   } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
      ImageKind::Webp
   } else if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" && matches!(&bytes[8..12], b"avif" | b"avis")
   {
      ImageKind::Avif
   } else if looks_like_svg(bytes) {
      ImageKind::Svg
   } else {
      ImageKind::Other
   }
}

fn looks_like_svg(bytes: &[u8]) -> bool {
   let head = &bytes[..bytes.len().min(512)];
   String::from_utf8_lossy(head).to_ascii_lowercase().contains("<svg")
}

/// Decodes `bytes`, sniffed by signature, into frames no larger than
/// [`MAX_SIDE`] (or [`MAX_ANIMATED_SIDE`] for animations).
pub fn decode(bytes: &[u8]) -> Result<Picture, DecodeError> {
   decode_for(bytes, SVG_SIDE)
}

/// [`decode`], with an SVG drawn `side` pixels long on its longest side.
pub fn decode_for(bytes: &[u8], side: u32) -> Result<Picture, DecodeError> {
   let picture = match kind_of(bytes) {
      ImageKind::Png => decode_png(bytes)?,
      ImageKind::Jpeg => decode_jpeg(bytes)?,
      ImageKind::Gif => decode_gif(bytes)?,
      ImageKind::Webp => decode_webp(bytes)?,
      ImageKind::Svg => decode_svg(bytes, side.clamp(1, SVG_SIDE))?,
      kind => return Err(DecodeError::Unsupported(kind)),
   };
   if picture.width == 0 || picture.height == 0 || picture.frames.is_empty() {
      return Err(DecodeError::Empty);
   }
   Ok(picture)
}

/// Draws an `SVG` with its longest side at [`SVG_SIDE`], whatever size it
/// declares. Text is set in the system's fonts; embedded pictures are left
/// out, and no file a picture names is read.
fn decode_svg(bytes: &[u8], side: u32) -> Result<Picture, DecodeError> {
   use resvg::{
      tiny_skia,
      usvg,
   };
   let mut options = usvg::Options {
      image_href_resolver: usvg::ImageHrefResolver {
         resolve_data:   Box::new(|_, _, _| None),
         resolve_string: Box::new(|_, _| None),
      },
      ..usvg::Options::default()
   };
   if has_text(bytes) {
      options.fontdb = system_fonts();
   }
   let tree = usvg::Tree::from_data(bytes, &options).map_err(corrupt)?;
   let natural = tree.size();
   let (declared_w, declared_h) = (natural.width(), natural.height());
   if !(declared_w.is_finite() && declared_h.is_finite()) || declared_w <= 0.0 || declared_h <= 0.0 {
      return Err(DecodeError::Empty);
   }
   #[expect(clippy::cast_precision_loss, reason = "at most SVG_SIDE, exact in f32")]
   let scale = side as f32 / declared_w.max(declared_h);
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_sign_loss,
      reason = "declared * scale is positive and at most SVG_SIDE"
   )]
   let side_px = |declared: f32| ((declared * scale).round() as u32).clamp(1, side);
   let (width, height) = (side_px(declared_w), side_px(declared_h));
   let mut pixmap = tiny_skia::Pixmap::new(width, height).ok_or(DecodeError::Empty)?;
   resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
   Ok(Picture {
      width,
      height,
      frames: vec![Frame { rgba: straight(&pixmap), delay_ms: 0 }],
   })
}

/// An emoji drawn from the system's emoji font.
#[derive(Debug, Clone, PartialEq)]
pub struct DrawnEmoji {
   /// A square PNG, as wide as the emoji's advance or a little more.
   pub png:      Vec<u8>,
   /// How wide the square is, as a share of the font's size.
   pub width:    f32,
   /// How far under the square's top the text's baseline is, as a share of
   /// the font's size.
   pub baseline: f32,
}

/// The fonts systems draw emojis from, Windows', macOS' and Linux'.
const EMOJI_FONTS: [&str; 5] = [
   "Segoe UI Emoji",
   "Apple Color Emoji",
   "Noto Color Emoji",
   "Twemoji",
   "Twitter Color Emoji",
];

/// Draws `emoji`, one emoji or a joined sequence, `side` pixels wide and high.
pub fn draw_emoji(emoji: &str, side: u32) -> Result<DrawnEmoji, String> {
   use resvg::{
      tiny_skia,
      usvg,
   };

   /// The size the emoji is laid out at, and the canvas and place it is at.
   const SIZE: f32 = 100.0;
   const ORIGIN: f32 = 200.0;

   let markup = |c: char| c.is_ascii_punctuation() && !matches!(c, '#' | '*');
   if emoji.is_empty() || emoji.contains(markup) {
      return Err("not an emoji".to_owned());
   }
   let fonts = system_fonts();
   let family = EMOJI_FONTS
      .into_iter()
      .find(|&name| {
         fonts
            .faces()
            .any(|face| face.families.iter().any(|(family, _)| family == name))
      })
      .ok_or("no emoji font is installed")?;
   let svg = format!(
      "<svg xmlns='http://www.w3.org/2000/svg' width='800' height='400'><text x='{ORIGIN}' \
       y='{ORIGIN}' font-size='{SIZE}' font-family='{family}'>{emoji}</text></svg>"
   );
   let options = usvg::Options {
      fontdb: fonts,
      ..usvg::Options::default()
   };
   let tree = usvg::Tree::from_str(&svg, &options).map_err(|err| err.to_string())?;
   let text = tree
      .root()
      .children()
      .iter()
      .find_map(|node| {
         match node {
            usvg::Node::Text(text) => Some(text),
            _ => None,
         }
      })
      .ok_or("the font has no such emoji")?;
   let advance = text.bounding_box().right() - ORIGIN;
   let ink = text.flattened().abs_layer_bounding_box();
   let width = advance.max(ink.width()).max(ink.height());
   if !width.is_finite() || width <= 0.0 {
      return Err("the font has no such emoji".to_owned());
   }
   let left = ORIGIN + (advance - width) / 2.0;
   let top = (ink.top() + ink.bottom() - width) / 2.0;
   let side = side.clamp(1, SVG_SIDE);
   #[expect(clippy::cast_precision_loss, reason = "at most SVG_SIDE, exact in f32")]
   let scale = side as f32 / width;
   let mut pixmap = tiny_skia::Pixmap::new(side, side).ok_or("no room for the picture")?;
   resvg::render(
      &tree,
      tiny_skia::Transform::from_translate(-left, -top).post_scale(scale, scale),
      &mut pixmap.as_mut(),
   );
   Ok(DrawnEmoji {
      png:      encode_png(side, side, &straight(&pixmap))?,
      width:    width / SIZE,
      baseline: (ORIGIN - top) / SIZE,
   })
}

/// The pixels of `pixmap` with their colors no longer times their alpha.
fn straight(pixmap: &resvg::tiny_skia::Pixmap) -> Vec<u8> {
   pixmap
      .pixels()
      .iter()
      .flat_map(|pixel| {
         let straight = pixel.demultiply();
         [straight.red(), straight.green(), straight.blue(), straight.alpha()]
      })
      .collect()
}

/// Whether an `SVG` has text, the only reason to look at the system's fonts.
fn has_text(bytes: &[u8]) -> bool {
   bytes.windows(5).any(|word| word == b"<text")
}

/// The fonts installed on this computer, listed the first time a picture has
/// text.
fn system_fonts() -> std::sync::Arc<resvg::usvg::fontdb::Database> {
   use std::sync::{
      Arc,
      LazyLock,
   };

   use resvg::usvg::fontdb::Database;

   static FONTS: LazyLock<Arc<Database>> = LazyLock::new(|| {
      let mut fonts = Database::new();
      fonts.load_system_fonts();
      name_general_fonts(&mut fonts);
      Arc::new(fonts)
   });
   Arc::clone(&FONTS)
}

/// Points `sans-serif`, `serif` and `monospace` at installed fonts.
///
/// They start out as Arial, Times New Roman and Courier New, which Linux
/// rarely has, and text whose font isn't found is not drawn at all.
fn name_general_fonts(fonts: &mut resvg::usvg::fontdb::Database) {
   const SANS: &[&str] = &[
      "Arial",
      "Helvetica",
      "Noto Sans",
      "DejaVu Sans",
      "Liberation Sans",
      "Ubuntu",
      "Cantarell",
   ];
   const SERIF: &[&str] = &[
      "Times New Roman",
      "Times",
      "Noto Serif",
      "DejaVu Serif",
      "Liberation Serif",
   ];
   const MONO: &[&str] = &[
      "Courier New",
      "Menlo",
      "Noto Sans Mono",
      "DejaVu Sans Mono",
      "Liberation Mono",
   ];

   let installed = |names: &[&str]| {
      names
         .iter()
         .find(|&&name| {
            fonts
               .faces()
               .any(|face| face.families.iter().any(|(family, _)| family == name))
         })
         .map(|&name| name.to_owned())
   };
   let sans = installed(SANS).or_else(|| any_text_font(fonts));
   let serif = installed(SERIF).or_else(|| sans.clone());
   let mono = installed(MONO).or_else(|| sans.clone());
   if let Some(name) = sans {
      fonts.set_sans_serif_family(name);
   }
   if let Some(name) = serif {
      fonts.set_serif_family(name);
   }
   if let Some(name) = mono {
      fonts.set_monospace_family(name);
   }
}

/// The first installed font family with plain letters.
fn any_text_font(fonts: &resvg::usvg::fontdb::Database) -> Option<String> {
   fonts.faces().find_map(|face| {
      let letters = fonts.with_face_data(face.id, |data, index| {
         ttf_parser::Face::parse(data, index).is_ok_and(|font| font.glyph_index('H').is_some())
      });
      let (name, _) = face.families.first()?;
      (letters == Some(true)).then(|| name.clone())
   })
}

/// How wide `letter` is in the PC's font `family` at `weight`, as a share of
/// the font's size.
///
/// `None` for a font or letter the PC lacks, and until the PC's fonts are read,
/// which the first question starts in the background.
#[must_use]
pub fn advance(family: &str, weight: f32, letter: char) -> Option<f32> {
   use std::{
      collections::HashMap,
      sync::{
         Mutex,
         Once,
         OnceLock,
      },
   };

   use resvg::usvg::fontdb::{
      Family,
      Query,
      Weight,
   };

   type Widths = HashMap<(String, u16, char), Option<f32>>;
   static READY: OnceLock<std::sync::Arc<resvg::usvg::fontdb::Database>> = OnceLock::new();
   static START: Once = Once::new();
   static KNOWN: Mutex<Option<Widths>> = Mutex::new(None);

   START.call_once(|| {
      let read = || drop(READY.set(system_fonts()));
      drop(
         std::thread::Builder::new()
            .name("theme-fonts".to_owned())
            .spawn(read),
      );
   });
   let fonts = READY.get()?;
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_sign_loss,
      reason = "clamped to the range of weights"
   )]
   let weight = weight.clamp(1.0, 1000.0) as u16;
   let mut known = KNOWN.lock().ok()?;
   *known
      .get_or_insert_default()
      .entry((family.to_owned(), weight, letter))
      .or_insert_with(|| {
         let id = fonts.query(&Query {
            families: &[Family::Name(family)],
            weight: Weight(weight),
            ..Query::default()
         })?;
         fonts.with_face_data(id, |data, index| {
            let face = ttf_parser::Face::parse(data, index).ok()?;
            let wide = face.glyph_hor_advance(face.glyph_index(letter)?)?;
            Some(f32::from(wide) / f32::from(face.units_per_em()))
         })?
      })
}

fn corrupt(err: impl std::fmt::Display) -> DecodeError {
   DecodeError::Corrupt(err.to_string())
}

/// The size `(width, height)` scaled down to fit `max` on its longest side.
#[must_use]
pub fn fit(width: u32, height: u32, max: u32) -> (u32, u32) {
   let longest = width.max(height);
   if longest <= max || longest == 0 {
      return (width, height);
   }
   let scale = f64::from(max) / f64::from(longest);
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_sign_loss,
      reason = "side * scale is positive and at most max"
   )]
   let scaled = |side: u32| ((f64::from(side) * scale).round() as u32).max(1);
   (scaled(width), scaled(height))
}

/// `src` (`sw * sh` RGBA) averaged down to `dw * dh`, each output pixel the
/// alpha-weighted mean of the source area it covers.
#[must_use]
pub fn downscale(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u8> {
   if (sw, sh) == (dw, dh) {
      return src.to_vec();
   }
   let (sw, sh, dw, dh) = (sw as usize, sh as usize, dw as usize, dh as usize);
   let mut out = vec![0u8; dw * dh * 4];
   for oy in 0..dh {
      let y0 = oy * sh / dh;
      let y1 = ((oy + 1) * sh / dh).max(y0 + 1).min(sh);
      for ox in 0..dw {
         let x0 = ox * sw / dw;
         let x1 = ((ox + 1) * sw / dw).max(x0 + 1).min(sw);
         let mut sum = [0u64; 4];
         for y in y0..y1 {
            let row = &src[(y * sw + x0) * 4..(y * sw + x1) * 4];
            for px in row.as_chunks::<4>().0 {
               let a = u64::from(px[3]);
               sum[0] += u64::from(px[0]) * a;
               sum[1] += u64::from(px[1]) * a;
               sum[2] += u64::from(px[2]) * a;
               sum[3] += a;
            }
         }
         let count = ((y1 - y0) * (x1 - x0)) as u64;
         let at = (oy * dw + ox) * 4;
         for c in 0..3 {
            if let Some(mean) = (sum[c] + sum[3] / 2).checked_div(sum[3]) {
               out[at + c] = u8::try_from(mean).unwrap_or(u8::MAX);
            }
         }
         out[at + 3] = u8::try_from((sum[3] + count / 2) / count).unwrap_or(u8::MAX);
      }
   }
   out
}

/// Expands `channels`-per-pixel 8-bit samples to RGBA.
fn to_rgba(samples: Vec<u8>, channels: usize) -> Vec<u8> {
   match channels {
      4 => samples,
      3 => {
         samples
            .as_chunks::<3>().0.iter()
            .flat_map(|px| [px[0], px[1], px[2], 255])
            .collect()
      },
      2 => {
         samples
            .as_chunks::<2>().0.iter()
            .flat_map(|px| [px[0], px[0], px[0], px[1]])
            .collect()
      },
      _ => samples.iter().flat_map(|&v| [v, v, v, 255]).collect(),
   }
}

fn still(width: u32, height: u32, rgba: &[u8]) -> Picture {
   let (dw, dh) = fit(width, height, MAX_SIDE);
   Picture {
      width:  dw,
      height: dh,
      frames: vec![Frame {
         rgba:     downscale(rgba, width, height, dw, dh),
         delay_ms: 0,
      }],
   }
}

fn decode_png(bytes: &[u8]) -> Result<Picture, DecodeError> {
   let mut decoder = png::Decoder::new(Cursor::new(bytes));
   decoder.set_transformations(png::Transformations::normalize_to_color8());
   let mut reader = decoder.read_info().map_err(corrupt)?;
   let mut buf = vec![0u8; reader.output_buffer_size()];
   let info = reader.next_frame(&mut buf).map_err(corrupt)?;
   buf.truncate(info.buffer_size());
   let channels = match info.color_type {
      png::ColorType::Rgba => 4,
      png::ColorType::Rgb => 3,
      png::ColorType::GrayscaleAlpha => 2,
      png::ColorType::Grayscale => 1,
      png::ColorType::Indexed => return Err(corrupt("palette left unexpanded")),
   };
   Ok(still(info.width, info.height, &to_rgba(buf, channels)))
}

fn decode_jpeg(bytes: &[u8]) -> Result<Picture, DecodeError> {
   use zune_jpeg::zune_core::{
      colorspace::ColorSpace,
      options::DecoderOptions,
   };
   let options = DecoderOptions::default()
      .jpeg_set_out_colorspace(ColorSpace::RGBA)
      .set_max_width(1 << 15)
      .set_max_height(1 << 15);
   let mut decoder = zune_jpeg::JpegDecoder::new_with_options(bytes, options);
   let pixels = decoder.decode().map_err(|err| corrupt(format!("{err:?}")))?;
   let info = decoder.info().ok_or(DecodeError::Empty)?;
   let (width, height) = (u32::from(info.width), u32::from(info.height));
   let channels = decoder
      .get_output_colorspace()
      .map_or(4, |space| space.num_components());
   if pixels.len() != width as usize * height as usize * channels {
      return Err(corrupt("short pixel data"));
   }
   Ok(still(width, height, &to_rgba(pixels, channels)))
}

/// Gathers animation frames under the size and memory budget.
struct Frames {
   width:  u32,
   height: u32,
   out_w:  u32,
   out_h:  u32,
   done:   Vec<Frame>,
   bytes:  usize,
}

impl Frames {
   fn new(width: u32, height: u32, animated: bool) -> Self {
      let (out_w, out_h) = fit(
         width,
         height,
         if animated {
            MAX_ANIMATED_SIDE
         } else {
            MAX_SIDE
         },
      );
      Self {
         width,
         height,
         out_w,
         out_h,
         done: Vec::new(),
         bytes: 0,
      }
   }

   /// Adds a full-canvas frame, false once the budget is spent.
   fn push(&mut self, canvas: &[u8], delay_ms: u32) -> bool {
      let size = self.out_w as usize * self.out_h as usize * 4;
      if self.done.len() >= MAX_FRAMES
         || (!self.done.is_empty() && self.bytes + size > MAX_ANIMATION_BYTES)
      {
         return false;
      }
      self.bytes += size;
      self.done.push(Frame {
         rgba: downscale(canvas, self.width, self.height, self.out_w, self.out_h),
         delay_ms,
      });
      true
   }

   fn finish(mut self) -> Result<Picture, DecodeError> {
      if self.done.is_empty() {
         return Err(DecodeError::Empty);
      }
      if self.done.len() == 1 {
         self.done[0].delay_ms = 0;
      }
      Ok(Picture {
         width:  self.out_w,
         height: self.out_h,
         frames: self.done,
      })
   }
}

/// A frame delay as browsers show it.
const fn shown_delay(delay_ms: u32) -> u32 {
   if delay_ms <= 10 {
      BROWSER_DELAY_MS
   } else if delay_ms < MIN_DELAY_MS {
      MIN_DELAY_MS
   } else {
      delay_ms
   }
}

fn decode_gif(bytes: &[u8]) -> Result<Picture, DecodeError> {
   let mut options = gif::DecodeOptions::new();
   options.set_color_output(gif::ColorOutput::RGBA);
   let mut decoder = options.read_info(Cursor::new(bytes)).map_err(corrupt)?;
   let (width, height) = (u32::from(decoder.width()), u32::from(decoder.height()));
   if width == 0 || height == 0 {
      return Err(DecodeError::Empty);
   }
   let (w, h) = (width as usize, height as usize);
   let mut canvas = vec![0u8; w * h * 4];
   let mut frames = Frames::new(width, height, true);
   loop {
      let frame = match decoder.read_next_frame() {
         Ok(Some(frame)) => frame,
         Ok(None) => break,
         // A truncated tail keeps the frames before it, as browsers do.
         Err(_) if !frames.done.is_empty() => break,
         Err(err) => return Err(corrupt(err)),
      };
      let saved = (frame.dispose == gif::DisposalMethod::Previous).then(|| canvas.clone());
      let (left, top) = (usize::from(frame.left), usize::from(frame.top));
      let (fw, fh) = (usize::from(frame.width), usize::from(frame.height));
      for y in 0..fh {
         let cy = top + y;
         if cy >= h {
            break;
         }
         for x in 0..fw {
            let cx = left + x;
            if cx >= w {
               break;
            }
            let src = (y * fw + x) * 4;
            let Some(px) = frame.buffer.get(src..src + 4) else {
               break;
            };
            if px[3] != 0 {
               canvas[(cy * w + cx) * 4..(cy * w + cx) * 4 + 4].copy_from_slice(px);
            }
         }
      }
      let delay = shown_delay(u32::from(frame.delay) * 10);
      let dispose = frame.dispose;
      if !frames.push(&canvas, delay) {
         break;
      }
      match dispose {
         gif::DisposalMethod::Background => {
            for y in top..(top + fh).min(h) {
               for x in left..(left + fw).min(w) {
                  canvas[(y * w + x) * 4..(y * w + x) * 4 + 4].fill(0);
               }
            }
         },
         gif::DisposalMethod::Previous => {
            if let Some(saved) = saved {
               canvas = saved;
            }
         },
         gif::DisposalMethod::Any | gif::DisposalMethod::Keep => {},
      }
   }
   frames.finish()
}

fn decode_webp(bytes: &[u8]) -> Result<Picture, DecodeError> {
   let mut decoder = image_webp::WebPDecoder::new(Cursor::new(bytes)).map_err(corrupt)?;
   let (width, height) = decoder.dimensions();
   let channels = if decoder.has_alpha() { 4 } else { 3 };
   let size = decoder.output_buffer_size().ok_or(DecodeError::Empty)?;
   let mut buf = vec![0u8; size];
   if !decoder.is_animated() {
      decoder.read_image(&mut buf).map_err(corrupt)?;
      return Ok(still(width, height, &to_rgba(buf, channels)));
   }
   let mut frames = Frames::new(width, height, true);
   loop {
      match decoder.read_frame(&mut buf) {
         Ok(delay) => {
            let canvas = to_rgba(buf.clone(), channels);
            if !frames.push(&canvas, shown_delay(delay)) {
               break;
            }
         },
         Err(image_webp::DecodingError::NoMoreFrames) => break,
         Err(_) if !frames.done.is_empty() => break,
         Err(err) => return Err(corrupt(err)),
      }
   }
   frames.finish()
}

/// CSS `brightness()` then `saturate()` on straight RGBA pixels.
pub fn adjust(rgba: &mut [u8], brightness: f32, saturate: f32) {
   let identity = (brightness - 1.0).abs() < 1e-4 && (saturate - 1.0).abs() < 1e-4;
   if identity {
      return;
   }
   let s = saturate;
   // The filter-effects `saturate` matrix, rows for R, G and B.
   let m = [
      [0.787f32.mul_add(s, 0.213), 0.715f32.mul_add(-s, 0.715), 0.072f32.mul_add(-s, 0.072)],
      [0.213f32.mul_add(-s, 0.213), 0.285f32.mul_add(s, 0.715), 0.072f32.mul_add(-s, 0.072)],
      [0.213f32.mul_add(-s, 0.213), 0.715f32.mul_add(-s, 0.715), 0.928f32.mul_add(s, 0.072)],
   ];
   for px in rgba.as_chunks_mut::<4>().0 {
      let c = [
         f32::from(px[0]) * brightness,
         f32::from(px[1]) * brightness,
         f32::from(px[2]) * brightness,
      ];
      for (out, row) in px.iter_mut().zip(m) {
         let v = f32::mul_add(row[2], c[2], f32::mul_add(row[1], c[1], row[0] * c[0]));
         #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to 0..=255 just before"
         )]
         let byte = v.round().clamp(0.0, 255.0) as u8;
         *out = byte;
      }
   }
}

/// Box widths whose three passes approximate a Gaussian of `sigma`.
#[expect(
   clippy::cast_possible_truncation,
   clippy::cast_sign_loss,
   clippy::cast_precision_loss,
   reason = "small positive box sizes: ideal >= 1, lower is a few pixels, m is clamped to 0..=3"
)]
fn boxes(sigma: f32) -> [usize; 3] {
   let ideal = (12.0 * sigma * sigma / 3.0 + 1.0).sqrt();
   let mut lower = ideal.floor() as usize;
   if lower.is_multiple_of(2) {
      lower = lower.saturating_sub(1);
   }
   let lower = lower.max(1);
   let upper = lower + 2;
   let lf = lower as f32;
   let m = ((12.0f32.mul_add(-lf, (3.0 * lf).mul_add(-lf, 12.0 * sigma * sigma)) - 9.0) / (-4.0f32).mul_add(lf, -4.0)).round();
   let m = m.clamp(0.0, 3.0) as usize;
   std::array::from_fn(|i| if i < m { lower } else { upper })
}

/// One horizontal box pass of `radius` over premultiplied `RGBA` held as
/// `u32` channels, edges clamped.
fn box_rows(src: &[u32], dst: &mut [u32], w: usize, h: usize, radius: usize) {
   let span = u32::try_from(2 * radius + 1).unwrap_or(u32::MAX);
   for y in 0..h {
      let row = &src[y * w * 4..(y + 1) * w * 4];
      let out = &mut dst[y * w * 4..(y + 1) * w * 4];
      let at = |x: isize, c: usize| row[x.clamp(0, w.cast_signed() - 1).cast_unsigned() * 4 + c];
      for c in 0..4 {
         let mut sum: u32 = (-radius.cast_signed()..=radius.cast_signed()).map(|x| at(x, c)).sum();
         for x in 0..w {
            out[x * 4 + c] = (sum + span / 2) / span;
            let add = x.cast_signed() + radius.cast_signed() + 1;
            let sub = x.cast_signed() - radius.cast_signed();
            sum = sum + at(add, c) - at(sub, c);
         }
      }
   }
}

fn transpose(src: &[u32], w: usize, h: usize) -> Vec<u32> {
   let mut out = vec![0u32; src.len()];
   for y in 0..h {
      for x in 0..w {
         let from = (y * w + x) * 4;
         let to = (x * h + y) * 4;
         out[to..to + 4].copy_from_slice(&src[from..from + 4]);
      }
   }
   out
}

/// Gaussian-like blur of `sigma` pixels on straight `RGBA`, blurred in
/// premultiplied space so transparent edges don't darken.
pub fn blur(rgba: &mut [u8], width: u32, height: u32, sigma: f32) {
   if sigma < 0.5 || width == 0 || height == 0 {
      return;
   }
   let (w, h) = (width as usize, height as usize);
   let mut cur: Vec<u32> = rgba
      .as_chunks::<4>().0.iter()
      .flat_map(|px| {
         let alpha = u32::from(px[3]);
         [
            u32::from(px[0]) * alpha / 255,
            u32::from(px[1]) * alpha / 255,
            u32::from(px[2]) * alpha / 255,
            alpha,
         ]
      })
      .collect();
   let mut tmp = vec![0u32; cur.len()];
   let radii = boxes(sigma).map(|size| (size - 1) / 2);
   for radius in radii {
      box_rows(&cur, &mut tmp, w, h, radius);
      std::mem::swap(&mut cur, &mut tmp);
   }
   let mut cols = transpose(&cur, w, h);
   let mut cols_tmp = vec![0u32; cols.len()];
   for radius in radii {
      box_rows(&cols, &mut cols_tmp, h, w, radius);
      std::mem::swap(&mut cols, &mut cols_tmp);
   }
   let blurred = transpose(&cols, h, w);
   for (px, v) in rgba.as_chunks_mut::<4>().0.iter_mut().zip(blurred.as_chunks::<4>().0) {
      let alpha = v[3].min(255);
      px[3] = u8::try_from(alpha).unwrap_or(u8::MAX);
      for c in 0..3 {
         px[c] = (v[c] * 255)
            .checked_div(alpha)
            .map_or(0, |straight| u8::try_from(straight).unwrap_or(u8::MAX));
      }
   }
}

/// `filter` on every frame of `picture`, its blur radius `blur_px` already in
/// the picture's own pixels.
pub fn apply_filter(picture: &mut Picture, filter: WallpaperFilter, blur_px: f32) {
   let (width, height) = (picture.width, picture.height);
   for frame in &mut picture.frames {
      adjust(&mut frame.rgba, filter.brightness, filter.saturate);
      blur(&mut frame.rgba, width, height, blur_px);
   }
}

/// Straight `RGBA` to premultiplied, in place, for a GPU's "over" blend.
pub fn premultiply(rgba: &mut [u8]) {
   for px in rgba.as_chunks_mut::<4>().0 {
      let alpha = u32::from(px[3]);
      if alpha == 255 {
         continue;
      }
      for c in &mut px[..3] {
         *c = u8::try_from((u32::from(*c) * alpha + 127) / 255).unwrap_or(u8::MAX);
      }
   }
}

/// Straight RGBA rows, top first, as a PNG file.
pub fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
   let mut out = Vec::new();
   {
      let mut encoder = png::Encoder::new(&mut out, width, height);
      encoder.set_color(png::ColorType::Rgba);
      encoder.set_depth(png::BitDepth::Eight);
      encoder.set_compression(png::Compression::Fast);
      let mut writer = encoder.write_header().map_err(|err| err.to_string())?;
      writer.write_image_data(rgba).map_err(|err| err.to_string())?;
   }
   Ok(out)
}

#[cfg(test)]
mod tests {
   use super::*;

   fn png_bytes(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
      let mut out = Vec::new();
      {
         let mut encoder = png::Encoder::new(&mut out, width, height);
         encoder.set_color(png::ColorType::Rgba);
         encoder.set_depth(png::BitDepth::Eight);
         let mut writer = encoder.write_header().unwrap();
         writer.write_image_data(rgba).unwrap();
      }
      out
   }

   fn gif_bytes() -> Vec<u8> {
      let mut out = Vec::new();
      {
         let palette = [255, 0, 0, 0, 0, 255];
         let mut encoder = gif::Encoder::new(&mut out, 4, 2, &palette).unwrap();
         encoder.set_repeat(gif::Repeat::Infinite).unwrap();
         let mut red = gif::Frame::from_indexed_pixels(4, 2, vec![0; 8], None);
         red.delay = 5;
         encoder.write_frame(&red).unwrap();
         // A 2x1 blue patch at (1, 1), drawn over the red canvas.
         let mut blue = gif::Frame::from_indexed_pixels(2, 1, vec![1; 2], None);
         blue.left = 1;
         blue.top = 1;
         blue.delay = 0;
         encoder.write_frame(&blue).unwrap();
      }
      out
   }

   #[test]
   fn sniffs_signatures() {
      assert_eq!(kind_of(b"\x89PNG\r\n\x1A\n...."), ImageKind::Png);
      assert_eq!(kind_of(&[0xFF, 0xD8, 0xFF, 0xE0]), ImageKind::Jpeg);
      assert_eq!(kind_of(b"GIF89a......"), ImageKind::Gif);
      assert_eq!(kind_of(b"RIFF\0\0\0\0WEBPVP8 "), ImageKind::Webp);
      assert_eq!(kind_of(b"<?xml?><svg xmlns='x'/>"), ImageKind::Svg);
      assert_eq!(kind_of(b"hello"), ImageKind::Other);
   }

   #[test]
   fn decodes_png_pixels() {
      let rgba = [255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 255, 0, 10, 20, 30, 255];
      let picture = decode(&png_bytes(2, 2, &rgba)).unwrap();
      assert_eq!((picture.width, picture.height), (2, 2));
      assert!(!picture.animated());
      assert_eq!(picture.frames[0].rgba, rgba);
   }

   #[test]
   fn composes_gif_frames_and_browser_delays() {
      let picture = decode(&gif_bytes()).unwrap();
      assert_eq!((picture.width, picture.height), (4, 2));
      assert_eq!(picture.frames.len(), 2);
      assert_eq!(picture.frames[0].delay_ms, 50);
      // A 0 delay shows for 100 ms, as in browsers.
      assert_eq!(picture.frames[1].delay_ms, BROWSER_DELAY_MS);
      let second = &picture.frames[1].rgba;
      let px = |x: usize, y: usize| &second[(y * 4 + x) * 4..(y * 4 + x) * 4 + 4];
      assert_eq!(px(0, 1), [255, 0, 0, 255]);
      assert_eq!(px(1, 1), [0, 0, 255, 255]);
      assert_eq!(px(2, 1), [0, 0, 255, 255]);
      assert_eq!(px(3, 1), [255, 0, 0, 255]);
      assert_eq!(picture.loop_ms(), 150);
      assert_eq!(picture.frame_at(10), 0);
      assert_eq!(picture.frame_at(60), 1);
      assert_eq!(picture.frame_at(160), 0);
      assert_eq!(picture.until_next(40), 10);
   }

   #[test]
   fn rejects_empty_vectors_and_junk() {
      assert!(decode(b"<svg xmlns='http://www.w3.org/2000/svg' width='0' height='0'/>").is_err());
      assert!(decode(b"<svg broken").is_err());
      assert!(matches!(decode(b"\x89PNG\r\n\x1A\nbroken"), Err(DecodeError::Corrupt(_))));
   }

   #[test]
   fn draws_the_text_of_an_svg() {
      if super::any_text_font(&super::system_fonts()).is_none() {
         return;
      }
      let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="50">
         <text x="10" y="40" font-family="sans-serif" font-size="40" fill="#ff0000">HI</text>
      </svg>"##;
      let picture = decode(svg).unwrap();
      assert!(
         picture.frames[0]
            .rgba
            .as_chunks::<4>()
            .0
            .contains(&[255, 0, 0, 255])
      );
   }

   #[test]
   fn reads_no_file_an_svg_names() {
      let path = std::env::temp_dir().join("phoenix-themes-named.svg");
      std::fs::write(
         &path,
         r##"<svg xmlns="http://www.w3.org/2000/svg" width="9" height="9"><rect width="9" height="9" fill="#f00"/></svg>"##,
      )
      .unwrap();
      let svg = format!(
         r#"<svg xmlns="http://www.w3.org/2000/svg" width="9" height="9"><image href="{}" width="9" height="9"/></svg>"#,
         path.display()
      );
      let picture = decode(svg.as_bytes());
      let _ = std::fs::remove_file(&path);
      assert!(
         picture.unwrap().frames[0]
            .rgba
            .iter()
            .all(|&byte| byte == 0)
      );
   }

   #[test]
   fn draws_svg_at_its_drawing_size() {
      let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10">
         <rect width="10" height="10" fill="#ff0000"/>
         <rect x="10" width="10" height="10" fill="#0000ff" fill-opacity="0.5"/>
      </svg>"##;
      let picture = decode(svg).unwrap();
      assert_eq!((picture.width, picture.height), (SVG_SIDE, SVG_SIDE / 2));
      assert!(!picture.animated());
      let pixel = |x: u32, y: u32| {
         let at = ((y * picture.width + x) * 4) as usize;
         picture.frames[0].rgba[at..at + 4].to_vec()
      };
      assert_eq!(pixel(10, 10), vec![255, 0, 0, 255]);
      let blue = pixel(SVG_SIDE - 10, 10);
      assert_eq!((blue[0], blue[1], blue[2]), (0, 0, 255));
      assert!((126..=129).contains(&blue[3]), "{blue:?}");
   }

   #[test]
   fn fits_longest_side() {
      assert_eq!(fit(8000, 4000, 4096), (4096, 2048));
      assert_eq!(fit(100, 50, 4096), (100, 50));
   }

   #[test]
   fn downscale_averages_by_alpha() {
      let src = [255, 0, 0, 255, 0, 0, 255, 0, 0, 255, 0, 255, 0, 255, 0, 255];
      let out = downscale(&src, 2, 2, 1, 1);
      // The transparent blue pixel adds no colour, only lowers alpha.
      assert_eq!(out, [85, 170, 0, 191]);
   }

   #[test]
   fn saturate_zero_is_grey_and_brightness_scales() {
      let mut px = [255, 0, 0, 255];
      adjust(&mut px, 1.0, 0.0);
      assert_eq!(px[0], px[1]);
      assert_eq!(px[1], px[2]);
      let mut px = [100, 50, 200, 255];
      adjust(&mut px, 0.5, 1.0);
      assert_eq!(px, [50, 25, 100, 255]);
   }

   #[test]
   fn blur_spreads_and_keeps_flat_areas() {
      let (w, h) = (9u32, 9u32);
      let mut flat = vec![77u8; (w * h * 4) as usize];
      for px in flat.as_chunks_mut::<4>().0 {
         px[3] = 255;
      }
      let before = flat.clone();
      blur(&mut flat, w, h, 2.0);
      assert_eq!(flat, before);
      let mut dot = vec![0u8; (w * h * 4) as usize];
      for px in dot.as_chunks_mut::<4>().0 {
         px[3] = 255;
      }
      let center = ((4 * w + 4) * 4) as usize;
      dot[center] = 255;
      blur(&mut dot, w, h, 1.5);
      assert!(dot[center] < 255 && dot[center] > 0);
      assert!(dot[center - 4] > 0, "spreads to its neighbour");
   }

   #[test]
   fn premultiplies() {
      let mut px = [200, 100, 50, 128];
      premultiply(&mut px);
      assert_eq!(px, [100, 50, 25, 128]);
   }

   #[test]
   fn draws_an_emoji_from_the_systems_font() {
      assert!(super::draw_emoji("<b/>", 64).is_err());
      let Ok(drawn) = super::draw_emoji("\u{1F600}", 64) else {
         // Nothing to draw it from here.
         return;
      };
      let picture = decode(&drawn.png).expect("a PNG");
      assert_eq!((picture.width, picture.height), (64, 64));
      let rgba = &picture.frames[0].rgba;
      let colored = rgba
         .as_chunks::<4>()
         .0
         .iter()
         .filter(|pixel| pixel[3] > 200 && pixel[0] > pixel[2].saturating_add(40))
         .count();
      assert!(colored > 500, "{colored} yellow pixels");
      assert!((1.0..1.6).contains(&drawn.width), "{}", drawn.width);
      assert!((0.5..1.4).contains(&drawn.baseline), "{}", drawn.baseline);
      let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
      let family = super::draw_emoji(family, 64).expect("joined");
      assert!(family.width < 1.6, "{} is one emoji", family.width);
   }
}
