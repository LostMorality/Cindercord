//! The headpet GIF: the picture squeezed under each frame of the hand.

use std::{
   borrow::Cow,
   io::Cursor,
};

use gif::{
   DisposalMethod,
   Encoder,
   Frame,
   Repeat,
};
use image::{
   DynamicImage,
   ImageDecoder,
   ImageReader,
   RgbaImage,
};

use crate::sunbird::plugin::host::sleep;

pub const FRAMES: usize = 10;
/// The colours the GIF takes, the last index being its transparency.
const COLORS: usize = 255;
const CLEAR: u8 = 255;
const PALETTE_SIZE: usize = 120;
/// The host stops a plugin that works for seconds without a pause: reading more
/// than this at once takes too long, and other work pauses this often.
const MOST_PIXELS: u64 = 30_000_000;
const PAUSE_PIXELS: usize = 4_000_000;
const PAUSE_BINS: usize = 20_000_000;

/// Red, green, blue and alpha up to 255, the colours multiplied by the alpha.
type Pixel = [f32; 4];

#[derive(Clone)]
pub struct Picture {
   width:  usize,
   height: usize,
   pixels: Vec<Pixel>,
}

/// Where a picture is drawn, in pixels.
#[derive(Clone, Copy)]
struct Area {
   x:      f32,
   y:      f32,
   width:  f32,
   height: f32,
}

/// Reads a PNG, JPEG, GIF, WebP or BMP the way up it says it is, none past
/// [`MOST_PIXELS`].
pub fn decode(bytes: &[u8]) -> Option<RgbaImage> {
   let mut decoder = ImageReader::new(Cursor::new(bytes))
      .with_guessed_format()
      .ok()?
      .into_decoder()
      .ok()?;
   let (width, height) = decoder.dimensions();
   if u64::from(width) * u64::from(height) > MOST_PIXELS {
      return None;
   }
   let turned = decoder.orientation().ok();
   let mut image = DynamicImage::from_decoder(decoder).ok()?;
   if let Some(turned) = turned {
      image.apply_orientation(turned);
   }
   Some(image.into_rgba8())
}

impl Picture {
   /// `image`, made smaller where it is over `width` by `height` pixels.
   pub async fn of(image: &RgbaImage, width: usize, height: usize) -> Option<Self> {
      let (from_width, from_height) = (image.width() as usize, image.height() as usize);
      if from_width == 0 || from_height == 0 {
         return None;
      }
      let (width, height) = (from_width.min(width.max(1)), from_height.min(height.max(1)));
      let across = shares(from_width, width);
      let down = shares(from_height, height);
      let mut pixels = vec![[0.0; 4]; width * height];
      if from_width * from_height > PAUSE_PIXELS {
         sleep(1).await;
      }
      let mut line = vec![[0.0; 4]; width];
      let mut rows = image.rows();
      let mut row = 0;
      for (y, share) in down.iter().enumerate() {
         for &(at, weight) in share {
            while row <= at {
               let source = rows.next()?.map(|pixel| pixel.0).collect::<Vec<_>>();
               for (out, share) in line.iter_mut().zip(&across) {
                  *out = [0.0; 4];
                  for &(at, weight) in share {
                     let [red, green, blue, alpha] = source[at].map(f32::from);
                     let shown = alpha / 255.0 * weight;
                     add(
                        out,
                        [red * shown, green * shown, blue * shown, alpha * weight],
                        1.0,
                     );
                  }
               }
               row += 1;
               if row % (PAUSE_PIXELS / from_width).max(1) == 0 {
                  sleep(1).await;
               }
            }
            for (out, pixel) in pixels[y * width..].iter_mut().zip(&line) {
               add(out, *pixel, weight);
            }
         }
      }
      Some(Self {
         width,
         height,
         pixels,
      })
   }

   /// The picture's columns and rows under each of `size` pixels when it is
   /// drawn over `area`.
   fn over(&self, area: Area, size: usize) -> Drawing<'_> {
      Drawing {
         picture: self,
         across:  spots(area.x, area.width, self.width, size),
         down:    spots(area.y, area.height, self.height, size),
      }
   }
}

/// Two neighboring columns or rows and how far a pixel is from the first to
/// the second, none for one outside the picture.
type Spot = Option<(usize, usize, f32)>;

/// A picture where it is drawn.
struct Drawing<'a> {
   picture: &'a Picture,
   across:  Vec<Spot>,
   down:    Vec<Spot>,
}

impl Drawing<'_> {
   /// The colour of pixel `x`, `y`, clear outside the picture.
   fn at(&self, x: usize, y: usize) -> Pixel {
      let mut out = [0.0; 4];
      let (Some((left, right, along)), Some((top, bottom, below))) = (self.across[x], self.down[y])
      else {
         return out;
      };
      for (row, share) in [(top, 1.0 - below), (bottom, below)] {
         let row = &self.picture.pixels[row * self.picture.width..];
         add(&mut out, row[left], share * (1.0 - along));
         add(&mut out, row[right], share * along);
      }
      out
   }
}

/// The [`Spot`] under the middle of each of `size` pixels, for `count` columns
/// or rows drawn from `start` over `length`.
fn spots(start: f32, length: f32, count: usize, size: usize) -> Vec<Spot> {
   (0..size)
      .map(|at| {
         let at = (at as f32 + 0.5 - start) / length;
         (0.0..1.0).contains(&at).then(|| between(at, count))
      })
      .collect()
}

fn add(out: &mut Pixel, pixel: Pixel, weight: f32) {
   for (out, part) in out.iter_mut().zip(pixel) {
      *out += part * weight;
   }
}

/// Which of `from` pixels each of `to` pixels covers, and how much of it they
/// make up. A pixel two of them share is listed for both, and only the last
/// pixel of one can be the first of the next.
fn shares(from: usize, to: usize) -> Vec<Vec<(usize, f32)>> {
   let scale = from as f64 / to as f64;
   (0..to)
      .map(|at| {
         let (start, end) = (at as f64 * scale, (at + 1) as f64 * scale);
         (start as usize..from)
            .take_while(|&pixel| (pixel as f64) < end)
            .filter_map(|pixel| {
               let covered = end.min((pixel + 1) as f64) - start.max(pixel as f64);
               (covered > 1.0e-6).then_some((pixel, (covered / scale) as f32))
            })
            .collect()
      })
      .collect()
}

/// The two pixels of `size` around `at`, from 0 to 1, and how far it is from
/// the first to the second.
fn between(at: f32, size: usize) -> (usize, usize, f32) {
   let at = (at * size as f32 - 0.5).clamp(0.0, (size - 1) as f32);
   let first = at as usize;
   (first, (first + 1).min(size - 1), at - first as f32)
}

/// `above` drawn over `below`, as plain red, green and blue, none where it is
/// clear.
fn blend(above: Pixel, below: Pixel) -> Option<[u8; 3]> {
   let left = 1.0 - above[3] / 255.0;
   let alpha = above[3] + below[3] * left;
   if alpha < 0.5 {
      return None;
   }
   let part = |at: usize| ((above[at] + below[at] * left) * 255.0 / alpha).round() as u8;
   Some([part(0), part(1), part(2)])
}

fn key([red, green, blue]: [u8; 3]) -> usize {
   usize::from(red >> 3) << 11 | usize::from(green >> 2) << 5 | usize::from(blue >> 3)
}

/// Colours merged into one, with the one after it that is cheapest to merge.
#[derive(Clone, Copy)]
struct Bin {
   count:   f32,
   color:   [f32; 3],
   nearest: usize,
   cost:    f32,
   /// The merge it last changed in, and the one `nearest` was found in.
   changed: usize,
   found:   usize,
   gone:    bool,
}

fn find_nearest(bins: &mut [Bin], at: usize, now: usize) {
   let (head, tail) = bins.split_at_mut(at + 1);
   let bin = &mut head[at];
   bin.cost = f32::INFINITY;
   bin.found = now;
   for (offset, other) in tail.iter().enumerate() {
      if other.gone {
         continue;
      }
      let weight = bin.count * other.count / (bin.count + other.count);
      let mut cost = 0.0;
      for (mine, theirs) in bin.color.iter().zip(other.color) {
         cost += weight * (mine - theirs) * (mine - theirs);
      }
      if cost < bin.cost {
         bin.cost = cost;
         bin.nearest = at + 1 + offset;
      }
   }
}

/// At most [`COLORS`] colours that stand for `pixels`, merging the two closest
/// until so few are left.
async fn quantize(pixels: impl Iterator<Item = [u8; 3]>) -> Vec<[u8; 3]> {
   let mut sums = vec![(0.0_f32, [0.0_f32; 3]); 1 << 16];
   for pixel in pixels {
      let (count, sum) = &mut sums[key(pixel)];
      *count += 1.0;
      for (sum, part) in sum.iter_mut().zip(pixel) {
         *sum += f32::from(part);
      }
   }
   let mut bins = sums
      .into_iter()
      .filter(|(count, _)| *count > 0.0)
      .map(|(count, sum)| {
         Bin {
            count,
            color: sum.map(|part| part / count),
            nearest: 0,
            cost: f32::INFINITY,
            changed: 0,
            found: 0,
            gone: false,
         }
      })
      .collect::<Vec<_>>();
   let mut looked = 0;
   if bins.len() > COLORS {
      for at in 0..bins.len() {
         find_nearest(&mut bins, at, 0);
         looked += bins.len() - at;
         if looked > PAUSE_BINS {
            looked = 0;
            sleep(1).await;
         }
      }
   }
   let mut left = bins.len();
   let mut now = 0;
   while left > COLORS {
      looked += 2 * bins.len();
      if looked > PAUSE_BINS {
         looked = 0;
         sleep(1).await;
      }
      let cheapest = (0..bins.len())
         .filter(|&at| !bins[at].gone)
         .min_by(|&one, &other| bins[one].cost.total_cmp(&bins[other].cost));
      let Some(at) = cheapest else {
         break;
      };
      let bin = bins[at];
      let other = bins[bin.nearest];
      if other.gone || other.changed > bin.found {
         find_nearest(&mut bins, at, now);
         continue;
      }
      now += 1;
      let count = bin.count + other.count;
      for (mine, theirs) in bins[at].color.iter_mut().zip(other.color) {
         *mine = (*mine * bin.count + theirs * other.count) / count;
      }
      bins[at].count = count;
      bins[at].changed = now;
      bins[bin.nearest].gone = true;
      left -= 1;
      find_nearest(&mut bins, at, now);
   }
   let mut colors = bins
      .iter()
      .filter(|bin| !bin.gone)
      .map(|bin| bin.color.map(|part| part.round() as u8))
      .collect::<Vec<_>>();
   if colors.is_empty() {
      colors.push([0; 3]);
   }
   colors
}

fn nearest(palette: &[[u8; 3]], color: [u8; 3]) -> u8 {
   palette
      .iter()
      .enumerate()
      .min_by_key(|(_, other)| {
         other
            .iter()
            .zip(color)
            .map(|(one, other)| (i32::from(*one) - i32::from(other)).pow(2))
            .sum::<i32>()
      })
      .map_or(0, |(at, _)| at as u8)
}

/// A GIF being drawn, one frame at a time.
pub struct Petting {
   picture:    Picture,
   resolution: usize,
   /// Hundredths of a second each frame shows.
   delay:      u16,
   palette:    Vec<[u8; 3]>,
   /// The palette's colour for each [`key`] met so far.
   known:      Vec<Option<u8>>,
   encoder:    Encoder<Vec<u8>>,
}

impl Petting {
   /// Picks the colours from the picture and the hand, both in full view.
   pub async fn new(picture: Picture, hand: &Picture, resolution: u16, delay: u16) -> Option<Self> {
      let size = usize::from(resolution).min(PALETTE_SIZE);
      let whole = Area {
         x:      0.0,
         y:      0.0,
         width:  size as f32,
         height: size as f32,
      };
      let part = Area {
         width: 0.8 * whole.width,
         height: 0.8 * whole.height,
         ..whole
      };
      let palette = quantize(
         [hand.over(whole, size), picture.over(part, size)]
            .iter()
            .flat_map(|drawing| {
               (0..size * size).filter_map(|at| blend(drawing.at(at % size, at / size), [0.0; 4]))
            }),
      )
      .await;
      let mut encoder = Encoder::new(Vec::new(), resolution, resolution, &palette.concat()).ok()?;
      encoder.set_repeat(Repeat::Infinite).ok()?;
      Some(Self {
         picture,
         resolution: usize::from(resolution),
         delay,
         palette,
         known: vec![None; 1 << 16],
         encoder,
      })
   }

   /// Draws frame `at` under its `hand`.
   pub fn frame(&mut self, at: usize, hand: &Picture) -> Option<()> {
      let size = self.resolution as f32;
      let squeeze = if at < FRAMES / 2 { at } else { FRAMES - at } as f32;
      let (width, height) = (0.8 + squeeze * 0.02, 0.8 - squeeze * 0.05);
      let under = Area {
         x:      ((1.0 - width) * 0.5 + 0.1) * size,
         y:      (1.0 - height - 0.08) * size,
         width:  width * size,
         height: height * size,
      };
      let whole = Area {
         x:      0.0,
         y:      0.0,
         width:  size,
         height: size,
      };
      let hand = hand.over(whole, self.resolution);
      let picture = self.picture.over(under, self.resolution);
      let mut drawn = Vec::with_capacity(self.resolution * self.resolution);
      for y in 0..self.resolution {
         for x in 0..self.resolution {
            let color = blend(hand.at(x, y), picture.at(x, y));
            drawn.push(color.map_or(CLEAR, |color| {
               *self.known[key(color)].get_or_insert_with(|| nearest(&self.palette, color))
            }));
         }
      }
      let side = u16::try_from(self.resolution).ok()?;
      self
         .encoder
         .write_frame(&Frame {
            delay: self.delay,
            dispose: DisposalMethod::Background,
            transparent: Some(CLEAR),
            width: side,
            height: side,
            buffer: Cow::Owned(drawn),
            ..Frame::default()
         })
         .ok()
   }

   pub fn finish(self) -> Option<Vec<u8>> {
      self.encoder.into_inner().ok()
   }
}
