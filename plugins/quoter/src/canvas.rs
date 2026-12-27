use std::{
   borrow::Cow,
   io::Cursor,
};

pub type Rgb = [u8; 3];

/// A decoded picture, four bytes a pixel.
pub struct Picture {
   width:  u32,
   height: u32,
   rgba:   Vec<u8>,
}

/// Discord never serves a picture near this large here.
const LARGEST_SIDE: u32 = 4096;

impl Picture {
   pub fn decode(bytes: &[u8]) -> Result<Self, String> {
      let mut decoder = png::Decoder::new(Cursor::new(bytes));
      decoder.set_transformations(
         png::Transformations::EXPAND
            | png::Transformations::STRIP_16
            | png::Transformations::ALPHA,
      );
      let mut reader = decoder.read_info().map_err(|err| err.to_string())?;
      let (width, height) = reader.info().size();
      if width > LARGEST_SIDE || height > LARGEST_SIDE {
         return Err(format!("{width}x{height} is too large"));
      }
      let size = reader
         .output_buffer_size()
         .ok_or("the picture is too large")?;
      let mut data = vec![0; size];
      let info = reader
         .next_frame(&mut data)
         .map_err(|err| err.to_string())?;
      data.truncate(info.buffer_size());
      let rgba = match info.color_type {
         png::ColorType::Rgba => data,
         png::ColorType::GrayscaleAlpha => {
            let (pairs, _) = data.as_chunks::<2>();
            pairs
               .iter()
               .flat_map(|&[gray, alpha]| [gray, gray, gray, alpha])
               .collect()
         },
         other => return Err(format!("unexpected pixels: {other:?}")),
      };
      Ok(Self {
         width,
         height,
         rgba,
      })
   }

   /// The pixel at `x`, `y` with its color times its alpha, the edge's beyond
   /// it.
   fn pixel(&self, x: i64, y: i64) -> [f32; 4] {
      let x = x.clamp(0, i64::from(self.width) - 1) as usize;
      let y = y.clamp(0, i64::from(self.height) - 1) as usize;
      let at = (y * self.width as usize + x) * 4;
      let [r, g, b, a] = [0, 1, 2, 3].map(|part| f32::from(self.rgba[at + part]) / 255.0);
      [r * a, g * a, b * a, a]
   }

   /// The color between pixels at `x`, `y`.
   fn sample(&self, x: f32, y: f32) -> [f32; 4] {
      let (x, y) = (x - 0.5, y - 0.5);
      let (left, top) = (x.floor(), y.floor());
      let (dx, dy) = (x - left, y - top);
      let (left, top) = (left as i64, top as i64);
      let mut mixed = [0.0; 4];
      for (px, py, share) in [
         (left, top, (1.0 - dx) * (1.0 - dy)),
         (left + 1, top, dx * (1.0 - dy)),
         (left, top + 1, (1.0 - dx) * dy),
         (left + 1, top + 1, dx * dy),
      ] {
         for (sum, part) in mixed.iter_mut().zip(self.pixel(px, py)) {
            *sum += part * share;
         }
      }
      mixed
   }
}

pub struct Canvas {
   width:  u32,
   height: u32,
   rgb:    Vec<u8>,
}

impl Canvas {
   /// A black one.
   pub fn new(width: u32, height: u32) -> Self {
      Self {
         width,
         height,
         rgb: vec![0; width as usize * height as usize * 3],
      }
   }

   fn at(&mut self, x: i32, y: i32) -> Option<&mut [u8; 3]> {
      let (x, y) = (u32::try_from(x).ok()?, u32::try_from(y).ok()?);
      if x >= self.width || y >= self.height {
         return None;
      }
      let at = (y as usize * self.width as usize + x as usize) * 3;
      self.rgb.get_mut(at..at + 3)?.try_into().ok()
   }

   /// Covers `share` of the pixel at `x`, `y` with `color`.
   pub fn blend(&mut self, x: i32, y: i32, color: Rgb, share: f32) {
      let share = share.clamp(0.0, 1.0);
      if share > 0.0
         && let Some(pixel) = self.at(x, y)
      {
         for (old, new) in pixel.iter_mut().zip(color) {
            *old = (f32::from(*old) * (1.0 - share) + f32::from(new) * share).round() as u8;
         }
      }
   }

   /// Draws `picture` as a square with its corner at `x`, `y`.
   pub fn draw(&mut self, picture: &Picture, x: f32, y: f32, side: f32) {
      let (across, down) = (picture.width as f32 / side, picture.height as f32 / side);
      // Shrinking takes several samples a pixel, or fine lines go missing.
      let steps = (across.max(down).ceil() as i32).clamp(1, 8);
      let part = 1.0 / (steps * steps) as f32;
      for py in y.floor() as i32..(y + side).ceil() as i32 {
         for px in x.floor() as i32..(x + side).ceil() as i32 {
            let Some(pixel) = self.at(px, py) else {
               continue;
            };
            let mut mixed = [0.0; 4];
            for step in 0..steps * steps {
               let inside = |at: i32, step: i32, from: f32| {
                  at as f32 + (step as f32 + 0.5) / steps as f32 - from
               };
               let (dx, dy) = (inside(px, step % steps, x), inside(py, step / steps, y));
               if (0.0..side).contains(&dx) && (0.0..side).contains(&dy) {
                  let color = picture.sample(dx * across, dy * down);
                  for (sum, color) in mixed.iter_mut().zip(color) {
                     *sum += color * part;
                  }
               }
            }
            let [r, g, b, alpha] = mixed;
            for (old, new) in pixel.iter_mut().zip([r, g, b]) {
               *old = (f32::from(*old) * (1.0 - alpha) + new * 255.0).round() as u8;
            }
         }
      }
   }

   /// Takes the color out and keeps the brightness, as a canvas does when it
   /// blends the saturation of white.
   pub fn grayscale(&mut self) {
      for pixel in self.rgb.as_chunks_mut::<3>().0 {
         let [r, g, b] = pixel.map(f32::from);
         *pixel = [(0.3 * r + 0.59 * g + 0.11 * b).round() as u8; 3];
      }
   }

   /// Fades to black from the column `from` to the column `to`.
   pub fn fade(&mut self, from: u32, to: u32) {
      for y in 0..self.height as i32 {
         for x in from..to {
            let share = (x - from) as f32 + 0.5;
            self.blend(x as i32, y, [0; 3], share / (to - from) as f32);
         }
      }
   }

   pub fn png(&self) -> Result<Vec<u8>, String> {
      let mut bytes = Vec::new();
      let mut encoder = png::Encoder::new(&mut bytes, self.width, self.height);
      encoder.set_color(png::ColorType::Rgb);
      encoder.set_depth(png::BitDepth::Eight);
      let mut writer = encoder.write_header().map_err(|err| err.to_string())?;
      writer
         .write_image_data(&self.rgb)
         .and_then(|()| writer.finish())
         .map_err(|err| err.to_string())?;
      Ok(bytes)
   }

   /// A PNG with its corners cut round, `radius` pixels wide.
   pub fn rounded(&self, radius: f32) -> Result<Vec<u8>, String> {
      let (width, height) = (self.width as f32, self.height as f32);
      let mut pixels = Vec::with_capacity(self.rgb.len() / 3 * 4);
      for (index, pixel) in self.rgb.as_chunks::<3>().0.iter().enumerate() {
         let x = (index % self.width as usize) as f32 + 0.5;
         let y = (index / self.width as usize) as f32 + 0.5;
         let across = (radius - x).max(x - (width - radius)).max(0.0);
         let down = (radius - y).max(y - (height - radius)).max(0.0);
         let share = (radius + 0.5 - across.hypot(down)).clamp(0.0, 1.0);
         pixels.extend_from_slice(pixel);
         pixels.push((share * 255.0).round() as u8);
      }
      let mut bytes = Vec::new();
      let mut encoder = png::Encoder::new(&mut bytes, self.width, self.height);
      encoder.set_color(png::ColorType::Rgba);
      encoder.set_depth(png::BitDepth::Eight);
      let mut writer = encoder.write_header().map_err(|err| err.to_string())?;
      writer
         .write_image_data(&pixels)
         .and_then(|()| writer.finish())
         .map_err(|err| err.to_string())?;
      Ok(bytes)
   }

   /// Leaves the at most 256 colors a GIF of it has.
   pub fn reduce(&mut self) {
      let (palette, indexes) = quantize(self.rgb.as_chunks::<3>().0);
      for (pixel, at) in self.rgb.as_chunks_mut::<3>().0.iter_mut().zip(indexes) {
         *pixel = palette[usize::from(at)];
      }
   }

   /// A GIF of one frame in at most 256 colors.
   pub fn gif(&self) -> Result<Vec<u8>, String> {
      let (palette, indexes) = quantize(self.rgb.as_chunks::<3>().0);
      let side = |side: u32| u16::try_from(side).map_err(|err| err.to_string());
      let (width, height) = (side(self.width)?, side(self.height)?);
      let mut bytes = Vec::new();
      let mut encoder = gif::Encoder::new(&mut bytes, width, height, palette.as_flattened())
         .map_err(|err| err.to_string())?;
      encoder
         .write_frame(&gif::Frame {
            width,
            height,
            buffer: Cow::Owned(indexes),
            ..gif::Frame::default()
         })
         .map_err(|err| err.to_string())?;
      drop(encoder);
      Ok(bytes)
   }
}

/// Bits of each channel that tell colors apart.
const DEPTH: usize = 5;
const COLORS: usize = 256;

/// Colors that look alike, and how many pixels have them.
#[derive(Clone, Copy, Default)]
struct Shade {
   key:   usize,
   sum:   [u64; 3],
   count: u64,
}

impl Shade {
   fn channel(&self, channel: usize) -> u64 {
      self.sum[channel] / self.count.max(1)
   }
}

const fn key([r, g, b]: Rgb) -> usize {
   const DROP: usize = 8 - DEPTH;
   ((r as usize >> DROP) << (2 * DEPTH)) | ((g as usize >> DROP) << DEPTH) | (b as usize >> DROP)
}

/// How much splitting `shades` would help, and along which channel.
fn spread(shades: &[Shade]) -> (u64, usize) {
   let range = |channel: usize| {
      let values = || shades.iter().map(|shade| shade.channel(channel));
      values().max().unwrap_or_default() - values().min().unwrap_or_default()
   };
   let (width, channel) = (0..3)
      .map(|channel| (range(channel), channel))
      .max()
      .unwrap_or_default();
   let count = shades.iter().map(|shade| shade.count).sum::<u64>();
   (width * width * count.isqrt(), channel)
}

/// A palette for `pixels` by median cut, and each pixel's place in it.
fn quantize(pixels: &[Rgb]) -> (Vec<Rgb>, Vec<u8>) {
   let mut exact = Vec::<Rgb>::new();
   for pixel in pixels {
      if exact.last() == Some(pixel) {
         continue;
      }
      if let Err(at) = exact.binary_search(pixel) {
         if exact.len() == COLORS {
            exact.clear();
            break;
         }
         exact.insert(at, *pixel);
      }
   }
   if !exact.is_empty() {
      let indexes = pixels
         .iter()
         .map(|pixel| exact.binary_search(pixel).map_or(0, |at| at as u8))
         .collect();
      return (exact, indexes);
   }

   let mut shades = vec![Shade::default(); 1 << (3 * DEPTH)];
   for &pixel in pixels {
      let key = key(pixel);
      let shade = &mut shades[key];
      shade.key = key;
      shade.count += 1;
      for (sum, part) in shade.sum.iter_mut().zip(pixel) {
         *sum += u64::from(part);
      }
   }
   shades.retain(|shade| shade.count > 0);

   let first = spread(&shades);
   let mut boxes = vec![(shades, first)];
   while boxes.len() < COLORS {
      let widest = (0..boxes.len()).max_by_key(|&at| boxes[at].1.0);
      let Some(at) = widest.filter(|&at| boxes[at].1.0 > 0) else {
         break;
      };
      let (mut low, (_, channel)) = boxes.swap_remove(at);
      low.sort_unstable_by_key(|shade| shade.channel(channel));
      let half = low.iter().map(|shade| shade.count).sum::<u64>() / 2;
      let mut seen = 0;
      let split = low
         .iter()
         .position(|shade| {
            seen += shade.count;
            seen > half
         })
         .unwrap_or_default()
         .clamp(1, low.len() - 1);
      let high = low.split_off(split);
      for half in [low, high] {
         let spread = spread(&half);
         boxes.push((half, spread));
      }
   }

   let mut places = vec![0u8; 1 << (3 * DEPTH)];
   let mut palette = Vec::with_capacity(boxes.len());
   for (at, (shades, _)) in boxes.iter().enumerate() {
      let count = shades.iter().map(|shade| shade.count).sum::<u64>().max(1);
      palette.push([0, 1, 2].map(|channel| {
         (shades.iter().map(|shade| shade.sum[channel]).sum::<u64>() / count) as u8
      }));
      for shade in shades {
         places[shade.key] = at as u8;
      }
   }
   (
      palette,
      pixels.iter().map(|&pixel| places[key(pixel)]).collect(),
   )
}
