//! Cutting a text into messages, by the UTF-16 units Discord counts.

use crate::SplitMode;

pub fn length(text: &str) -> usize {
   text.chars().map(char::len_utf16).sum()
}

/// The byte the first `limit` units of `text` end at.
fn cut(text: &str, limit: usize) -> usize {
   let mut units = 0;
   for (at, letter) in text.char_indices() {
      units += letter.len_utf16();
      if units > limit {
         return at;
      }
   }
   text.len()
}

fn split_at(text: &str, limit: usize, mode: SplitMode) -> usize {
   let most = cut(text, limit);
   let after = |boundary: char| {
      text[..most]
         .rfind(boundary)
         .filter(|&at| at > 0)
         .map(|at| at + boundary.len_utf8())
   };
   match mode {
      SplitMode::Characters => None,
      SplitMode::Spaces => after(' '),
      SplitMode::Newlines => after('\n').or_else(|| after(' ')),
   }
   .unwrap_or(most)
}

/// `text` in pieces of at most `limit` units, `limit` being above 1.
pub fn split(text: &str, limit: usize, mode: SplitMode) -> Vec<String> {
   let mut chunks = Vec::new();
   let mut rest = text;
   while length(rest) > limit {
      let (chunk, left) = rest.split_at(split_at(rest, limit, mode));
      chunks.push(chunk.to_owned());
      rest = left;
   }
   if !rest.is_empty() {
      chunks.push(rest.to_owned());
   }
   chunks
}
