//! Tables in messages, drawn as tables.
//!
//! The host says what each message on screen reads. One with a table in it is
//! answered with its text cut up around the tables, which the host draws.

use std::cell::RefCell;

use sunbird::plugin::{
   json::Value,
   log::{
      Level,
      write,
   },
   surfaces::{
      Listener,
      call,
      listen,
   },
};
use sunbird_sdk::{
   MessageBodyKind,
   MessageBodyOp,
   Surface,
};

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "hideToggle",
      title = "Hide Toggle",
      description = "Hide the Table/Raw toggle and always show rendered tables.",
      default = true
   )]
   hide_toggle: bool,
}

const DRAWN: u32 = 0;

thread_local! {
   static LISTENER: RefCell<Option<Listener>> = const { RefCell::new(None) };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Align {
   None,
   Left,
   Center,
   Right,
}

struct Table {
   header:     Vec<String>,
   alignments: Vec<Align>,
   rows:       Vec<Vec<String>>,
}

fn is_escaped_at(chars: &[char], index: usize) -> bool {
   chars[..index]
      .iter()
      .rev()
      .take_while(|&&c| c == '\\')
      .count()
      % 2
      == 1
}

fn has_unescaped_delimiter(line: &str) -> bool {
   let chars: Vec<char> = line.chars().collect();
   (0..chars.len()).any(|i| chars[i] == '|' && !is_escaped_at(&chars, i))
}

fn has_escaped_delimiters(line: &str) -> bool {
   let chars: Vec<char> = line.chars().collect();
   (0..chars.len())
      .filter(|&i| chars[i] == '|' && is_escaped_at(&chars, i))
      .nth(1)
      .is_some()
}

fn is_indented_code(line: &str) -> bool {
   line.starts_with("    ") || line.starts_with('\t')
}

/// The fence character and run length when `line` opens or closes a code fence.
fn fence(line: &str) -> Option<(char, usize)> {
   let spaces = line.chars().take_while(|&c| c == ' ').count();
   if spaces > 3 {
      return None;
   }
   let rest = &line[spaces..];
   let first = rest.chars().next().filter(|&c| c == '`' || c == '~')?;
   let run = rest.chars().take_while(|&c| c == first).count();
   (run >= 3).then_some((first, run))
}

fn can_be_table_line(line: &str) -> bool {
   !line.trim().is_empty()
      && !is_indented_code(line)
      && fence(line).is_none()
      && (has_unescaped_delimiter(line) || has_escaped_delimiters(line))
}

fn strip_outer_pipes(line: &str) -> String {
   let chars: Vec<char> = line.trim().chars().collect();
   let mut start = 0;
   let mut end = chars.len();
   if chars.first() == Some(&'|') {
      start += 1;
   }
   if end > start && chars[end - 1] == '|' && !is_escaped_at(&chars, end - 1) {
      end -= 1;
   }
   chars[start..end].iter().collect()
}

fn has_outer_pipes(line: &str) -> bool {
   let trimmed = line.trim();
   (trimmed.starts_with('|') || trimmed.starts_with("\\|"))
      && (trimmed.ends_with('|') || trimmed.ends_with("\\|"))
}

fn split_row(line: &str) -> Vec<String> {
   let source = if has_unescaped_delimiter(line) {
      line.to_owned()
   } else {
      line.replace("\\|", "|")
   };
   let row: Vec<char> = strip_outer_pipes(&source).chars().collect();
   let mut cells = Vec::new();
   let mut current = String::new();
   let mut i = 0;
   while i < row.len() {
      let c = row[i];
      if c == '\\' && row.get(i + 1) == Some(&'|') && !is_escaped_at(&row, i) {
         current.push('|');
         i += 2;
         continue;
      }
      if c == '|' && !is_escaped_at(&row, i) {
         cells.push(current.trim().to_owned());
         current.clear();
      } else {
         current.push(c);
      }
      i += 1;
   }
   cells.push(current.trim().to_owned());
   cells
}

fn parse_alignment(cell: &str) -> Option<Align> {
   let value = cell.trim();
   let left = value.starts_with(':');
   let right = value.len() > 1 && value.ends_with(':');
   let dashes = &value[usize::from(left)..value.len() - usize::from(right)];
   if dashes.len() < 3 || !dashes.chars().all(|c| c == '-') {
      return None;
   }
   Some(match (left, right) {
      (true, true) => Align::Center,
      (true, false) => Align::Left,
      (false, true) => Align::Right,
      (false, false) => Align::None,
   })
}

fn parse_separator(line: &str) -> Option<Vec<Align>> {
   if !can_be_table_line(line) {
      return None;
   }
   let cells = split_row(line);
   if cells.len() < 2 {
      return None;
   }
   cells.iter().map(|cell| parse_alignment(cell)).collect()
}

fn normalise(mut cells: Vec<String>, width: usize) -> Vec<String> {
   cells.resize(width, String::new());
   cells
}

fn is_blank(line: &str) -> bool {
   line.trim().is_empty()
}

fn next_content_line(lines: &[&str], from: usize, fenced: &[bool]) -> Option<usize> {
   for index in from..lines.len() {
      if fenced[index] {
         return None;
      }
      if !is_blank(lines[index]) {
         return Some(index);
      }
   }
   None
}

fn can_continue_at(lines: &[&str], index: Option<usize>, fenced: &[bool]) -> bool {
   let Some(index) = index else {
      return false;
   };
   if fenced[index] {
      return false;
   }
   let line = lines[index];
   if !can_be_table_line(line) || parse_separator(line).is_some() {
      return false;
   }
   index + 1 >= lines.len() || fenced[index + 1] || parse_separator(lines[index + 1]).is_none()
}

fn fence_mask(lines: &[&str]) -> Vec<bool> {
   let mut mask = vec![false; lines.len()];
   let mut open: Option<(char, usize)> = None;
   for (index, line) in lines.iter().enumerate() {
      let Some((fence_char, fence_len)) = open else {
         if let Some(opening) = fence(line) {
            open = Some(opening);
            mask[index] = true;
         }
         continue;
      };
      mask[index] = true;
      let trimmed = line.trim_start();
      let closing = trimmed.chars().take_while(|&c| c == fence_char).count();
      if closing >= fence_len && trimmed[closing * fence_char.len_utf8()..].trim().is_empty() {
         open = None;
      }
   }
   mask
}

fn parse_table_at(lines: &[&str], start: usize, fenced: &[bool]) -> Option<(Table, usize)> {
   if start + 1 >= lines.len() || fenced[start] || fenced[start + 1] {
      return None;
   }
   if !can_be_table_line(lines[start]) || !can_be_table_line(lines[start + 1]) {
      return None;
   }
   let header = split_row(lines[start]);
   if header.len() < 2 {
      return None;
   }
   let alignments = parse_separator(lines[start + 1])?;
   let width = alignments.len();
   let mut rows: Vec<Vec<String>> = Vec::new();
   let mut cursor = start + 2;
   while cursor < lines.len() && !fenced[cursor] {
      let line = lines[cursor];
      if can_be_table_line(line) {
         rows.push(normalise(split_row(line), width));
         cursor += 1;
         continue;
      }
      if let Some(last) = rows.last_mut() {
         let next = next_content_line(lines, cursor + 1, fenced);
         if can_continue_at(lines, next, fenced) {
            if is_blank(line) {
               cursor = next.unwrap_or(cursor + 1);
            } else {
               // Prose between table-looking rows is wrapped text of the last cell.
               let cell = &mut last[width - 1];
               *cell = format!("{cell}\n{}", line.trim()).trim().to_owned();
               cursor += 1;
            }
            continue;
         }
      }
      break;
   }
   while cursor > start + 2 && is_blank(lines[cursor - 1]) {
      cursor -= 1;
   }
   if rows.is_empty() {
      return None;
   }
   Some((
      Table {
         header: normalise(header, width),
         alignments,
         rows,
      },
      cursor,
   ))
}

fn parse_loose_rows_at(lines: &[&str], start: usize, fenced: &[bool]) -> Option<(Table, usize)> {
   if fenced[start] || !can_be_table_line(lines[start]) || !has_outer_pipes(lines[start]) {
      return None;
   }
   let width = split_row(lines[start]).len();
   if width < 3 {
      return None;
   }
   let mut rows = Vec::new();
   let mut cursor = start;
   while cursor < lines.len()
      && !fenced[cursor]
      && can_be_table_line(lines[cursor])
      && has_outer_pipes(lines[cursor])
   {
      let cells = split_row(lines[cursor]);
      if cells.len() < 3 {
         break;
      }
      rows.push(normalise(cells, width));
      cursor += 1;
   }
   if rows.len() < 2 {
      return None;
   }
   Some((
      Table {
         header: Vec::new(),
         alignments: vec![Align::None; width],
         rows,
      },
      cursor,
   ))
}

/// `text` as a JSON string.
fn quoted(text: &str) -> String {
   let mut out = String::with_capacity(text.len() + 2);
   out.push('"');
   for letter in text.chars() {
      match letter {
         '"' => out.push_str("\\\""),
         '\\' => out.push_str("\\\\"),
         '\n' => out.push_str("\\n"),
         letter if letter < ' ' => out.push_str(&format!("\\u{:04x}", u32::from(letter))),
         letter => out.push(letter),
      }
   }
   out.push('"');
   out
}

fn listed(items: impl Iterator<Item = String>) -> String {
   format!("[{}]", items.collect::<Vec<_>>().join(","))
}

fn row(cells: &[String]) -> String {
   listed(cells.iter().map(|cell| quoted(cell)))
}

/// `table`, written as `raw`, as the host takes it.
fn table_block(table: &Table, raw: &str) -> String {
   let align = listed(table.alignments.iter().map(|align| {
      match align {
         Align::None => "null",
         Align::Left => "\"left\"",
         Align::Center => "\"center\"",
         Align::Right => "\"right\"",
      }
      .to_owned()
   }));
   format!(
      "{{\"table\":{{\"header\":{},\"align\":{align},\"rows\":{},\"raw\":{}}}}}",
      row(&table.header),
      listed(table.rows.iter().map(|cells| row(cells))),
      quoted(raw)
   )
}

fn text_block(lines: &[&str]) -> Option<String> {
   let text = lines.join("\n");
   (!text.trim().is_empty()).then(|| format!("{{\"text\":{}}}", quoted(&text)))
}

/// `content` cut up around its tables as the host takes it, or none when it
/// has no table.
fn blocks(content: &str) -> Option<String> {
   if !content.contains('|') {
      return None;
   }
   let lines: Vec<&str> = content
      .split('\n')
      .map(|line| line.trim_end_matches('\r'))
      .collect();
   let fenced = fence_mask(&lines);
   let mut out = Vec::new();
   let mut copied = 0;
   let mut index = 0;
   while index + 1 < lines.len() {
      let parsed = parse_table_at(&lines, index, &fenced)
         .or_else(|| parse_loose_rows_at(&lines, index, &fenced));
      let Some((table, next)) = parsed else {
         index += 1;
         continue;
      };
      out.extend(between(&lines, copied, index));
      out.push(table_block(&table, &lines[index..next].join("\n")));
      copied = next;
      index = next;
   }
   if copied == 0 {
      return None;
   }
   out.extend(between(&lines, copied, lines.len()));
   Some(listed(out.into_iter()))
}

/// The text from line `from` to `to`, which keeps the empty line Discord
/// leaves between a table and what follows it.
fn between(lines: &[&str], from: usize, to: usize) -> Option<String> {
   let mut text = Vec::new();
   if from > 0 {
      text.push("");
   }
   text.extend_from_slice(&lines[from..to]);
   text_block(&text)
}

fn ask(op: MessageBodyOp, args: &str) {
   if let Err(err) = call(Surface::MessageBody.name(), op.name(), args) {
      write(Level::Warn, &format!("{}: {}", op.name(), err.name()));
   }
}

struct MarkdownTables;

#[sunbird_sdk::plugin(
   grants: [surfaces],
   description: "Render GitHub-style markdown tables in Discord messages.",
   min_sunbird: "2026.12.24.0100",
   version: "2.0.0",
   author: "Cindercord",
   platform: "desktop",
   settings: Options,
)]
impl Plugin for MarkdownTables {
   async fn init() -> Result<(), String> {
      let listener = listen(
         DRAWN,
         Surface::MessageBody.name(),
         MessageBodyKind::Drawn.name(),
         "null",
      )
      .map_err(|err| format!("messages are not followed: {}", err.name()))?;
      LISTENER.set(Some(listener));
      Ok(())
   }

   async fn surface_event(_tag: u32, _area: String, _kind: String, payload: String) {
      let Some(payload) = Value::parse(&payload) else {
         return;
      };
      let text = |key: &str| payload.get(key).and_then(|value| value.text());
      if let (Some(message), Some(content)) = (text("message"), text("content"))
         && let Some(blocks) = blocks(&content)
      {
         let toggle = !Options::load().hide_toggle;
         ask(
            MessageBodyOp::Set,
            &format!(
               "{{\"message\":{},\"toggle\":{toggle},\"blocks\":{blocks}}}",
               quoted(&message)
            ),
         );
      }
   }

   async fn setting_changed(_key: OptionsKey, _options: Options) {
      ask(MessageBodyOp::Forget, "{}");
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn text_is_cut_up_around_a_table() {
      assert_eq!(
         blocks("hi\n| a | b |\n|---|---:|\n| 1 | \"2\" |\nbye").as_deref(),
         Some(
            r#"[{"text":"hi"},{"table":{"header":["a","b"],"align":[null,"right"],"rows":[["1","\"2\""]],"raw":"| a | b |\n|---|---:|\n| 1 | \"2\" |"}},{"text":"\nbye"}]"#
         )
      );
   }

   #[test]
   fn text_without_a_table_is_left_alone() {
      assert_eq!(blocks("a | b"), None);
      assert_eq!(blocks("```\n| a | b |\n|---|---|\n| 1 | 2 |\n```"), None);
      assert_eq!(blocks("| a | b |\n|---|---|"), None, "no rows");
   }

   #[test]
   fn rows_alone_make_a_table_without_a_heading() {
      let drawn = blocks("| a | b | c |\n| d | e | f |").expect("a table");
      assert!(drawn.contains(r#""header":[]"#));
      assert!(drawn.contains(r#""rows":[["a","b","c"],["d","e","f"]]"#));
   }
}
