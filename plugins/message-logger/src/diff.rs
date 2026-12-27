//! What an edit changed, word by word, written into the earlier version as
//! text.

/// Table cells a comparison may take, the original's limit.
const CELLS_MAX: usize = 250_000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
   Both,
   Old,
   New,
}

/// Where the piece `text` starts with ends: a mention, emoji or timestamp, a
/// link, a word, or one character.
fn piece(text: &str) -> usize {
   if text.starts_with('<')
      && let Some(end) = text.find(['>', ' ', '\n'])
      && text[end..].starts_with('>')
   {
      return end + 1;
   }
   if text.starts_with("https://") || text.starts_with("http://") {
      return text
         .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>'))
         .unwrap_or(text.len());
   }
   let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '\'' | '\u{2019}');
   match text.find(|c: char| !word(c)) {
      Some(0) => text.chars().next().map_or(0, char::len_utf8),
      Some(end) => end,
      None => text.len(),
   }
}

fn pieces(mut text: &str) -> Vec<&str> {
   let mut found = Vec::new();
   while !text.is_empty() {
      let (head, rest) = text.split_at(piece(text));
      found.push(head);
      text = rest;
   }
   found
}

/// The pieces of both texts in order, by their longest common run. `None` when
/// they are too long to compare.
fn compare<'a>(old: &'a str, new: &'a str) -> Option<Vec<(Side, &'a str)>> {
   let (old, new) = (pieces(old), pieces(new));
   let width = new.len() + 1;
   let cells = width.checked_mul(old.len() + 1)?;
   if cells > CELLS_MAX {
      return None;
   }
   let mut common = vec![0_u32; cells];
   for row in (0..old.len()).rev() {
      for column in (0..new.len()).rev() {
         common[row * width + column] = if old[row] == new[column] {
            common[(row + 1) * width + column + 1] + 1
         } else {
            common[(row + 1) * width + column].max(common[row * width + column + 1])
         };
      }
   }
   let (mut row, mut column) = (0, 0);
   let mut found = Vec::with_capacity(old.len().max(new.len()));
   while row < old.len() || column < new.len() {
      if row < old.len() && column < new.len() && old[row] == new[column] {
         found.push((Side::Both, old[row]));
         row += 1;
         column += 1;
      } else if column == new.len()
         || (row < old.len()
            && common[(row + 1) * width + column] >= common[row * width + column + 1])
      {
         found.push((Side::Old, old[row]));
         row += 1;
      } else {
         found.push((Side::New, new[column]));
         column += 1;
      }
   }
   Some(found)
}

/// Writes one change, what it took out before what it put in.
fn flush(removed: &mut String, added: &mut String, out: &mut String) {
   for (text, [open, close]) in [(removed, ["[-", "-]"]), (added, ["{+", "+}"])] {
      if !text.is_empty() {
         out.push_str(open);
         out.push_str(text);
         out.push_str(close);
         text.clear();
      }
   }
}

/// The text `only` one of the two compared had, with its own pieces marked.
fn side(parts: &[(Side, &str)], only: Side) -> String {
   let (mut removed, mut added) = (String::new(), String::new());
   let mut out = String::new();
   for &(side, text) in parts {
      if side == Side::Both {
         flush(&mut removed, &mut added, &mut out);
         out.push_str(text);
      } else if side == only {
         if only == Side::Old {
            removed.push_str(text);
         } else {
            added.push_str(text);
         }
      }
   }
   flush(&mut removed, &mut added, &mut out);
   out
}

/// `old` with what `new` took out as `[-text-]`. `None` as for `marked`.
pub fn taken_out(old: &str, new: &str) -> Option<String> {
   if old == new {
      return None;
   }
   Some(side(&compare(old, new)?, Side::Old))
}

/// `old` with what `new` took out as `[-text-]`, then on a line of its own `new`
/// with what it put in as `{+text+}`, each only when it has any. `None` as for
/// `marked`.
pub fn separated(old: &str, new: &str) -> Option<String> {
   if old == new {
      return None;
   }
   let parts = compare(old, new)?;
   let texts = [side(&parts, Side::Old), side(&parts, Side::New)]
      .into_iter()
      .filter(|text| !text.is_empty())
      .collect::<Vec<_>>();
   Some(texts.join("\n"))
}

/// `old` with what `new` took out as `[-text-]` and what it put in as
/// `{+text+}`. `None` when nothing changed or there is too much to compare.
pub fn marked(old: &str, new: &str) -> Option<String> {
   if old == new {
      return None;
   }
   let parts = compare(old, new)?;
   let mut out = String::with_capacity(old.len() + new.len());
   let (mut removed, mut added) = (String::new(), String::new());
   for (at, &(side, text)) in parts.iter().enumerate() {
      match side {
         Side::Old => removed.push_str(text),
         Side::New => added.push_str(text),
         // A space between two changed words belongs to the change.
         Side::Both
            if text == " "
               && !(removed.is_empty() && added.is_empty())
               && parts
                  .get(at + 1)
                  .is_some_and(|(next, _)| *next != Side::Both) =>
         {
            removed.push_str(text);
            added.push_str(text);
         },
         Side::Both => {
            flush(&mut removed, &mut added, &mut out);
            out.push_str(text);
         },
      }
   }
   flush(&mut removed, &mut added, &mut out);
   Some(out)
}
