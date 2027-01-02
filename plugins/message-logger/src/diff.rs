//! What an edit changed, word by word, as Vencord's logger compares two
//! versions: by the heaviest run of tokens they share, with words that kept
//! more than half of their letters compared letter by letter.

use unicode_segmentation::UnicodeSegmentation;

use crate::markup;

/// Table cells a comparison may take. What is longer counts as replaced whole
/// but for how it starts and ends.
const CELLS_MAX: usize = 250_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
   Both,
   Old,
   New,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
   Word,
   Space,
   Punct,
   Atomic,
}

#[derive(Clone, Copy)]
struct Token<'a> {
   text: &'a str,
   kind: Kind,
}

impl Token<'_> {
   fn weight(self) -> u32 {
      match self.kind {
         Kind::Space | Kind::Punct => 1,
         Kind::Word | Kind::Atomic => {
            let units = self.text.encode_utf16().count();
            u32::try_from(units).unwrap_or(u32::MAX).saturating_mul(4).max(16)
         },
      }
   }
}

/// How long the link `text` starts with is, without the punctuation after it.
fn url(text: &str) -> Option<usize> {
   let scheme = ["https://", "http://"]
      .into_iter()
      .find(|scheme| text.starts_with(scheme))?;
   let end = text
      .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>'))
      .unwrap_or(text.len());
   let unmatched = |url: &str, open: char, close: char| {
      url.matches(open).count() < url.matches(close).count()
   };
   let mut url = &text[..end];
   while let Some(last) = url.chars().next_back() {
      let trims = match last {
         ')' => unmatched(url, '(', ')'),
         ']' => unmatched(url, '[', ']'),
         _ => ".,!?;:'\"".contains(last),
      };
      if !trims {
         break;
      }
      url = &url[..url.len() - last.len_utf8()];
   }
   (url.len() > scheme.len()).then_some(url.len())
}

fn keycap(text: &str) -> Option<usize> {
   let rest = text.strip_prefix(|c: char| c.is_ascii_digit() || matches!(c, '#' | '*'))?;
   let rest = rest.strip_prefix('\u{fe0f}').unwrap_or(rest);
   Some(text.len() - rest.strip_prefix('\u{20e3}')?.len())
}

fn wordy(c: char) -> bool {
   c.is_alphanumeric() || c == '_'
}

/// How long the word `text` starts with is, its accents and the apostrophes
/// inside it included.
fn word(text: &str) -> Option<usize> {
   let first = text.chars().next().filter(|c| wordy(*c))?;
   let mut end = first.len_utf8();
   let mut last = first;
   while let Some(c) = text[end..].chars().next() {
      let after = text[end + c.len_utf8()..].chars().next();
      let joins = c != '\u{200d}'
         && !c.is_ascii()
         && [last, c].iter().collect::<String>().graphemes(true).count() == 1;
      if !(wordy(c) || joins || matches!(c, '\'' | '\u{2019}') && after.is_some_and(wordy)) {
         break;
      }
      last = c;
      end += c.len_utf8();
   }
   Some(end)
}

fn space(text: &str) -> Option<usize> {
   if text.starts_with("\r\n") {
      return Some(2);
   }
   if text.starts_with('\n') {
      return Some(1);
   }
   let end = text
      .find(|c: char| !c.is_whitespace() || matches!(c, '\r' | '\n'))
      .unwrap_or(text.len());
   (end > 0).then_some(end)
}

/// Punctuation outside of ASCII, which a change of a word may take in.
fn punctuation(text: &str) -> bool {
   text.chars().all(|c| {
      matches!(c,
         '\u{a1}' | '\u{a7}' | '\u{ab}' | '\u{b6}' | '\u{b7}' | '\u{bb}' | '\u{bf}'
         | '\u{2010}'..='\u{2027}' | '\u{2030}'..='\u{2043}' | '\u{2045}'..='\u{2051}'
         | '\u{2053}'..='\u{205e}' | '\u{3001}'..='\u{3003}' | '\u{3008}'..='\u{3011}'
         | '\u{3014}'..='\u{301f}' | '\u{30fb}' | '\u{ff01}'..='\u{ff03}'
         | '\u{ff05}'..='\u{ff0a}' | '\u{ff0c}'..='\u{ff0f}' | '\u{ff1a}' | '\u{ff1b}'
         | '\u{ff1f}' | '\u{ff20}' | '\u{ff3b}'..='\u{ff3d}' | '\u{ff5f}'..='\u{ff65}')
   })
}

fn next(text: &str) -> Token<'_> {
   let first = |end: usize, kind: Kind| {
      Token {
         text: &text[..end],
         kind,
      }
   };
   if let Some(end) = markup::token_len(text)
      .or_else(|| url(text))
      .or_else(|| keycap(text))
   {
      return first(end, Kind::Atomic);
   }
   if let Some(end) = word(text) {
      return first(end, Kind::Word);
   }
   if let Some(end) = space(text) {
      return first(end, Kind::Space);
   }
   let shown = text.graphemes(true).next().unwrap_or(text);
   if shown.is_ascii() || punctuation(shown) {
      first(shown.len(), Kind::Punct)
   } else {
      first(shown.len(), Kind::Atomic)
   }
}

fn tokens(mut text: &str) -> Vec<Token<'_>> {
   let mut found = Vec::new();
   while !text.is_empty() {
      let token = next(text);
      text = &text[token.text.len()..];
      found.push(token);
   }
   found
}

/// Both texts' items in order, by the heaviest run they share.
fn compare<T: Copy>(
   old: &[T],
   new: &[T],
   same: impl Fn(T, T) -> bool,
   weight: impl Fn(T) -> u32,
) -> Vec<(Side, T)> {
   let start = old.iter().zip(new).take_while(|(a, b)| same(**a, **b)).count();
   let end = old[start..]
      .iter()
      .rev()
      .zip(new[start..].iter().rev())
      .take_while(|(a, b)| same(**a, **b))
      .count();
   let (old_mid, new_mid) = (&old[start..old.len() - end], &new[start..new.len() - end]);
   let mut found = old[..start]
      .iter()
      .map(|item| (Side::Both, *item))
      .collect::<Vec<_>>();
   if old_mid.is_empty()
      || new_mid.is_empty()
      || old_mid.len().saturating_mul(new_mid.len()) > CELLS_MAX
   {
      found.extend(old_mid.iter().map(|item| (Side::Old, *item)));
      found.extend(new_mid.iter().map(|item| (Side::New, *item)));
   } else {
      let width = new_mid.len() + 1;
      let mut best = vec![0_u32; width * (old_mid.len() + 1)];
      for (row, a) in (1..).zip(old_mid) {
         for (column, b) in (1..).zip(new_mid) {
            best[row * width + column] = if same(*a, *b) {
               best[(row - 1) * width + column - 1].saturating_add(weight(*a))
            } else {
               best[(row - 1) * width + column].max(best[row * width + column - 1])
            };
         }
      }
      let (mut row, mut column) = (old_mid.len(), new_mid.len());
      let mut back = Vec::with_capacity(row + column);
      while row > 0 || column > 0 {
         if row > 0 && column > 0 && same(old_mid[row - 1], new_mid[column - 1]) {
            row -= 1;
            column -= 1;
            back.push((Side::Both, old_mid[row]));
         } else if column > 0
            && (row == 0
               || best[row * width + column - 1] >= best[(row - 1) * width + column])
         {
            column -= 1;
            back.push((Side::New, new_mid[column]));
         } else {
            row -= 1;
            back.push((Side::Old, old_mid[row]));
         }
      }
      found.extend(back.into_iter().rev());
   }
   found.extend(old[old.len() - end..].iter().map(|item| (Side::Both, *item)));
   found
}

/// A run of text both versions have, or one of them.
pub type Part = (Side, String);

fn push(parts: &mut Vec<Part>, side: Side, text: &str) {
   if text.is_empty() {
      return;
   }
   match parts.last_mut() {
      Some((last, run)) if *last == side => run.push_str(text),
      _ => parts.push((side, text.to_owned())),
   }
}

enum Segment<'a> {
   Same(Vec<Token<'a>>),
   Edit {
      old:     Vec<Token<'a>>,
      new:     Vec<Token<'a>>,
      refined: Option<Vec<Part>>,
   },
}

fn joined(tokens: &[Token<'_>]) -> String {
   tokens.iter().map(|token| token.text).collect()
}

/// A change of words letter by letter, when more than half of the letters
/// stayed.
fn refine(old: &[Token<'_>], new: &[Token<'_>]) -> Option<Vec<Part>> {
   let fits = |tokens: &[Token<'_>]| {
      tokens.iter().any(|token| token.kind == Kind::Word)
         && tokens
            .iter()
            .all(|token| matches!(token.kind, Kind::Word | Kind::Punct))
   };
   if !fits(old) || !fits(new) {
      return None;
   }
   let (old, new) = (joined(old), joined(new));
   let letters = |text: &'_ str| text.graphemes(true).map(str::to_owned).collect::<Vec<_>>();
   let (old, new) = (letters(&old), letters(&new));
   let old = old.iter().map(String::as_str).collect::<Vec<_>>();
   let new = new.iter().map(String::as_str).collect::<Vec<_>>();
   let mut parts = Vec::new();
   let mut kept = 0;
   for (side, letter) in compare(&old, &new, |a, b| a == b, |_| 1) {
      kept += usize::from(side == Side::Both);
      push(&mut parts, side, letter);
   }
   (kept * 2 > old.len().max(new.len())).then_some(parts)
}

/// What stayed, went and came from `old` to `new`, in order.
pub fn parts(old: &str, new: &str) -> Vec<Part> {
   let mut segments = Vec::<Segment<'_>>::new();
   let (old, new) = (tokens(old), tokens(new));
   let compared = compare(&old, &new, |a, b| a.text == b.text, Token::weight);
   for (side, token) in compared {
      match (side, segments.last_mut()) {
         (Side::Both, Some(Segment::Same(same))) => same.push(token),
         (Side::Both, _) => segments.push(Segment::Same(vec![token])),
         (Side::Old, Some(Segment::Edit { old, .. })) => old.push(token),
         (Side::New, Some(Segment::Edit { new, .. })) => new.push(token),
         (Side::Old, _) => {
            segments.push(Segment::Edit {
               old:     vec![token],
               new:     Vec::new(),
               refined: None,
            });
         },
         (Side::New, _) => {
            segments.push(Segment::Edit {
               old:     Vec::new(),
               new:     vec![token],
               refined: None,
            });
         },
      }
   }
   // Two changes with nothing but a space between them are one.
   let mut merged = Vec::<Segment<'_>>::new();
   for mut segment in segments {
      if let Segment::Edit { old, new, refined } = &mut segment {
         *refined = refine(old, new);
         if refined.is_none()
            && let [
               ..,
               Segment::Edit {
                  old: old_before,
                  new: new_before,
                  refined: None,
               },
               Segment::Same(between),
            ] = &mut merged[..]
            && between
               .iter()
               .all(|token| token.kind == Kind::Space && !token.text.contains('\n'))
         {
            old_before.extend(between.iter().copied().chain(old.drain(..)));
            new_before.extend(between.iter().copied().chain(new.drain(..)));
            merged.pop();
            continue;
         }
      }
      merged.push(segment);
   }
   let mut found = Vec::new();
   for segment in merged {
      match segment {
         Segment::Same(same) => push(&mut found, Side::Both, &joined(&same)),
         Segment::Edit {
            refined: Some(refined),
            ..
         } => {
            for (side, text) in refined {
               push(&mut found, side, &text);
            }
         },
         Segment::Edit { old, new, .. } => {
            push(&mut found, Side::Old, &joined(&old));
            push(&mut found, Side::New, &joined(&new));
         },
      }
   }
   found
}

/// `parts` without what only the version `without` had.
pub fn view(parts: &[Part], without: Side) -> Vec<Part> {
   let mut seen = Vec::new();
   for (side, text) in parts.iter().filter(|(side, _)| *side != without) {
      push(&mut seen, *side, text);
   }
   seen
}

fn written(parts: &[Part]) -> String {
   parts
      .iter()
      .map(|(side, text)| {
         match side {
            Side::Both => text.clone(),
            Side::Old => format!("[-{text}-]"),
            Side::New => format!("{{+{text}+}}"),
         }
      })
      .collect()
}

/// `old` with what `new` took out as `[-text-]`, then on a line of its own `new`
/// with what it put in as `{+text+}`, each only when it has any. `None` as for
/// `marked`.
pub fn separated(old: &str, new: &str) -> Option<String> {
   if old == new {
      return None;
   }
   let parts = parts(old, new);
   let texts = [Side::New, Side::Old]
      .into_iter()
      .map(|without| written(&view(&parts, without)))
      .filter(|text| !text.is_empty())
      .collect::<Vec<_>>();
   Some(texts.join("\n"))
}

/// `old` with what `new` took out as `[-text-]` and what it put in as
/// `{+text+}`. `None` when nothing changed.
pub fn marked(old: &str, new: &str) -> Option<String> {
   (old != new).then(|| written(&parts(old, new)))
}
