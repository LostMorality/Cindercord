use std::collections::HashMap;

use crate::{
   QuoteFont,
   canvas::{
      Canvas,
      Picture,
      Rgb,
   },
   emoji::Emojis,
   font::{
      Fonts,
      Pen,
      download,
   },
};

const WIDTH: u32 = 1200;
const HEIGHT: u32 = 600;
/// As wide as the dialog's inside, and half as tall like the quote.
pub const PREVIEW: (u32, u32) = (632, 316);
const AREA_WIDTH: f32 = 520.0;
const AREA_X: f32 = 640.0;
const MAX_CONTENT_HEIGHT: f32 = 480.0;

const LARGEST: f32 = 42.0;
const SMALLEST: f32 = 18.0;
const STEP: f32 = 2.0;
const LINE_HEIGHT: f32 = 1.25;
const AUTHOR_TOP: f32 = 60.0;
const USERNAME_TOP: f32 = 10.0;
const FADE_FROM: u32 = 200;
const WATERMARK_SIZE: f32 = 18.0;
const WATERMARK_PADDING: f32 = 20.0;
pub const WATERMARK_MAX: usize = 32;

/// The dialog's 20 pixel corners at the size the quote is drawn in.
const CORNER: f32 = 20.0 * WIDTH as f32 / PREVIEW.0 as f32;

const WHITE: Rgb = [0xFF; 3];
const GRAY: Rgb = [0x88; 3];

/// The message a quote is made of, its mentions already written out.
#[derive(Clone)]
pub struct Quote {
   /// As it was written, for the name of the file.
   pub message:  String,
   pub text:     String,
   pub name:     String,
   pub username: String,
   pub avatar:   String,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Look {
   pub font:      QuoteFont,
   pub grayscale: bool,
   pub gif:       bool,
   /// None while it isn't shown.
   pub watermark: Option<String>,
}

/// The first `units` UTF-16 units of `text`, as JavaScript slices it.
pub fn first_units(text: &str, units: usize) -> &str {
   let mut left = units;
   let end = text.char_indices().find_map(|(at, c)| {
      match left.checked_sub(c.len_utf16()) {
         Some(rest) => {
            left = rest;
            None
         },
         None => Some(at),
      }
   });
   &text[..end.unwrap_or(text.len())]
}

/// The pictures a quote shows, kept while its dialog is open.
#[derive(Default)]
pub struct Pictures {
   avatar: Option<Picture>,
   emojis: Emojis,
}

async fn picture(url: String) -> Result<Picture, String> {
   Picture::decode(&download(url).await?)
}

/// How wide each character is by itself at size 1.
type Widths = HashMap<char, f32>;

/// Whether `text` is wider than its area. Shaping a line for every character
/// of a long message takes seconds, so one that is nowhere near isn't shaped.
fn too_wide(emojis: &Emojis, pen: &Pen<'_>, widths: &mut Widths, text: &str) -> bool {
   let alone = text
      .chars()
      .map(|c| {
         *widths
            .entry(c)
            .or_insert_with(|| emojis.measure(pen, c.encode_utf8(&mut [0; 4])) / pen.size)
      })
      .sum::<f32>();
   alone * pen.size > AREA_WIDTH * 0.8 && emojis.measure(pen, text) > AREA_WIDTH
}

fn wrap(emojis: &Emojis, pen: &Pen<'_>, widths: &mut Widths, text: &str) -> Vec<String> {
   let mut lines = Vec::new();
   let mut current = Vec::new();
   for word in text.split(' ') {
      if too_wide(emojis, pen, widths, word) {
         if !current.is_empty() {
            lines.push(current.join(" "));
            current.clear();
         }
         let mut chunk = String::new();
         for c in word.chars() {
            chunk.push(c);
            if too_wide(emojis, pen, widths, &chunk) {
               chunk.pop();
               if !chunk.is_empty() {
                  lines.push(std::mem::take(&mut chunk));
               }
               chunk.push(c);
            }
         }
         if !chunk.is_empty() {
            lines.push(chunk);
         }
         continue;
      }
      current.push(word);
      if current.len() > 1 && too_wide(emojis, pen, widths, &current.join(" ")) {
         current.pop();
         lines.push(current.join(" "));
         current = vec![word];
      }
   }
   if !current.is_empty() {
      lines.push(current.join(" "));
   }
   lines
}

struct Layout {
   size:     f32,
   author:   f32,
   username: f32,
   lines:    Vec<String>,
   height:   f32,
}

/// The largest text that leaves room for the name, else the smallest there is.
fn lay_out(emojis: &Emojis, fonts: &Fonts, text: &str) -> Layout {
   let mut widths = Widths::new();
   let mut size = LARGEST;
   loop {
      let lines = wrap(emojis, &fonts.quote(size), &mut widths, text);
      let author = (size * 0.6).max(22.0);
      let username = (size * 0.45).max(18.0);
      let height =
         lines.len() as f32 * size * LINE_HEIGHT + AUTHOR_TOP + author + USERNAME_TOP + username;
      if height <= MAX_CONTENT_HEIGHT || size - STEP < SMALLEST {
         return Layout {
            size,
            author,
            username,
            lines,
            height,
         };
      }
      size -= STEP;
   }
}

fn centered(width: f32) -> f32 {
   AREA_X + (AREA_WIDTH - width) / 2.0
}

fn draw_text(canvas: &mut Canvas, fonts: &Fonts, layout: &Layout, emojis: &Emojis) -> f32 {
   let pen = fonts.quote(layout.size);
   let mut y = (HEIGHT as f32 - layout.height) / 2.0;
   for line in &layout.lines {
      y += layout.size * LINE_HEIGHT;
      emojis.write(canvas, &pen, line, centered(emojis.measure(&pen, line)), y, WHITE);
   }
   y
}

/// Writes who said it under `below`, by name and username.
fn draw_author(
   canvas: &mut Canvas,
   fonts: &Fonts,
   layout: &Layout,
   emojis: &Emojis,
   [name, username]: [&str; 2],
   below: f32,
) {
   let mut pen = fonts.name(layout.author);
   pen.slanted = true;
   let y = below + AUTHOR_TOP;
   emojis.write(canvas, &pen, name, centered(emojis.measure(&pen, name)), y, WHITE);

   let pen = fonts.name(layout.username);
   let y = y + USERNAME_TOP + layout.username;
   emojis.write(canvas, &pen, username, centered(emojis.measure(&pen, username)), y, GRAY);
}

/// A quote drawn.
pub struct Drawn {
   /// The bytes of its PNG or GIF.
   pub file:  Vec<u8>,
   /// A PNG of the same with round corners, for the dialog.
   pub shown: Vec<u8>,
}

/// Draws the quote as `look` has it.
pub async fn create(
   quote: &Quote,
   look: &Look,
   pictures: &mut Pictures,
) -> Result<Drawn, String> {
   let fonts = Fonts::load(look.font)
      .await
      .map_err(|why| format!("no font: {why}"))?;
   let text = pictures.emojis.take(&quote.text).await;
   let name = pictures.emojis.take(&format!("- {}", quote.name)).await;
   let watermark = match look.watermark.as_deref().filter(|text| !text.is_empty()) {
      Some(watermark) => Some(pictures.emojis.take(first_units(watermark, WATERMARK_MAX)).await),
      None => None,
   };
   if pictures.avatar.is_none() {
      let avatar = picture(quote.avatar.clone()).await;
      pictures.avatar = Some(avatar.map_err(|why| format!("no avatar: {why}"))?);
   }

   let mut canvas = Canvas::new(WIDTH, HEIGHT);
   if let Some(avatar) = &pictures.avatar {
      canvas.draw(avatar, 0.0, 0.0, HEIGHT as f32);
   }
   if look.grayscale {
      canvas.grayscale();
   }
   canvas.fade(FADE_FROM, HEIGHT);
   let emojis = &pictures.emojis;
   let layout = lay_out(emojis, &fonts, &text);
   let below = draw_text(&mut canvas, &fonts, &layout, emojis);
   let username = format!("@{}", quote.username);
   draw_author(&mut canvas, &fonts, &layout, emojis, [&name, &username], below);
   if let Some(text) = watermark {
      let pen = fonts.name(WATERMARK_SIZE);
      let x = WIDTH as f32 - emojis.measure(&pen, &text) - WATERMARK_PADDING;
      emojis.write(
         &mut canvas,
         &pen,
         &text,
         x,
         HEIGHT as f32 - WATERMARK_PADDING,
         GRAY,
      );
   }
   let file = if look.gif {
      canvas.reduce();
      canvas.gif()?
   } else {
      canvas.png()?
   };
   Ok(Drawn {
      file,
      shown: canvas.rounded(CORNER)?,
   })
}
