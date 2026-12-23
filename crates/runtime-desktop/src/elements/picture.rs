//! The picture a rule covers an added `::before` or `::after` with.

use std::sync::{
   Arc,
   Mutex,
   PoisonError,
};

use phoenix_themes::{
   decode,
   elements::props::{
      Axis,
      Edges,
      Len,
      Prop,
      Sizes,
   },
   images::{
      DataImage,
      ThemeImage,
   },
};

use crate::{
   elements::layout::{
      length_word,
      on_display,
   },
   gpui,
   icons,
};

/// The side of the picture for a box of no known size.
const SIDE: u32 = 120;
/// The longest side a picture is kept at.
const LONGEST: f32 = 512.0;
/// How many pictures are kept ready.
const MOST: usize = 8;

/// A theme's picture cut to the shape of the box it covers.
struct Ready {
   image: Arc<DataImage>,
   shape: (u32, u32),
   /// The path it is drawn from and its PNG, unless it could not be read.
   drawn: Option<(String, Vec<u8>)>,
}

static READY: Mutex<Vec<Ready>> = Mutex::new(Vec::new());

/// The picture `props` name last, of the size and corners they give the box.
/// A picture on the web is shown whole, not cut to the box.
pub fn covering(props: &[&Prop]) -> Option<gpui::RawAnyElement> {
   let picture = props.iter().rev().find_map(|prop| {
      match prop {
         Prop::Picture(picture) => Some(picture),
         _ => None,
      }
   })?;
   let side = |along: Axis| {
      props.iter().rev().find_map(|prop| {
         match prop {
            Prop::Size(Sizes::Size, axis, len) if *axis == along => Some(*len),
            _ => None,
         }
      })
   };
   let (width, height) = (side(Axis::Width)?, side(Axis::Height)?);
   let radius = props.iter().rev().find_map(|prop| {
      match prop {
         Prop::Edge(Edges::Radius, _, len) => Some(*len),
         _ => None,
      }
   });
   let source = match picture {
      ThemeImage::Url(url) => url.clone(),
      ThemeImage::Data(image) => path(image, shape(width, height))?,
   };
   // Layout is handed no app; newer builds make a picture with one.
   gpui::with_app(gpui::known_app(), || {
      gpui::image_sized(
         &source,
         length_word(width),
         length_word(height),
         length_word(radius.unwrap_or(Len::Dpx(0.0))),
      )
   })
}

/// The size a picture for a box of `width` by `height` is kept at, that of
/// the box on the display: GPUI would make a larger one jagged.
fn shape(width: Len, height: Len) -> (u32, u32) {
   let (Some(width), Some(height)) = (on_display(width), on_display(height)) else {
      return (SIDE, SIDE);
   };
   let longest = width.max(height);
   if !(longest.is_finite() && width > 0.0 && height > 0.0) {
      return (SIDE, SIDE);
   }
   let share = (LONGEST / longest).min(1.0);
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_sign_loss,
      reason = "positive and up to LONGEST"
   )]
   let part = |side: f32| ((side * share).round() as u32).max(1);
   (part(width), part(height))
}

/// Where `image`, cut to `shape`, is drawn from.
fn path(image: &Arc<DataImage>, shape: (u32, u32)) -> Option<String> {
   let mut ready = READY.lock().unwrap_or_else(PoisonError::into_inner);
   let known = ready
      .iter()
      .position(|known| known.shape == shape && Arc::ptr_eq(&known.image, image));
   let known = known.unwrap_or_else(|| {
      if ready.len() == MOST {
         ready.remove(0);
      }
      let drawn = cut(&image.bytes, shape).and_then(|png| {
         let path = icons::show_picture(png.clone())?;
         Some((path, png))
      });
      if drawn.is_none() {
         log::warn!("a picture of the theme cannot be drawn");
      }
      ready.push(Ready {
         image: Arc::clone(image),
         shape,
         drawn,
      });
      ready.len() - 1
   });
   let (path, png) = ready[known].drawn.as_ref()?;
   if !icons::shows_picture(path) {
      icons::show_picture(png.clone())?;
   }
   let path = path.clone();
   drop(ready);
   Some(path)
}

/// The middle of an encoded picture that covers `shape`, as a PNG.
fn cut(bytes: &[u8], (width, height): (u32, u32)) -> Option<Vec<u8>> {
   let picture = decode::decode_for(bytes, width.max(height) * 4).ok()?;
   let (from_x, from_y, wide, high) = middle((picture.width, picture.height), (width, height));
   let row = picture.width as usize * 4;
   let rgba = picture.frames.first()?.rgba.get(from_y as usize * row..)?;
   let cut = rgba
      .chunks_exact(row)
      .take(high as usize)
      .flat_map(|line| &line[from_x as usize * 4..][..wide as usize * 4])
      .copied()
      .collect::<Vec<_>>();
   let small = decode::downscale(&cut, wide, high, width, height);
   decode::encode_png(width, height, &small).ok()
}

/// The place and size of the largest part of `picture`, from its middle, of
/// the proportions of `shape`.
fn middle(picture: (u32, u32), shape: (u32, u32)) -> (u32, u32, u32, u32) {
   let scaled = |side: u32, by: u32, of: u32| {
      let long = u64::from(side) * u64::from(by) / u64::from(of.max(1));
      u32::try_from(long).unwrap_or(u32::MAX).max(1)
   };
   let wide = scaled(picture.1, shape.0, shape.1).min(picture.0);
   let high = scaled(picture.0, shape.1, shape.0).min(picture.1);
   ((picture.0 - wide) / 2, (picture.1 - high) / 2, wide, high)
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn a_picture_is_cut_from_its_middle() {
      assert_eq!(middle((100, 100), (120, 120)), (0, 0, 100, 100));
      assert_eq!(middle((300, 100), (120, 120)), (100, 0, 100, 100));
      assert_eq!(middle((100, 300), (120, 60)), (0, 125, 100, 50));
      assert_eq!(shape(Len::Dpx(40.0), Len::Dpx(20.0)), (40, 20));
      assert_eq!(shape(Len::Dpx(2048.0), Len::Dpx(1024.0)), (512, 256));
      let svg = b"<svg xmlns='http://www.w3.org/2000/svg' width='30' height='10'><rect \
                  width='30' height='10' fill='red'/></svg>";
      let png = cut(svg, (12, 12)).expect("a picture");
      let shown = decode::decode(&png).expect("a PNG");
      assert_eq!((shown.width, shown.height), (12, 12));
      assert_eq!(shown.frames[0].rgba[..4], [255, 0, 0, 255]);
   }
}
