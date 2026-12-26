use std::cell::RefCell;

use ab_glyph_rasterizer::{
   Point,
   Rasterizer,
   point,
};
use rustybuzz::{
   Face,
   UnicodeBuffer,
   ttf_parser::{
      GlyphId,
      OutlineBuilder,
   },
};

use crate::{
   QuoteFont,
   canvas::{
      Canvas,
      Rgb,
   },
   sunbird::plugin::http::{
      FetchError,
      Method,
      Request,
      fetch,
   },
};

const CSS: &str = "https://fonts.googleapis.com/css2?display=swap&family=";
const FILES: &str = "https://fonts.gstatic.com/";
/// How far a slanted glyph leans per pixel of height, as browsers slant a font
/// without an italic.
const SLANT: f32 = 0.25;

impl QuoteFont {
   /// Its lightest weight from 300 up, as Google Fonts asks for it.
   const fn family(self) -> &'static str {
      match self {
         Self::MPlusRounded => "M+PLUS+Rounded+1c:wght@300",
         Self::OpenSans => "Open+Sans:wght@300",
         Self::MomoSignature => "Momo+Signature",
         Self::Lora => "Lora:wght@400",
         Self::Merriweather => "Merriweather:wght@300",
      }
   }
}

thread_local! {
   /// Every font loaded since the plugin started. They stay until it stops.
   static LOADED: RefCell<Vec<(QuoteFont, Face<'static>)>> = const { RefCell::new(Vec::new()) };
}

pub async fn download(url: String) -> Result<Vec<u8>, String> {
   let response = fetch(Request {
      method: Method::Get,
      url,
      headers: Vec::new(),
      body: None,
   })
   .await
   .map_err(|err| {
      // A network error quotes the address, which holds a person's id.
      match err {
         FetchError::BadUrl => "bad address",
         FetchError::Timeout => "timed out",
         FetchError::TooLarge => "too large",
         FetchError::Network(_) => "no connection",
      }
      .to_owned()
   })?;
   if !(200..300).contains(&response.status) {
      return Err(format!("HTTP {}", response.status));
   }
   Ok(response.body)
}

fn known(font: QuoteFont) -> bool {
   LOADED.with_borrow(|loaded| loaded.iter().any(|(known, _)| *known == font))
}

/// Downloads `font` unless it already is here.
async fn load(font: QuoteFont) -> Result<(), String> {
   if known(font) {
      return Ok(());
   }
   let css = download(format!("{CSS}{}", font.family())).await?;
   let css = String::from_utf8(css).map_err(|_| "the style sheet is not text".to_owned())?;
   let url = css
      .split("url(")
      .skip(1)
      .filter_map(|rest| rest.split(')').next())
      .map(|url| url.trim_matches(['"', '\'']))
      .find(|url| url.starts_with(FILES))
      .ok_or("the style sheet names no font file")?;
   let bytes = download(url.to_owned()).await?;
   // Another quote may have brought it meanwhile, and a face is kept for good.
   if known(font) {
      return Ok(());
   }
   let face = Face::from_slice(Box::leak(bytes.into_boxed_slice()), 0)
      .ok_or("the font file does not parse")?;
   LOADED.with_borrow_mut(|loaded| loaded.push((font, face)));
   Ok(())
}

/// The fonts a quote is written in, in the order they are tried.
pub struct Fonts {
   quote: Vec<Face<'static>>,
   name:  Vec<Face<'static>>,
}

impl Fonts {
   /// Loads `font` and the one names use. Either does for both when the other
   /// can't be had.
   pub async fn load(font: QuoteFont) -> Result<Self, String> {
      let mut failed = None;
      for wanted in [font, QuoteFont::MPlusRounded] {
         if let Err(why) = load(wanted).await {
            failed = Some(why);
         }
      }
      let pick = |order: [QuoteFont; 2]| {
         LOADED.with_borrow(|loaded| {
            let mut faces = Vec::new();
            for wanted in order {
               let found = loaded.iter().find(|(known, _)| *known == wanted);
               faces.extend(found.map(|(_, face)| face.clone()));
            }
            faces
         })
      };
      let fonts = Self {
         quote: pick([font, QuoteFont::MPlusRounded]),
         name:  pick([QuoteFont::MPlusRounded, font]),
      };
      if fonts.quote.is_empty() {
         return Err(failed.unwrap_or_default());
      }
      Ok(fonts)
   }

   pub const fn quote(&self, size: f32) -> Pen<'_> {
      Pen {
         faces: self.quote.as_slice(),
         size,
         slanted: false,
      }
   }

   pub const fn name(&self, size: f32) -> Pen<'_> {
      Pen {
         faces: self.name.as_slice(),
         size,
         slanted: false,
      }
   }
}

/// A font at a size.
#[derive(Clone, Copy)]
pub struct Pen<'fonts> {
   faces:       &'fonts [Face<'static>],
   pub size:    f32,
   pub slanted: bool,
}

struct Glyph<'fonts> {
   face:  &'fonts Face<'static>,
   scale: f32,
   id:    GlyphId,
   x:     f32,
   y:     f32,
}

/// Joins emojis into one.
const JOINER: char = '\u{200D}';
/// Drawn for a character none of the fonts has.
const MISSING: char = '\u{25A1}';

/// Part of an emoji or a sequence that shows nothing by itself.
const fn silent(c: char) -> bool {
   matches!(c, '\u{200B}'..='\u{200F}' | '\u{2060}' | '\u{FE00}'..='\u{FE0F}' | '\u{1F3FB}'..='\u{1F3FF}')
}

impl<'fonts> Pen<'fonts> {
   /// The first font with a glyph for `c`.
   fn face_for(&self, c: char) -> Option<usize> {
      self
         .faces
         .iter()
         .position(|face| face.glyph_index(c).is_some())
   }

   /// The glyphs of `text` from 0 on, and how wide they are together.
   fn shape(&self, text: &str) -> (Vec<Glyph<'fonts>>, f32) {
      let mut runs = Vec::<(usize, String)>::new();
      let mut before = None;
      for c in text.chars() {
         let joined = before.replace(c) == Some(JOINER);
         let c = if c.is_ascii_whitespace() { ' ' } else { c };
         match runs.last_mut() {
            Some((_, run)) if c == ' ' => run.push(c),
            last => {
               let known = self.face_for(c);
               if silent(c) || known.is_none() && joined {
                  continue;
               }
               let c = if known.is_some() { c } else { MISSING };
               let face = known.or_else(|| self.face_for(c)).unwrap_or_default();
               match last {
                  Some((known, run)) if *known == face => run.push(c),
                  _ => runs.push((face, c.to_string())),
               }
            },
         }
      }
      let mut glyphs = Vec::new();
      let mut at = 0.0;
      for (face, run) in runs {
         let Some(face) = self.faces.get(face) else {
            continue;
         };
         let scale = self.size / face.units_per_em() as f32;
         let mut buffer = UnicodeBuffer::new();
         buffer.push_str(&run);
         buffer.guess_segment_properties();
         let shaped = rustybuzz::shape(face, &[], buffer);
         for (info, position) in shaped.glyph_infos().iter().zip(shaped.glyph_positions()) {
            glyphs.push(Glyph {
               face,
               scale,
               id: GlyphId(u16::try_from(info.glyph_id).unwrap_or_default()),
               x: at + position.x_offset as f32 * scale,
               y: position.y_offset as f32 * scale,
            });
            at += position.x_advance as f32 * scale;
         }
      }
      (glyphs, at)
   }

   pub fn measure(&self, text: &str) -> f32 {
      self.shape(text).1
   }

   /// Writes `text` from `x` on the baseline `y`, and answers how wide it is.
   pub fn write(&self, canvas: &mut Canvas, text: &str, x: f32, y: f32, color: Rgb) -> f32 {
      let (glyphs, width) = self.shape(text);
      for glyph in glyphs {
         let mut outline = Outline {
            slant: if self.slanted { SLANT } else { 0.0 },
            scale: glyph.scale,
            ..Outline::default()
         };
         if glyph.face.outline_glyph(glyph.id, &mut outline).is_some() {
            outline.fill(canvas, x + glyph.x, y - glyph.y, color);
         }
      }
      width
   }
}

enum Stroke {
   Line(Point, Point),
   Quad(Point, Point, Point),
   Cubic(Point, Point, Point, Point),
}

/// A glyph's shape in pixels, down from its baseline.
#[derive(Default)]
struct Outline {
   scale:   f32,
   slant:   f32,
   start:   Point,
   at:      Point,
   strokes: Vec<Stroke>,
}

impl Outline {
   fn place(&self, x: f32, y: f32) -> Point {
      point((x + y * self.slant) * self.scale, -y * self.scale)
   }

   fn fill(&self, canvas: &mut Canvas, x: f32, y: f32, color: Rgb) {
      let points = self.strokes.iter().flat_map(|stroke| {
         match *stroke {
            Stroke::Line(a, b) => [a, b, b, b],
            Stroke::Quad(a, b, c) => [a, b, c, c],
            Stroke::Cubic(a, b, c, d) => [a, b, c, d],
         }
      });
      let (mut low, mut high) = (point(f32::MAX, f32::MAX), point(f32::MIN, f32::MIN));
      for at in points {
         low = point(low.x.min(at.x), low.y.min(at.y));
         high = point(high.x.max(at.x), high.y.max(at.y));
      }
      if low.x > high.x {
         return;
      }
      let (left, top) = ((x + low.x).floor(), (y + low.y).floor());
      let width = (x + high.x).ceil() - left + 1.0;
      let height = (y + high.y).ceil() - top + 1.0;
      let shift = point(x - left, y - top);
      let mut raster = Rasterizer::new(width as usize, height as usize);
      for stroke in &self.strokes {
         match *stroke {
            Stroke::Line(a, b) => raster.draw_line(a + shift, b + shift),
            Stroke::Quad(a, b, c) => raster.draw_quad(a + shift, b + shift, c + shift),
            Stroke::Cubic(a, b, c, d) => {
               raster.draw_cubic(a + shift, b + shift, c + shift, d + shift);
            },
         }
      }
      raster.for_each_pixel_2d(|dx, dy, share| {
         canvas.blend(
            left as i32 + dx as i32,
            top as i32 + dy as i32,
            color,
            share,
         );
      });
   }
}

impl OutlineBuilder for Outline {
   fn move_to(&mut self, x: f32, y: f32) {
      self.start = self.place(x, y);
      self.at = self.start;
   }

   fn line_to(&mut self, x: f32, y: f32) {
      let to = self.place(x, y);
      self.strokes.push(Stroke::Line(self.at, to));
      self.at = to;
   }

   fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
      let (by, to) = (self.place(x1, y1), self.place(x, y));
      self.strokes.push(Stroke::Quad(self.at, by, to));
      self.at = to;
   }

   fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
      let (from, by, to) = (self.place(x1, y1), self.place(x2, y2), self.place(x, y));
      self.strokes.push(Stroke::Cubic(self.at, from, by, to));
      self.at = to;
   }

   fn close(&mut self) {
      self.strokes.push(Stroke::Line(self.at, self.start));
      self.at = self.start;
   }
}
