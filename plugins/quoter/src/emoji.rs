//! The emojis of a text, custom ones and Unicode's, taken out of it so each is
//! drawn as a picture among the letters.

use std::collections::HashMap;

use crate::{
   canvas::{
      Canvas,
      Picture,
      Rgb,
   },
   font::{
      Pen,
      download,
   },
   sunbird::plugin::{
      files::draw_emoji,
      regex::{
         Pattern,
         PatternFlags,
      },
   },
};

const CUSTOM: &str = r"<a?:(\w+):(\d+)>";
const SCALE: f32 = 1.15;
const RISE: f32 = 0.85;
/// How large the system's emojis are drawn, for the largest text.
const SIDE: u32 = 128;
/// The first of the characters that stand for a text's emojis, in the plane
/// kept for private use.
const FIRST: u32 = 0xF_0000;
const LAST: u32 = 0xF_FFFD;
const MISSING: &str = "\u{25A1}";

#[derive(Clone, PartialEq, Eq, Hash)]
enum Emoji {
   Custom(u64),
   Unicode(String),
}

/// An emoji's picture, with its width and how far it reaches over the
/// baseline as shares of the text's size.
struct Drawn {
   picture: Picture,
   width:   f32,
   rise:    f32,
}

/// The emojis drawn so far. None for one that can't be had.
#[derive(Default)]
pub struct Emojis {
   known: HashMap<Emoji, Option<Drawn>>,
   /// What the characters from [`FIRST`] on stand for.
   used:  Vec<Emoji>,
}

const fn regional(c: char) -> bool {
   matches!(c, '\u{1F1E6}'..='\u{1F1FF}')
}

/// Drawn as an emoji unless something says otherwise.
const fn colorful(c: char) -> bool {
   matches!(
      c,
      '\u{231A}' | '\u{231B}' | '\u{23E9}'..='\u{23EC}' | '\u{23F0}' | '\u{23F3}'
         | '\u{25FD}' | '\u{25FE}' | '\u{2614}' | '\u{2615}' | '\u{2648}'..='\u{2653}'
         | '\u{267F}' | '\u{2693}' | '\u{26A1}' | '\u{26AA}' | '\u{26AB}' | '\u{26BD}'
         | '\u{26BE}' | '\u{26C4}' | '\u{26C5}' | '\u{26CE}' | '\u{26D4}' | '\u{26EA}'
         | '\u{26F2}' | '\u{26F3}' | '\u{26F5}' | '\u{26FA}' | '\u{26FD}' | '\u{2705}'
         | '\u{270A}' | '\u{270B}' | '\u{2728}' | '\u{274C}' | '\u{274E}'
         | '\u{2753}'..='\u{2755}' | '\u{2757}' | '\u{2795}'..='\u{2797}' | '\u{27B0}'
         | '\u{27BF}' | '\u{2B1B}' | '\u{2B1C}' | '\u{2B50}' | '\u{2B55}'
         | '\u{1F004}' | '\u{1F0CF}' | '\u{1F18E}' | '\u{1F191}'..='\u{1F19A}'
         | '\u{1F1E6}'..='\u{1F1FF}' | '\u{1F201}' | '\u{1F21A}' | '\u{1F22F}'
         | '\u{1F232}'..='\u{1F236}' | '\u{1F238}'..='\u{1F23A}' | '\u{1F250}'
         | '\u{1F251}' | '\u{1F300}'..='\u{1F64F}' | '\u{1F680}'..='\u{1F6FF}'
         | '\u{1F7E0}'..='\u{1F7F0}' | '\u{1F900}'..='\u{1FAFF}'
   )
}

/// How many bytes of `text` the emoji at its start takes, 0 without one there.
pub fn leading(text: &str) -> usize {
   const SHOWN: char = '\u{FE0F}';
   const KEY: char = '\u{20E3}';
   const JOINER: char = '\u{200D}';

   let mut chars = text.char_indices().peekable();
   let mut end = 0;
   loop {
      let Some((_, base)) = chars.next() else {
         return end;
      };
      let mut own = base.len_utf8();
      let mut emoji = colorful(base);
      if regional(base) {
         if let Some((_, second)) = chars.next_if(|&(_, c)| regional(c)) {
            own += second.len_utf8();
         }
      } else {
         while let Some((_, part)) = chars.next_if(|&(_, c)| {
            matches!(c, SHOWN | KEY | '\u{1F3FB}'..='\u{1F3FF}' | '\u{E0020}'..='\u{E007F}')
         }) {
            own += part.len_utf8();
            // A digit alone stays one unless it is a key.
            emoji |= part == KEY || part == SHOWN && !base.is_ascii();
         }
      }
      if !emoji {
         return end;
      }
      end = end.max(text.len() - text[end..].len() + own);
      let Some((at, _)) = chars.next_if(|&(_, c)| c == JOINER) else {
         return end;
      };
      let after = at + JOINER.len_utf8();
      let joined = match text[after..].chars().next() {
         // Signs like the heart and the hands join without a mark of their own.
         Some(next) if colorful(next) || matches!(next, '\u{2190}'..='\u{2BFF}') => true,
         _ => false,
      };
      if !joined {
         return end;
      }
      end = after;
   }
}

impl Emojis {
   /// `text` with one character for each of its emojis, which are drawn now
   /// unless they were before.
   pub async fn take(&mut self, text: &str) -> String {
      let mut plain = String::new();
      let mut from = 0;
      if let Ok(pattern) = Pattern::parse(CUSTOM, PatternFlags::GLOBAL) {
         for found in pattern.find(text) {
            let (start, end) = (found.whole.start as usize, found.whole.end as usize);
            let id = text
               .get(start..end)
               .and_then(|emoji| emoji.trim_end_matches('>').rsplit(':').next())
               .and_then(|id| id.parse().ok());
            let (Some(id), Some(before)) = (id, text.get(from..start)) else {
               continue;
            };
            self.take_unicode(before, &mut plain).await;
            let stand_in = self.stand_in(Emoji::Custom(id)).await;
            plain.push(stand_in);
            from = end;
         }
      }
      self
         .take_unicode(text.get(from..).unwrap_or_default(), &mut plain)
         .await;
      plain
   }

   async fn take_unicode(&mut self, text: &str, plain: &mut String) {
      let mut rest = text;
      while let Some(c) = rest.chars().next() {
         let emoji = leading(rest);
         if emoji > 0 {
            let stand_in = self.stand_in(Emoji::Unicode(rest[..emoji].to_owned())).await;
            plain.push(stand_in);
            rest = &rest[emoji..];
         } else {
            // One that would pass for an emoji of ours has no glyph anyway.
            plain.push(if (FIRST..=LAST).contains(&u32::from(c)) { '\u{25A1}' } else { c });
            rest = &rest[c.len_utf8()..];
         }
      }
   }

   async fn stand_in(&mut self, emoji: Emoji) -> char {
      if !self.known.contains_key(&emoji) {
         let drawn = draw(&emoji).await;
         self.known.insert(emoji.clone(), drawn);
      }
      let at = self
         .used
         .iter()
         .position(|known| *known == emoji)
         .unwrap_or_else(|| {
            self.used.push(emoji);
            self.used.len() - 1
         });
      u32::try_from(at)
         .ok()
         .map(|at| FIRST + at)
         .filter(|&stand_in| stand_in <= LAST)
         .and_then(char::from_u32)
         .unwrap_or('\u{25A1}')
   }

   fn of(&self, c: char) -> Option<(&Emoji, Option<&Drawn>)> {
      let at = u32::from(c).checked_sub(FIRST)?;
      let emoji = self.used.get(at as usize)?;
      Some((emoji, self.known.get(emoji)?.as_ref()))
   }

   pub fn measure(&self, pen: &Pen<'_>, text: &str) -> f32 {
      self.lay_out(pen, text, |_| {})
   }

   /// Writes `text` from `x` on the baseline `y`.
   pub fn write(&self, canvas: &mut Canvas, pen: &Pen<'_>, text: &str, x: f32, y: f32, color: Rgb) {
      self.lay_out(pen, text, |(piece, at)| {
         match piece {
            Piece::Text(text) => drop(pen.write(canvas, text, x + at, y, color)),
            Piece::Emoji(drawn) => {
               canvas.draw(
                  &drawn.picture,
                  x + at,
                  y - drawn.rise * pen.size,
                  drawn.width * pen.size,
               );
            },
         }
      });
   }

   /// Hands `place` the pieces of `text` with where they start, and answers
   /// how wide they are together.
   fn lay_out(&self, pen: &Pen<'_>, text: &str, mut place: impl FnMut((Piece<'_>, f32))) -> f32 {
      let mut at = 0.0;
      let letters = |text: &str, at: &mut f32, place: &mut dyn FnMut((Piece<'_>, f32))| {
         if !text.is_empty() {
            place((Piece::Text(text), *at));
            *at += pen.measure(text);
         }
      };
      let mut from = 0;
      for (index, c) in text.char_indices() {
         let Some((emoji, drawn)) = self.of(c) else {
            continue;
         };
         letters(&text[from..index], &mut at, &mut place);
         from = index + c.len_utf8();
         match (emoji, drawn) {
            (_, Some(drawn)) => {
               place((Piece::Emoji(drawn), at));
               at += drawn.width * pen.size;
            },
            (Emoji::Custom(_), None) => {
               place((Piece::Text(MISSING), at));
               at += SCALE * pen.size;
            },
            (Emoji::Unicode(_), None) => letters(MISSING, &mut at, &mut place),
         }
      }
      letters(&text[from..], &mut at, &mut place);
      at
   }
}

enum Piece<'a> {
   Text(&'a str),
   Emoji(&'a Drawn),
}

async fn draw(emoji: &Emoji) -> Option<Drawn> {
   match emoji {
      Emoji::Custom(id) => {
         let url = format!("https://cdn.discordapp.com/emojis/{id}.png?size=96");
         Some(Drawn {
            picture: Picture::decode(&download(url).await.ok()?).ok()?,
            width:   SCALE,
            rise:    SCALE * RISE,
         })
      },
      Emoji::Unicode(emoji) => {
         let drawn = draw_emoji(emoji.clone(), SIDE).await.ok()?;
         Some(Drawn {
            picture: Picture::decode(&drawn.png).ok()?,
            width:   drawn.width,
            rise:    drawn.baseline,
         })
      },
   }
}
