//! Draws [`crate::markup::Prepared`] like a Discord message: text runs in
//! their markdown styles, mentions and timestamps as pills, custom emojis as
//! pictures from Discord's CDN, and quotes and code blocks as boxes.
//!
//! GPUI lays out each run as its own element, so styled text is split into
//! words in a wrapping row, and a line of plain text stays one element that
//! wraps on its own. A style this build's `StyleRefinement` lacks is drawn
//! plain.

use std::{
   ffi::c_void,
   mem::MaybeUninit,
   ptr,
};

use phoenix_runtime::{
   MarkupLook,
   markup::{
      Block,
      Emoji,
      Item,
      Line,
      LineKind,
      Mention,
      Span,
      Style as Marks,
   },
};

use super::{
   Builder,
   CURSOR_POINTING_HAND,
   RawAnyElement,
   RawDiv,
   RcFnVtbl,
   SharedString,
   Style,
   argb_to_hsla,
   gpui_px,
};
use crate::markup::{
   Palette,
   PieceDress,
   Prepared,
};

const MONO_FONT: &str = "gg sans mono";
const FLEX_WRAP: u8 = 1;
const ALIGN_CENTER: u8 = 4;
const JUSTIFY_CENTER: u8 = 4;
const WHITE_SPACE_NOWRAP: u8 = 1;
/// `FontStyle::Italic`.
pub(super) const ITALIC: u8 = 1;
const BOLD: f32 = 700.0;
const MEDIUM: f32 = 500.0;

/// Discord's message text, in pixels.
const TEXT_PX: f32 = 16.0;
const LINE_PX: f32 = 22.0;
/// Emojis in a line of text, and alone in a message.
const EMOJI_PX: f32 = 22.0;
const JUMBO_PX: f32 = 48.0;
/// Discord's "(edited)" after a message's last word.
const NOTE_PX: f32 = 10.0;
/// A run without a space this long or longer may be wider than its line, so it
/// breaks inside.
const LONG_WORD: usize = 32;
/// Markup under a message, like an older version of it, is drawn this much
/// smaller than the message itself so the two read apart.
const UNDER: f32 = 0.875;

/// How one run of text is drawn.
#[derive(Clone, Copy)]
struct Look {
   px:        f32,
   line:      f32,
   color:     [f32; 4],
   weight:    Option<f32>,
   /// Italic, underline, strikethrough and monospace, from the markdown.
   marks:     Marks,
}

impl Look {
   const fn base(color: [f32; 4]) -> Self {
      Self {
         px: TEXT_PX,
         line: LINE_PX,
         color,
         weight: None,
         marks: Marks::NONE,
      }
   }

   /// `self` in a span's markdown.
   fn marked(mut self, marks: Marks, palette: &Palette) -> Self {
      if marks.has(Marks::BOLD) {
         self.weight = Some(BOLD);
      }
      self.marks = self.marks.with(marks);
      if marks.has(Marks::LINK) {
         self.color = palette.link;
      }
      if marks.has(Marks::CODE) {
         self.px *= 0.875;
      }
      self
   }

   /// Styles `s` with sizes encoded by `size`.
   fn apply(&self, s: &Style, size: impl Fn(f32) -> u64) {
      s.length(s.at.font_size, size(self.px));
      s.length(s.at.line_height, size(self.line));
      s.hsla(s.at.text_color, self.color);
      if let (Some(field), Some(weight)) = (s.at.font_weight, self.weight) {
         s.float(field, weight);
      }
      if self.marks.has(Marks::ITALIC)
         && let Some(field) = s.at.font_style
      {
         s.set(field, ITALIC);
      }
      if self.marks.has(Marks::UNDERLINE)
         && let Some(line) = s.at.underline
      {
         s.text_line(line, 1.0);
      }
      if self.marks.has(Marks::STRIKE)
         && let Some(line) = s.at.strikethrough
      {
         s.text_line(line, 1.0);
      }
      if self.marks.has(Marks::CODE) {
         s.shared_string(s.at.font_family, SharedString::from_static(MONO_FONT));
      }
   }
}

struct Painter<'a> {
   b:       &'a Builder,
   palette: Palette,
   message: u64,
   base:    [f32; 4],
   /// How much of a message's size it is drawn at.
   scale:   f32,
   /// Drawn small after the last word.
   note:    Option<&'a str>,
   /// Lines are centred, and dates wrap like other words.
   centred: bool,
   weight:  Option<f32>,
   /// How bright it is drawn, 1 as it is.
   shade:   f32,
   /// The message whose history a press on the note opens.
   noted:   Option<u64>,
}

/// How a version of a message is drawn.
#[derive(Clone, Copy)]
pub struct VersionLook<'a> {
   pub message: u64,
   /// All of its text but for the runs with a color of their own.
   pub color:   Option<[f32; 4]>,
   pub note:    Option<&'a str>,
   /// Dimmed as one the message no longer has.
   pub old:     bool,
}

/// `prepared` as one version of a message. An old one is at 80% brightness in
/// a dark theme and half see-through in a light one.
pub(super) fn draw_version(b: &Builder, prepared: &Prepared, look: VersionLook<'_>) -> RawDiv {
   let mut palette = crate::markup::palette();
   let light = palette.text[2] < 0.5;
   if let Some(color) = look.color {
      palette.text = color;
      palette.muted = color;
      palette.link = color;
   }
   let shade = if look.old && !light { 0.8 } else { 1.0 };
   for color in [
      &mut palette.code_bg,
      &mut palette.border,
      &mut palette.quote,
      &mut palette.mention_bg,
      &mut palette.spoiler_hidden,
      &mut palette.spoiler_revealed,
   ] {
      *color = shaded(*color, shade);
   }
   let base = palette.text;
   let mut drawn = paint(prepared, &Painter {
      b,
      palette,
      message: look.message,
      base,
      scale: 1.0,
      note: look.note,
      centred: false,
      weight: None,
      shade,
      noted: crate::edits::clicking().then_some(look.message),
   });
   if look.old && light {
      b.style_div(&mut drawn, |s| s.float(s.at.opacity, 0.5));
   }
   drawn
}

/// `color` with each of its red, green and blue times `shade`, as CSS
/// `brightness` does.
fn shaded(color: [f32; 4], shade: f32) -> [f32; 4] {
   if shade >= 1.0 {
      return color;
   }
   let [h, s, l, a] = color;
   // Half the distance between the strongest and the weakest channel.
   let spread = s * l.min(1.0 - l) * shade;
   let l = l * shade;
   let room = l.min(1.0 - l);
   let s = if room > 0.0 { spread / room } else { 0.0 };
   [h, s, l, a]
}

/// `prepared` as a message's own text, all of it in `color` when there is one.
pub(super) fn draw_message(
   b: &Builder,
   prepared: &Prepared,
   color: Option<[f32; 4]>,
   note: Option<&str>,
) -> RawDiv {
   let mut palette = crate::markup::palette();
   if let Some(color) = color {
      palette.text = color;
      palette.muted = color;
      palette.link = color;
   }
   let base = palette.text;
   paint(prepared, &Painter {
      b,
      palette,
      message: 0,
      base,
      scale: 1.0,
      note,
      centred: false,
      weight: None,
      shade: 1.0,
      noted: None,
   })
}

/// `prepared` in `look`, its text in `color` when there is one.
pub(super) fn draw_look(
   b: &Builder,
   prepared: &Prepared,
   look: &MarkupLook,
   color: Option<[f32; 4]>,
) -> RawDiv {
   let palette = crate::markup::palette();
   #[expect(clippy::cast_precision_loss, reason = "a font's size and weight")]
   let float = |value: u32| value as f32;
   let mut column = paint(prepared, &Painter {
      b,
      palette,
      message: 0,
      base: color.unwrap_or(palette.text),
      scale: look.size.map_or(UNDER, |size| float(size) / TEXT_PX),
      note: None,
      centred: look.centered,
      weight: look.weight.map(float),
      shade: 1.0,
      noted: None,
   });
   if look.centered {
      b.style_div(&mut column, |s| s.length(s.at.max_size[0], super::W_FULL));
   }
   column
}

/// `prepared` as a column of lines, its text in `base` (or Discord's muted
/// text) where markdown sets no other.
pub(super) fn draw(
   b: &Builder,
   prepared: &Prepared,
   message: u64,
   base: Option<[f32; 4]>,
) -> RawDiv {
   let palette = crate::markup::palette();
   paint(prepared, &Painter {
      b,
      palette,
      message,
      base: base.unwrap_or(palette.muted),
      scale: prepared
         .dress
         .as_ref()
         .and_then(|dress| dress.chip)
         .map_or(UNDER, |chip| f32::from(chip.text) / TEXT_PX),
      note: None,
      centred: false,
      weight: None,
      shade: 1.0,
      noted: None,
   })
}

fn paint(prepared: &Prepared, painter: &Painter<'_>) -> RawDiv {
   let b = painter.b;
   let mut column = b.v_stack(2.0);
   let mut quote: Option<RawDiv> = None;
   let jumbo = prepared.markup.jumbo;
   let blocks = &prepared.markup.blocks;
   let dress = prepared.dress.as_ref();
   let ends_in_line = matches!(blocks.last(), Some(Block::Line(_)));
   for (at, block) in blocks.iter().enumerate() {
      let (drawn, quoted) = match block {
         Block::Line(line) => {
            let note = painter.note.filter(|_| at + 1 == blocks.len());
            (painter.line(prepared, line, at, jumbo, note), line.quote)
         },
         Block::Code { text, quote } => {
            let drawn = painter.code_block(text).map(|mut drawn| {
               painter.pressable(&mut drawn, dress.and_then(|dress| dress.piece(at, 0)));
               drawn
            });
            (drawn, *quote)
         },
      };
      let Some(drawn) = drawn else {
         continue;
      };
      if quoted {
         let bar = quote.take().unwrap_or_else(|| painter.quote_bar());
         quote = Some(b.push_div(bar, drawn));
         continue;
      }
      if let Some(bar) = quote.take() {
         column = b.push_div(column, bar);
      }
      column = b.push_div(column, drawn);
   }
   if let Some(bar) = quote {
      column = b.push_div(column, bar);
   }
   if !ends_in_line && let Some(note) = painter.note.and_then(|note| painter.note(note)) {
      column = b.push_div(column, note);
   }
   if let Some(dress) = dress {
      let named = |name: &Option<String>| {
         name
            .as_deref()
            .and_then(crate::names::color)
            .map(argb_to_hsla)
      };
      let (fill, edge) = (named(&dress.fill), named(&dress.edge));
      if fill.is_some() || edge.is_some() {
         // Like one of Discord's embeds.
         b.style_div(&mut column, |s| {
            if let Some(fill) = fill {
               s.solid_background(fill);
            }
            if let Some(edge) = edge {
               s.length(s.at.border_widths[3], gpui_px(4.0));
               s.hsla(s.at.border_color, edge);
            }
            s.lengths(&s.at.corner_radii, gpui_px(4.0));
            if let Some(chip) = dress.chip {
               let [tall, wide] = chip.padding.map(|px| (b.size)(f32::from(px)));
               s.lengths(&[s.at.padding[0], s.at.padding[2]], tall);
               s.lengths(&[s.at.padding[1], s.at.padding[3]], wide);
            } else {
               s.pad_xy(12.0, 8.0);
            }
         });
      }
      if let Some(chip) = dress.chip {
         let mut holder = b.raw_div();
         b.style_div(&mut holder, |s| {
            s.set(s.at.display, 1);
            s.length(s.at.margin[0], (b.size)(f32::from(chip.above)));
         });
         return b.push_div(holder, column);
      }
   }
   column
}

impl Painter<'_> {
   /// `px` of message-sized markup encoded at the size it is drawn at.
   fn size(&self, px: f32) -> u64 {
      (self.b.size)(px * self.scale)
   }

   fn quote_bar(&self) -> RawDiv {
      let mut bar = self.b.v_stack(2.0);
      let quote = self.palette.quote;
      self.b.style_div(&mut bar, |s| {
         s.length(s.at.border_widths[3], gpui_px(4.0));
         s.hsla(s.at.border_color, quote);
         s.length(s.at.padding[3], gpui_px(12.0));
      });
      bar
   }

   fn code_block(&self, text: &str) -> Option<RawDiv> {
      let b = self.b;
      let mut block = b.v_stack(0.0);
      let palette = self.palette;
      b.style_div(&mut block, |s| {
         s.solid_background(palette.code_bg);
         s.lengths(&s.at.border_widths, gpui_px(1.0));
         s.hsla(s.at.border_color, palette.border);
         s.lengths(&s.at.corner_radii, gpui_px(4.0));
         s.lengths(&s.at.padding, gpui_px(8.0));
      });
      let look = Look {
         px: 14.0,
         line: 18.0,
         marks: Marks::CODE,
         ..Look::base(palette.text)
      };
      for line in text.lines() {
         let shown = if line.is_empty() { " " } else { line };
         block = b.push_div(block, self.text(shown, &look, false)?);
      }
      Some(block)
   }

   /// `note` small, on the line the text beside it stands on.
   fn note(&self, note: &str) -> Option<RawDiv> {
      let look = Look {
         px: NOTE_PX,
         line: 16.0,
         ..Look::base(self.palette.muted)
      };
      let mut drawn = self.text(note, &look, false)?;
      self.b.style_div(&mut drawn, |s| {
         s.length(s.at.padding[0], self.size(4.0));
         s.length(s.at.padding[3], self.size(4.0));
      });
      if let Some(message) = self.noted {
         self
            .b
            .style_div(&mut drawn, |s| s.set(s.at.mouse_cursor, CURSOR_POINTING_HAND));
         let data = ptr::with_exposed_provenance_mut::<u8>(usize::try_from(message).ok()?);
         crate::modal::listen_mouse_down(&mut drawn, data, &crate::edits::PRESS);
      }
      Some(drawn)
   }

   fn line(
      &self,
      prepared: &Prepared,
      line: &Line,
      at: usize,
      jumbo: bool,
      note: Option<&str>,
   ) -> Option<RawDiv> {
      let b = self.b;
      let mut look = Look::base(self.base);
      look.weight = self.weight.or(look.weight);
      match line.kind {
         LineKind::Heading(level) => {
            look.px = match level {
               1 => 24.0,
               2 => 20.0,
               _ => 16.0,
            };
            look.line = look.px * 1.375;
            look.weight = Some(BOLD);
         },
         LineKind::Subtext => {
            look.px = 13.0;
            look.line = 18.0;
            look.color = self.palette.muted;
         },
         LineKind::Text => {},
      }
      if line.spans.is_empty() && note.is_none() {
         return self.text(" ", &look, false);
      }
      // A line of one plain run wraps inside one element.
      let dress = prepared.dress.as_ref();
      if line.bullet == 0
         && !self.centred
         && note.is_none()
         && dress.is_none()
         && let [
            Span {
               item: Item::Text(text),
               style,
            },
         ] = &line.spans[..]
         && style.is_plain()
      {
         return self.text(text, &look, true);
      }
      let mut row = b.raw_div();
      b.style_div(&mut row, |s| {
         s.set(s.at.display, 1);
         s.set(s.at.flex_wrap, FLEX_WRAP);
         s.set(s.at.align_items, ALIGN_CENTER);
         if self.centred {
            s.set(s.at.justify_content, JUSTIFY_CENTER);
         }
      });
      if line.bullet > 0 {
         let indent = f32::from(line.bullet - 1) * 20.0;
         if let Some(mut marker) = self.text("\u{2022}\u{a0}\u{a0}", &look, false) {
            b.style_div(&mut marker, |s| s.length(s.at.padding[3], gpui_px(indent + 4.0)));
            row = b.push_div(row, marker);
         }
      }
      for (n, span) in line.spans.iter().enumerate() {
         let piece = dress.and_then(|dress| dress.piece(at, n));
         if let Some(piece) = piece
            && matches!(&span.item, Item::Text(text) if text.is_empty())
         {
            let chip = dress.and_then(|dress| dress.chip);
            row = self.icons(piece, &look, chip, row);
            continue;
         }
         row = self.span(prepared, span, &look, jumbo, (at, n), piece, row);
      }
      if let Some(note) = note.and_then(|note| self.note(note)) {
         row = b.push_div(row, note);
      }
      Some(row)
   }

   /// Adds the icons in front of `piece` to `row`, a line of `look`.
   fn icons(
      &self,
      piece: &PieceDress,
      look: &Look,
      chip: Option<phoenix_runtime::Chip>,
      row: RawDiv,
   ) -> RawDiv {
      let b = self.b;
      let shown = super::Piece {
         text:  String::new(),
         color: piece.color(),
         theme: None,
         icons: piece.icons.clone(),
         press: None,
         tag:   false,
         badge: false,
         owner: None,
         tip:   piece.tip.clone(),
         slant: super::Slant::default(),
      };
      // An icon is as tall as the line's letters.
      let (size, gap) = chip.map_or_else(
         || (look.px * self.scale, self.size(4.0)),
         |chip| (super::icon_font_px(f32::from(chip.icon)), (b.size)(f32::from(chip.gap))),
      );
      let mut holder = super::inline_row(b, &[shown], size);
      b.style_div(&mut holder, |s| {
         s.float(s.at.flex_shrink, 0.0);
         s.length(s.at.padding[1], gap);
      });
      self.pressable(&mut holder, Some(piece));
      b.push_div(row, holder)
   }

   /// Has a press on `drawn` report `piece`, when it can be pressed.
   fn pressable(&self, drawn: &mut RawDiv, piece: Option<&PieceDress>) {
      if let Some(press) = piece.and_then(|piece| piece.press.as_deref())
         && crate::double_click::listen_piece(drawn, press)
      {
         self.b.style_div(drawn, |s| s.set(s.at.mouse_cursor, CURSOR_POINTING_HAND));
      }
   }

   /// Adds `span` of `dress` to `row`.
   #[expect(clippy::too_many_arguments, reason = "one span and where it goes")]
   #[allow(clippy::too_many_lines, reason = "one arm for each kind of span")]
   fn span(
      &self,
      prepared: &Prepared,
      span: &Span,
      line_look: &Look,
      jumbo: bool,
      (line, n): (usize, usize),
      dress: Option<&PieceDress>,
      mut row: RawDiv,
   ) -> RawDiv {
      let b = self.b;
      let marks = span.style;
      let mut line_look = *line_look;
      if let Some(dress) = dress {
         if dress.italic {
            line_look.marks = line_look.marks.with(Marks::ITALIC);
         }
         if let Some(argb) = dress.color() {
            line_look.color = argb_to_hsla(argb);
         }
      }
      let look = line_look.marked(marks, &self.palette);
      let spoiler = marks.has(Marks::SPOILER).then(|| {
         let key = prepared.spoiler_key(self.message, line, n);
         (key, crate::markup::revealed(key))
      });
      // Hidden spoilers keep their size, in a box of their color.
      let look = match spoiler {
         Some((_, false)) => {
            Look {
               color: [0.0; 4],
               ..look
            }
         },
         _ => look,
      };
      let mut pieces = Vec::new();
      match &span.item {
         Item::Text(text) if marks.has(Marks::CODE) => {
            if let Some(mut code) = self.text(text, &look, false) {
               let bg = self.palette.code_bg;
               b.style_div(&mut code, |s| {
                  s.solid_background(bg);
                  s.lengths(&s.at.corner_radii, gpui_px(4.0));
                  s.pad_xy(3.0, 0.0);
               });
               pieces.push(code);
            }
         },
         Item::Text(text) if spoiler.is_some() => pieces.extend(self.text(text, &look, false)),
         Item::Text(text) => {
            pieces.extend(words(text).filter_map(|word| self.word(word, &look)));
         },
         Item::Mention(mention) => pieces.extend(self.mention(prepared, *mention, &look, spoiler)),
         Item::Time { secs, style } => {
            let shown = crate::markup::clock().format(*secs, *style, crate::markup::now());
            pieces.extend(self.time(&shown, &look, spoiler));
         },
         Item::Command(name) => {
            let (fg, bg) = (self.palette.mention_fg, self.palette.mention_bg);
            pieces.extend(self.pill(&format!("/{name}"), &look, fg, bg, spoiler));
         },
         Item::Page(name) => {
            let (fg, bg) = (self.palette.mention_fg, self.palette.mention_bg);
            pieces.extend(self.pill(name, &look, fg, bg, spoiler));
         },
         Item::Emoji(emoji) => {
            let px = if jumbo { JUMBO_PX } else { EMOJI_PX };
            match emoji {
               Emoji::Custom { name, .. } => {
                  let shown = emoji
                     .url(if jumbo { 96 } else { 48 })
                     .filter(|_| !matches!(spoiler, Some((_, false))))
                     .and_then(|url| {
                        super::image_sized(&url, self.size(px), self.size(px), super::gpui_px(0.0))
                     });
                  match shown {
                     Some(mut image) => {
                        let mut holder = b.raw_div();
                        b.style_div(&mut holder, |s| {
                           s.float(s.at.flex_shrink, 0.0);
                           s.pad_xy(1.0, 0.0);
                           if self.shade < 1.0 {
                              s.float(s.at.opacity, self.shade);
                           }
                        });
                        if b.push_any(&mut holder, &mut image) {
                           pieces.push(self.washed(holder, dress));
                        }
                     },
                     None => pieces.extend(self.text(&format!(":{name}:"), &look, false)),
                  }
               },
               Emoji::Unicode(text) => {
                  let big = Look {
                     px,
                     line: px.max(look.line),
                     ..look
                  };
                  pieces.extend(
                     self
                        .text(text, &big, false)
                        .map(|drawn| self.washed(drawn, dress)),
                  );
               },
            }
         },
      }
      for (word, mut piece) in pieces.into_iter().enumerate() {
         if let Some((key, open)) = spoiler {
            self.spoiler_box(&mut piece, key, open);
         }
         self.pressable(&mut piece, dress);
         let tip = dress.and_then(|dress| Some(dress.tip.as_ref()?.part(word)));
         row = super::push_tipped(b, row, piece, tip.as_ref());
      }
      row
   }

   /// `emoji` under the color of `dress`, when that washes over emojis.
   fn washed(&self, emoji: RawDiv, dress: Option<&PieceDress>) -> RawDiv {
      const POSITION_RELATIVE: u8 = 0;
      let b = self.b;
      let Some([h, s, l, _]) = dress
         .filter(|dress| dress.wash)
         .and_then(PieceDress::color)
         .map(argb_to_hsla)
      else {
         return emoji;
      };
      let mut emoji = emoji;
      b.style_div(&mut emoji, |style| style.set(style.at.position, POSITION_RELATIVE));
      let mut wash = b.raw_div();
      b.style_div(&mut wash, |style| {
         style.set(style.at.position, super::POSITION_ABSOLUTE);
         style.lengths(&style.at.inset, gpui_px(0.0));
         style.lengths(&style.at.corner_radii, gpui_px(3.0));
         style.solid_background(shaded([h, s, l, 0.6], self.shade));
      });
      b.push_div(emoji, wash)
   }

   /// `mention` as a pill, which opens a user's profile on a press.
   fn mention(
      &self,
      prepared: &Prepared,
      mention: Mention,
      look: &Look,
      spoiler: Option<(u64, bool)>,
   ) -> Option<RawDiv> {
      static PRESS: RcFnVtbl = RcFnVtbl::zst(mention_press as *const c_void);
      let label = prepared.names.label(mention);
      let (fg, bg) = prepared.names.color(mention).map_or(
         (self.palette.mention_fg, self.palette.mention_bg),
         |rgb| {
            let hsla = argb_to_hsla(0xFF00_0000 | rgb);
            (hsla, [hsla[0], hsla[1], hsla[2], 0.1])
         },
      );
      let mut pill = self.pill(&label, look, fg, bg, spoiler)?;
      if let Mention::User(id) = mention
         && !matches!(spoiler, Some((_, false)))
      {
         self.b.style_div(&mut pill, |s| s.set(s.at.mouse_cursor, CURSOR_POINTING_HAND));
         let data = ptr::with_exposed_provenance_mut::<u8>(usize::try_from(id).unwrap_or(1));
         crate::modal::listen_mouse_down(&mut pill, data, &PRESS);
      }
      Some(pill)
   }

   /// Draws `piece` inside a spoiler: a box hiding it until pressed, then a
   /// faint one behind it.
   fn spoiler_box(&self, piece: &mut RawDiv, key: u64, open: bool) {
      static PRESS: RcFnVtbl = RcFnVtbl::zst(spoiler_press as *const c_void);
      let bg = if open {
         self.palette.spoiler_revealed
      } else {
         self.palette.spoiler_hidden
      };
      self.b.style_div(piece, |s| {
         s.solid_background(bg);
         s.lengths(&s.at.corner_radii, gpui_px(4.0));
         if !open {
            s.set(s.at.mouse_cursor, CURSOR_POINTING_HAND);
         }
      });
      if !open {
         let data = ptr::with_exposed_provenance_mut::<u8>(usize::try_from(key).unwrap_or(1));
         crate::modal::listen_mouse_down(piece, data, &PRESS);
      }
   }

   /// A date in its box, or as plain words that wrap where the text is centred.
   fn time(&self, shown: &str, look: &Look, spoiler: Option<(u64, bool)>) -> Vec<RawDiv> {
      if self.centred && spoiler.is_none() {
         return words(shown).filter_map(|word| self.word(word, look)).collect();
      }
      let bg = self.palette.code_bg;
      self
         .pill(shown, look, look.color, bg, spoiler)
         .into_iter()
         .collect()
   }

   /// `label` in a rounded box like Discord's mentions.
   fn pill(
      &self,
      label: &str,
      look: &Look,
      fg: [f32; 4],
      bg: [f32; 4],
      spoiler: Option<(u64, bool)>,
   ) -> Option<RawDiv> {
      let hidden = matches!(spoiler, Some((_, false)));
      let look = Look {
         color: if hidden { [0.0; 4] } else { fg },
         weight: Some(look.weight.unwrap_or(MEDIUM).max(MEDIUM)),
         ..*look
      };
      let mut pill = self.text(label, &look, false)?;
      if !hidden {
         self.b.style_div(&mut pill, |s| {
            s.solid_background(bg);
            s.lengths(&s.at.corner_radii, gpui_px(3.0));
            s.pad_xy(2.0, 0.0);
         });
      }
      Some(pill)
   }

   /// One word of a wrapping row, never wider than the row.
   fn word(&self, word: &str, look: &Look) -> Option<RawDiv> {
      let long = word.chars().count() >= LONG_WORD;
      let mut drawn = self.text(word, look, long)?;
      if long {
         self.b.style_div(&mut drawn, |s| {
            s.length(s.at.min_size[0], gpui_px(0.0));
            s.length(s.at.max_size[0], super::W_FULL);
         });
      }
      Some(drawn)
   }

   /// `text` in `look` as a `Div`. Unless it may `wrap`, it keeps its width
   /// and stays on one line.
   fn text(&self, text: &str, look: &Look, wrap: bool) -> Option<RawDiv> {
      let b = self.b;
      let str_into_any = b.sym.str_into_any?;
      let mut div = b.raw_div();
      let look = Look {
         color: shaded(look.color, self.shade),
         ..*look
      };
      b.style_div(&mut div, |s| {
         look.apply(s, |px| self.size(px));
         if !wrap {
            s.float(s.at.flex_shrink, 0.0);
            s.set(s.at.white_space, WHITE_SPACE_NOWRAP);
         }
      });
      let mut ss = SharedString::from_str(text);
      // SAFETY: moves the `SharedString` into a 32-byte `AnyElement`.
      let mut any = unsafe {
         let mut out = MaybeUninit::<RawAnyElement>::uninit();
         str_into_any(out.as_mut_ptr(), &raw mut ss);
         out.assume_init()
      };
      b.push_any(&mut div, &mut any).then_some(div)
   }
}

/// `text` cut after each run of whitespace, so a wrapping row breaks between
/// words and keeps the spaces.
fn words(text: &str) -> impl Iterator<Item = &str> {
   let mut rest = text;
   std::iter::from_fn(move || {
      if rest.is_empty() {
         return None;
      }
      let word_end = rest.find(char::is_whitespace).unwrap_or(rest.len());
      let end = rest[word_end..]
         .find(|c: char| !c.is_whitespace())
         .map_or(rest.len(), |gap| word_end + gap);
      let (word, after) = rest.split_at(end);
      rest = after;
      Some(word)
   })
}

/// Rust ABI like the `Fn::call` slot it fills, see `gpui::element_press`.
unsafe fn spoiler_press(
   data: *const u8,
   _event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   _app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase == crate::modal::PHASE_BUBBLE && crate::modal::hovered(hitbox, window) {
         crate::markup::reveal(data.addr() as u64);
         crate::accessories::redraw();
      }
   });
}

/// Rust ABI like the `Fn::call` slot it fills, see `gpui::element_press`.
unsafe fn mention_press(
   data: *const u8,
   _event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   _app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase == crate::modal::PHASE_BUBBLE && crate::modal::hovered(hitbox, window) {
         crate::open_profile(data.addr() as u64);
      }
   });
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn shading_dims_each_channel() {
      let red = argb_to_hsla(0xFFF4_7068);
      let dimmed = phoenix_themes::Color::from_hsla(phoenix_themes::Hsla {
         h: red[0],
         s: shaded(red, 0.5)[1],
         l: shaded(red, 0.5)[2],
         a: 1.0,
      });
      assert_eq!([dimmed.r, dimmed.g, dimmed.b], [122, 56, 52]);
      assert_eq!(shaded(red, 1.0), red);
   }

   #[test]
   fn words_keep_their_spaces() {
      assert_eq!(words("a bc  d ").collect::<Vec<_>>(), ["a ", "bc  ", "d "]);
      assert_eq!(words("  lead").collect::<Vec<_>>(), ["  ", "lead"]);
      assert_eq!(words("").count(), 0);
   }
}
