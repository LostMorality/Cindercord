//! The picture a rule covers an added `::before` or `::after` with.

use std::{
   cell::{
      Cell,
      RefCell,
   },
   sync::{
      Arc,
      Mutex,
      PoisonError,
      mpsc,
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_themes::{
   Color,
   decode::{
      self,
      Picture,
   },
   elements::{
      Elements,
      props::{
         Axis,
         Edges,
         Len,
         Prop,
         Sizes,
      },
   },
   images::{
      DataImage,
      ThemeImage,
   },
   wallpaper::WallpaperFilter,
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
/// How many pictures and sizes are kept, past the ones still in use.
const MOST: usize = 8;
/// How many are kept at all.
const CAP: usize = 64;
/// One not asked for in this long is of an element that is gone.
const GONE: Duration = Duration::from_secs(10);

/// How a picture is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Look {
   shape:    (u32, u32),
   /// What of its overflow is left out before it.
   position: [f32; 2],
   /// Its blur is in pixels of `shape`.
   filter:   WallpaperFilter,
   /// The blur as the rule has it, the same for every shape.
   blur:     f32,
   /// The color laid over it.
   over:     Option<Color>,
}

/// A theme's picture cut to the shape of the box it covers.
struct Ready {
   image: Arc<DataImage>,
   look:  Look,
   /// The path it is drawn from and its PNG, unless it could not be read.
   drawn: Option<(String, Vec<u8>)>,
   used:  Instant,
}

static READY: Mutex<Vec<Ready>> = Mutex::new(Vec::new());
/// The last picture that was drawn through a filter, for the next box of
/// another shape it is behind.
static SOURCE: Mutex<Option<(Arc<DataImage>, Arc<Picture>)>> = Mutex::new(None);
/// The longest side that one is read at.
const SOURCE_SIDE: u32 = 1024;

/// An element with a picture over all of it. Those of one name are told apart
/// by their order in a frame, which is the same in its layout and its paint.
struct Covered {
   name:     Vec<u8>,
   /// Its size when it was painted last.
   size:     Option<[f32; 2]>,
   /// This frame laid it out, so the next box in its name is its own.
   awaiting: bool,
   asked:    Instant,
}

thread_local! {
   static COVERED: RefCell<Vec<Covered>> = const { RefCell::new(Vec::new()) };
   /// Something was painted since the last layout, so the next is of another
   /// frame.
   static PAINTING: Cell<bool> = const { Cell::new(false) };
}

/// Notes the `bounds` of a box painted in `name`, and whether a picture over
/// all of it is to be laid out anew for them.
pub fn measured(name: &[u8], bounds: [f32; 4]) -> bool {
   let _ = PAINTING.try_with(|painting| painting.set(true));
   COVERED
      .try_with(|covered| {
         let mut covered = covered.try_borrow_mut().ok()?;
         let known = covered
            .iter_mut()
            .find(|known| known.awaiting && known.name == name)?;
         known.awaiting = false;
         let size = [bounds[2], bounds[3]];
         let same = known.size.is_some_and(|old| {
            old.iter().zip(size).all(|(old, new)| (old - new).abs() < 0.5)
         });
         known.size = Some(size);
         Some(!same)
      })
      .ok()
      .flatten()
      .unwrap_or(false)
}

/// The size of the element `name` when it was painted last, asking for the
/// next one. One not painted yet goes by another of its name.
fn size_of(name: &[u8]) -> Option<[f32; 2]> {
   COVERED
      .try_with(|covered| {
         let mut covered = covered.try_borrow_mut().ok()?;
         let now = Instant::now();
         if PAINTING.try_with(|painting| painting.replace(false)).ok()? {
            covered.retain(|known| now.duration_since(known.asked) < GONE);
            for known in covered.iter_mut() {
               known.awaiting = false;
            }
         }
         let other = covered
            .iter()
            .filter(|known| known.name == name)
            .find_map(|known| known.size);
         let next = covered
            .iter_mut()
            .find(|known| !known.awaiting && known.name == name);
         if let Some(known) = next {
            known.awaiting = true;
            known.asked = now;
            return known.size.or(other);
         }
         if covered.len() >= CAP {
            let oldest = (0..covered.len())
               .filter(|&at| !covered[at].awaiting)
               .min_by_key(|&at| covered[at].asked);
            if let Some(at) = oldest {
               covered.remove(at);
            }
         }
         if covered.len() < CAP {
            covered.push(Covered {
               name:     name.to_vec(),
               size:     None,
               awaiting: true,
               asked:    now,
            });
         }
         other
      })
      .ok()
      .flatten()
}

/// The background of an [`unmeasured`] element, as the one it is in may
/// paint no box of its own to measure. GPUI skips one that is fully clear, so
/// this is not.
pub const FAINT: Prop = Prop::Background(Color {
   r: 0,
   g: 0,
   b: 0,
   a: 1,
});

/// Whether `props` have a picture as large as the element they are added to,
/// and no background to be [`measured`] by.
pub fn unmeasured(props: &[&Prop]) -> bool {
   let share = |along: Axis| {
      props.iter().rev().find_map(|prop| {
         match prop {
            Prop::Size(Sizes::Size, axis, len) if *axis == along => {
               Some(matches!(len, Len::Fraction(_)))
            },
            _ => None,
         }
      })
   };
   let clear = props.iter().rev().find_map(|prop| {
      match prop {
         Prop::Background(color) => Some(color.a == 0),
         _ => None,
      }
   });
   clear.unwrap_or(true)
      && props.iter().any(|prop| matches!(prop, Prop::Picture(_)))
      && share(Axis::Width) == Some(true)
      && share(Axis::Height) == Some(true)
}

/// The picture `props` name last, of the size and corners they give the box
/// added to the element `name`. A picture on the web is shown whole, not cut
/// to the box. One that covers all of its element is there once that has been
/// painted, since only then its size is known.
pub fn covering(props: &[&Prop], name: Option<&[u8]>) -> Option<gpui::RawAnyElement> {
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
   let (width, height) = match (side(Axis::Width)?, side(Axis::Height)?) {
      (Len::Fraction(wide), Len::Fraction(high)) => {
         let [width, height] = size_of(name?)?;
         (Len::Dpx(width * wide), Len::Dpx(height * high))
      },
      sides => sides,
   };
   let radius = props.iter().rev().find_map(|prop| {
      match prop {
         Prop::Edge(Edges::Radius, _, len) => Some(*len),
         _ => None,
      }
   });
   let source = match picture {
      ThemeImage::Url(url) => url.clone(),
      ThemeImage::Data(image) => path(image, look(props, width, height))?,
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

/// How `props` have a picture drawn for a box of `width` by `height`.
fn look(props: &[&Prop], width: Len, height: Len) -> Look {
   let shape = shape(width, height);
   let mut look = Look {
      shape,
      position: [0.5; 2],
      filter: WallpaperFilter::default(),
      blur: 0.0,
      over: None,
   };
   for prop in props {
      match prop {
         Prop::PicturePosition(position) => look.position = *position,
         Prop::PictureFilter(filter) => look.filter = *filter,
         Prop::BackgroundOver(color) => look.over = Some(*color),
         _ => {},
      }
   }
   look.blur = look.filter.blur;
   if let (Some(blur), Some(wide)) = (on_display(Len::Dpx(look.filter.blur)), on_display(width)) {
      #[expect(clippy::cast_precision_loss, reason = "up to LONGEST")]
      let scale = shape.0 as f32 / wide.max(1.0);
      look.filter.blur = blur * scale;
   }
   look
}

impl Ready {
   /// Draws `image` as `look`.
   fn new(image: &Arc<DataImage>, look: Look) -> Self {
      let drawn = source(image, &look)
         .and_then(|picture| cut(&picture, &look))
         .and_then(|png| {
            let path = icons::show_picture(png.clone())?;
            Some((path, png))
         });
      if drawn.is_none() {
         log::warn!("a picture of the theme cannot be drawn");
      }
      Self {
         image: Arc::clone(image),
         look,
         drawn,
         used: Instant::now(),
      }
   }

   fn is(&self, image: &Arc<DataImage>, look: &Look) -> bool {
      self.look == *look && Arc::ptr_eq(&self.image, image)
   }

   /// Whether it can stand in for `look`, which differs in its size alone.
   fn stands_for(&self, image: &Arc<DataImage>, look: &Look) -> bool {
      Arc::ptr_eq(&self.image, image)
         && (self.look.position, self.look.over) == (look.position, look.over)
         && [
            (self.look.blur, look.blur),
            (self.look.filter.brightness, look.filter.brightness),
            (self.look.filter.saturate, look.filter.saturate),
         ]
         .iter()
         .all(|(one, other)| one.total_cmp(other).is_eq())
   }

   fn path(&self) -> Option<String> {
      let (path, png) = self.drawn.as_ref()?;
      if !icons::shows_picture(path) {
         icons::show_picture(png.clone())?;
      }
      Some(path.clone())
   }
}

/// Where `image`, drawn as `look`, is read from. A picture with a filter takes
/// long to draw, so that is done on another thread, after which the windows
/// are drawn anew. One of another size stands in until then.
fn path(image: &Arc<DataImage>, look: Look) -> Option<String> {
   let mut ready = READY.lock().unwrap_or_else(PoisonError::into_inner);
   if let Some(known) = ready.iter_mut().find(|known| known.is(image, &look)) {
      known.used = Instant::now();
      return known.path();
   }
   if look.filter != WallpaperFilter::default() {
      let other = ready
         .iter()
         .rfind(|known| known.stands_for(image, &look))
         .and_then(Ready::path);
      let full = ready.len() >= CAP
         && ready.iter().all(|known| known.used.elapsed() < GONE)
         && !admits();
      drop(ready);
      if !full {
         draw_later(image, Some(look));
      }
      return other;
   }
   let made = Ready::new(image, look);
   let path = made.path();
   keep(&mut ready, made);
   drop(ready);
   path
}

/// Whether one more picture may take the place of one in use, which is then
/// drawn again: now and then, as doing so each frame would never end.
fn admits() -> bool {
   const APART: Duration = Duration::from_secs(1);
   static LAST: Mutex<Option<Instant>> = Mutex::new(None);
   let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
   if last.is_some_and(|at| at.elapsed() < APART) {
      return false;
   }
   *last = Some(Instant::now());
   true
}

/// Adds `made`, for the one unused the longest when there are enough and that
/// one is of a box that is gone.
fn keep(ready: &mut Vec<Ready>, made: Ready) {
   let oldest = (0..ready.len()).min_by_key(|&at| ready[at].used);
   if let Some(at) = oldest.filter(|_| ready.len() >= MOST)
      && (ready.len() >= CAP || ready[at].used.elapsed() >= GONE)
   {
      ready.remove(at);
   }
   ready.push(made);
}

/// Reads the pictures that `elements` draws through a filter ahead of the
/// first box that has one.
pub fn prepare(elements: &Elements) {
   for rule in [&elements.dark, &elements.light]
      .into_iter()
      .flat_map(|sheet| &sheet.rules)
   {
      let filtered = rule
         .props
         .iter()
         .any(|prop| matches!(prop, Prop::PictureFilter(_)));
      for prop in rule.props.iter().filter(|_| filtered) {
         if let Prop::Picture(ThemeImage::Data(image)) = prop {
            draw_later(image, None);
         }
      }
   }
}

/// Draws `image` as `look`, or only reads it, on a thread of its own, once.
fn draw_later(image: &Arc<DataImage>, look: Option<Look>) {
   static ASKED: Mutex<Vec<Asked>> = Mutex::new(Vec::new());
   static WORKER: Mutex<Option<mpsc::Sender<Asked>>> = Mutex::new(None);
   type Asked = (Arc<DataImage>, Option<Look>);
   let start = || {
      let (tx, rx) = mpsc::channel::<Asked>();
      let work = move || {
         for (image, look) in rx {
            if let Some(look) = look {
               let made = Ready::new(&image, look);
               keep(
                  &mut READY.lock().unwrap_or_else(PoisonError::into_inner),
                  made,
               );
               crate::accessories::invalidate_discord_windows();
            } else {
               let _ = large(&image);
            }
            ASKED
               .lock()
               .unwrap_or_else(PoisonError::into_inner)
               .retain(|(of, known)| *known != look || !Arc::ptr_eq(of, &image));
         }
      };
      match std::thread::Builder::new()
         .name("sunbird-theme-art".to_owned())
         .spawn(work)
      {
         Ok(_) => Some(tx),
         Err(err) => {
            log::warn!("element rules: no thread to draw a theme's pictures: {err}");
            None
         },
      }
   };
   let mut asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
   if asked
      .iter()
      .any(|(of, known)| *known == look && Arc::ptr_eq(of, image))
   {
      return;
   }
   let mut worker = WORKER.lock().unwrap_or_else(PoisonError::into_inner);
   if worker.is_none() {
      *worker = start();
   }
   if let Some(worker) = &*worker
      && worker.send((Arc::clone(image), look)).is_ok()
   {
      asked.push((Arc::clone(image), look));
   }
}

/// `image`, read large enough for `look`.
fn source(image: &Arc<DataImage>, look: &Look) -> Option<Arc<Picture>> {
   if look.filter == WallpaperFilter::default() {
      let side = look.shape.0.max(look.shape.1) * 4;
      return decode::decode_for(&image.bytes, side).ok().map(Arc::new);
   }
   large(image)
}

/// `image` as large as one drawn through a filter needs, kept for the next.
fn large(image: &Arc<DataImage>) -> Option<Arc<Picture>> {
   let kept = SOURCE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .clone();
   if let Some((of, picture)) = kept
      && Arc::ptr_eq(&of, image)
   {
      return Some(picture);
   }
   let picture = Arc::new(decode::decode_for(&image.bytes, SOURCE_SIDE).ok()?);
   let kept = (Arc::clone(image), Arc::clone(&picture));
   *SOURCE.lock().unwrap_or_else(PoisonError::into_inner) = Some(kept);
   Some(picture)
}

/// The part of `picture` that covers the shape of `look`, drawn so, as a PNG.
fn cut(picture: &Picture, look: &Look) -> Option<Vec<u8>> {
   let (width, height) = look.shape;
   let (from_x, from_y, wide, high) =
      place((picture.width, picture.height), look.shape, look.position);
   let row = picture.width as usize * 4;
   let rgba = picture.frames.first()?.rgba.get(from_y as usize * row..)?;
   let cut = rgba
      .chunks_exact(row)
      .take(high as usize)
      .flat_map(|line| &line[from_x as usize * 4..][..wide as usize * 4])
      .copied()
      .collect::<Vec<_>>();
   let mut small = decode::downscale(&cut, wide, high, width, height);
   decode::adjust(&mut small, look.filter.brightness, look.filter.saturate);
   decode::blur(&mut small, width, height, look.filter.blur);
   if let Some(over) = look.over {
      lay_over(&mut small, over);
   }
   decode::encode_png(width, height, &small).ok()
}

/// Paints `color` over straight RGBA pixels.
fn lay_over(rgba: &mut [u8], color: Color) {
   let above = f32::from(color.a) / 255.0;
   for px in rgba.as_chunks_mut::<4>().0 {
      let below = f32::from(px[3]) / 255.0 * (1.0 - above);
      let alpha = above + below;
      if alpha <= 0.0 {
         continue;
      }
      let byte = |value: f32| {
         #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "within a byte"
         )]
         let byte = value.round().clamp(0.0, 255.0) as u8;
         byte
      };
      for (part, over) in px[..3].iter_mut().zip([color.r, color.g, color.b]) {
         *part = byte(f32::from(over).mul_add(above, f32::from(*part) * below) / alpha);
      }
      px[3] = byte(alpha * 255.0);
   }
}

/// The place and size of the largest part of `picture` of the proportions of
/// `shape`, with the share `at` of what is left over before it.
fn place(picture: (u32, u32), shape: (u32, u32), at: [f32; 2]) -> (u32, u32, u32, u32) {
   let scaled = |side: u32, by: u32, of: u32| {
      let long = u64::from(side) * u64::from(by) / u64::from(of.max(1));
      u32::try_from(long).unwrap_or(u32::MAX).max(1)
   };
   let wide = scaled(picture.1, shape.0, shape.1).min(picture.0);
   let high = scaled(picture.0, shape.1, shape.0).min(picture.1);
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_precision_loss,
      clippy::cast_sign_loss,
      reason = "a share of the side of a picture"
   )]
   let before = |left: u32, at: f32| ((left as f32 * at) as u32).min(left);
   (before(picture.0 - wide, at[0]), before(picture.1 - high, at[1]), wide, high)
}

#[cfg(test)]
mod tests {
   use super::*;

   fn drawn(svg: &[u8], look: &Look) -> Option<Vec<u8>> {
      cut(&decode::decode_for(svg, 48).ok()?, look)
   }

   const PLAIN: Look = Look {
      shape:    (12, 12),
      position: [0.5; 2],
      filter:   WallpaperFilter {
         blur:       0.0,
         brightness: 1.0,
         saturate:   1.0,
      },
      blur:     0.0,
      over:     None,
   };

   #[test]
   fn a_picture_is_cut_from_its_middle() {
      let middle = |picture, shape| place(picture, shape, [0.5; 2]);
      assert_eq!(middle((100, 100), (120, 120)), (0, 0, 100, 100));
      assert_eq!(middle((300, 100), (120, 120)), (100, 0, 100, 100));
      assert_eq!(middle((100, 300), (120, 60)), (0, 125, 100, 50));
      assert_eq!(place((300, 100), (120, 120), [0.25, 1.0]), (50, 0, 100, 100));
      assert_eq!(shape(Len::Dpx(40.0), Len::Dpx(20.0)), (40, 20));
      assert_eq!(shape(Len::Dpx(2048.0), Len::Dpx(1024.0)), (512, 256));
      let svg = b"<svg xmlns='http://www.w3.org/2000/svg' width='30' height='10'><rect \
                  width='30' height='10' fill='red'/></svg>";
      let png = drawn(svg, &PLAIN).expect("a picture");
      let shown = decode::decode(&png).expect("a PNG");
      assert_eq!((shown.width, shown.height), (12, 12));
      assert_eq!(shown.frames[0].rgba[..4], [255, 0, 0, 255]);
   }

   #[test]
   fn a_picture_is_drawn_through_its_filter_and_under_a_color() {
      let svg = b"<svg xmlns='http://www.w3.org/2000/svg' width='20' height='10'><rect \
                  width='10' height='10' fill='red'/><rect x='10' width='10' height='10' \
                  fill='lime'/></svg>";
      let first = |look: &Look| {
         let shown = decode::decode(&drawn(svg, look).expect("a picture")).expect("a PNG");
         let pixels = &shown.frames[0].rgba;
         [pixels[0], pixels[1], pixels[2], pixels[3]]
      };
      let right = Look {
         position: [1.0, 0.5],
         ..PLAIN
      };
      assert_eq!(first(&right), [0, 255, 0, 255]);
      let dark = Look {
         filter: WallpaperFilter {
            brightness: 0.5,
            ..PLAIN.filter
         },
         over: Some(Color {
            r: 0,
            g: 0,
            b: 255,
            a: 153,
         }),
         ..PLAIN
      };
      let [red, green, blue, alpha] = first(&dark);
      assert_eq!((green, blue, alpha), (0, 153, 255));
      assert!((50..=52).contains(&red), "{red}");
   }

   #[test]
   fn a_picture_over_all_of_an_element_follows_its_size() {
      let frame = [0.0, 0.0, 300.0, 400.0];
      assert!(!measured(b"card", frame), "nothing covers it");
      assert_eq!(size_of(b"card"), None);
      assert!(!measured(b"other", frame));
      assert!(measured(b"card", frame), "its first size");
      assert!(!measured(b"card", [0.0, 0.0, 20.0, 20.0]), "a box in it");
      assert_eq!(size_of(b"card"), Some([300.0, 400.0]));
      assert!(!measured(b"card", frame), "the same again");
      assert_eq!(size_of(b"card"), Some([300.0, 400.0]));
      assert!(measured(b"card", [0.0, 0.0, 300.0, 420.0]));
   }

   #[test]
   fn elements_of_one_name_have_sizes_of_their_own() {
      let small = [0.0, 0.0, 300.0, 400.0];
      let large = [320.0, 0.0, 500.0, 600.0];
      assert_eq!((size_of(b"twin"), size_of(b"twin")), (None, None));
      assert!(measured(b"twin", small));
      assert!(measured(b"twin", large));
      for _ in 0..3 {
         assert_eq!(size_of(b"twin"), Some([300.0, 400.0]));
         assert_eq!(size_of(b"twin"), Some([500.0, 600.0]));
         assert!(!measured(b"twin", small));
         assert!(!measured(b"twin", large));
      }
   }

   #[test]
   fn many_covered_elements_all_keep_their_size() {
      let names = (0..20)
         .map(|at| format!("covered-{at}"))
         .collect::<Vec<_>>();
      for name in &names {
         assert_eq!(size_of(name.as_bytes()), None);
      }
      for name in &names {
         assert!(measured(name.as_bytes(), [0.0, 0.0, 30.0, 40.0]));
      }
      for name in &names {
         assert_eq!(size_of(name.as_bytes()), Some([30.0, 40.0]));
      }
   }

   #[test]
   fn a_new_element_is_measured_when_older_ones_fill_the_list() {
      for at in 0..CAP {
         assert_eq!(size_of(format!("old-{at}").as_bytes()), None);
      }
      assert_eq!(size_of(b"over"), None);
      assert!(!measured(b"over", [0.0; 4]), "every other is of this frame");
      assert_eq!(size_of(b"late"), None);
      assert!(measured(b"late", [0.0, 0.0, 30.0, 40.0]));
      assert_eq!(size_of(b"late"), Some([30.0, 40.0]));
   }

   #[test]
   fn a_picture_stands_in_for_another_size_alone() {
      let image = Arc::new(DataImage {
         mime:     String::new(),
         kind:     phoenix_themes::images::ImageKind::Png,
         bytes:    Vec::new(),
         size:     None,
         animated: false,
      });
      let known = Ready {
         image: Arc::clone(&image),
         look:  PLAIN,
         drawn: None,
         used:  Instant::now(),
      };
      let of = |shape, blur, saturate| {
         Look {
            shape,
            blur,
            filter: WallpaperFilter {
               saturate,
               ..PLAIN.filter
            },
            ..PLAIN
         }
      };
      assert!(known.stands_for(&image, &of((24, 24), 0.0, 1.0)));
      assert!(!known.stands_for(&image, &of((24, 24), 8.0, 1.0)));
      assert!(!known.stands_for(&image, &of((12, 12), 0.0, 0.5)));
   }

   #[test]
   fn only_a_picture_with_no_background_is_measured_by_a_faint_one() {
      let picture = Prop::Picture(ThemeImage::Url("https://a.b/c.png".to_owned()));
      let all = |axis| Prop::Size(Sizes::Size, axis, Len::Fraction(1.0));
      let (wide, high) = (all(Axis::Width), all(Axis::Height));
      let red = Prop::Background(Color {
         r: 255,
         g: 0,
         b: 0,
         a: 255,
      });
      let clear = Prop::Background(Color::TRANSPARENT);
      assert!(unmeasured(&[&picture, &wide, &high]));
      assert!(unmeasured(&[&red, &clear, &picture, &wide, &high]));
      assert!(!unmeasured(&[&red, &picture, &wide, &high]));
      assert!(!unmeasured(&[&wide, &high]));
      assert!(!unmeasured(&[&picture, &wide]));
   }

   #[test]
   fn what_is_said_of_a_picture_is_read() {
      let props = [
         Prop::PicturePosition([0.77, 0.42]),
         Prop::PictureFilter(WallpaperFilter {
            blur: 8.0,
            brightness: 0.5,
            saturate: 1.0,
         }),
         Prop::BackgroundOver(Color::default()),
      ];
      let props = props.iter().collect::<Vec<_>>();
      let look = look(&props, Len::Dpx(1024.0), Len::Dpx(800.0));
      assert_eq!(look.shape, (512, 400));
      assert_eq!(look.position, [0.77, 0.42]);
      assert!((look.filter.blur - 4.0).abs() < 0.01, "in its own pixels");
      assert_eq!(look.over, Some(Color::default()));
   }
}
