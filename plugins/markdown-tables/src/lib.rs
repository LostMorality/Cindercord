use std::cell::RefCell;

use exports::sunbird::plugin::rewrite_handler;
use sunbird::plugin::{
   discord::{
      Interceptor,
      Method,
      Request,
      Response,
      Route,
   },
   discord_write::intercept_responses,
   entities::{
      Body,
      Message,
   },
   gateway::{
      Filter,
      Payload,
      Subscription,
   },
   host::current_user,
   log::{
      Level,
      write,
   },
   rewrite::{
      intercept,
      set_content,
   },
};
use sunbird_sdk::{
   Api,
   Event,
};

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "formatOwn",
      title = "Format own messages",
      description = "Also lay out tables in your own messages. Editing one then starts from the \
                     laid-out code block instead of the table you typed",
      default = false
   )]
   format_own: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Message,
   Response,
}

thread_local! {
   static HOOKS: RefCell<Vec<Subscription>> = const { RefCell::new(Vec::new()) };
   static INTERCEPTORS: RefCell<Vec<Interceptor>> = const { RefCell::new(Vec::new()) };
}

#[derive(Clone, Copy, PartialEq, Eq)]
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

fn pad(text: &str, width: usize, align: Align) -> String {
   let gap = width.saturating_sub(text.chars().count());
   match align {
      Align::Right => format!("{}{text}", " ".repeat(gap)),
      Align::Center => format!("{}{text}{}", " ".repeat(gap / 2), " ".repeat(gap - gap / 2)),
      Align::Left | Align::None => format!("{text}{}", " ".repeat(gap)),
   }
}

/// The table as aligned monospace text in a code block, or none when a cell would close the
/// block early.
fn render(table: &Table) -> Option<String> {
   let flat = |cells: &[String]| -> Vec<String> {
      cells.iter().map(|cell| cell.replace('\n', " ")).collect()
   };
   let header = flat(&table.header);
   let rows: Vec<Vec<String>> = table.rows.iter().map(|row| flat(row)).collect();
   if header.iter().chain(rows.iter().flatten()).any(|cell| cell.contains("```")) {
      return None;
   }
   let width = table.alignments.len();
   let widths: Vec<usize> = (0..width)
      .map(|col| {
         header
            .get(col)
            .into_iter()
            .chain(rows.iter().filter_map(|row| row.get(col)))
            .map(|cell| cell.chars().count())
            .max()
            .unwrap_or(0)
            .max(1)
      })
      .collect();
   let line = |cells: &[String], header: bool| -> String {
      (0..width)
         .map(|col| {
            let align = if header && table.alignments[col] == Align::None {
               Align::Left
            } else {
               table.alignments[col]
            };
            pad(cells.get(col).map_or("", String::as_str), widths[col], align)
         })
         .collect::<Vec<_>>()
         .join(" │ ")
         .trim_end()
         .to_owned()
   };
   let mut out = vec!["```".to_owned()];
   if !header.is_empty() {
      out.push(line(&header, true));
      out.push(
         widths
            .iter()
            .map(|&w| "─".repeat(w))
            .collect::<Vec<_>>()
            .join("─┼─"),
      );
   }
   for row in &rows {
      out.push(line(row, false));
   }
   out.push("```".to_owned());
   Some(out.join("\n"))
}

/// `content` with every table laid out, or none when it has no table.
fn transform(content: &str) -> Option<String> {
   if !content.contains('|') {
      return None;
   }
   let raw: Vec<&str> = content.split('\n').collect();
   let lines: Vec<&str> = raw.iter().map(|line| line.trim_end_matches('\r')).collect();
   let fenced = fence_mask(&lines);
   let mut out: Vec<String> = Vec::new();
   let mut copied = 0;
   let mut changed = false;
   let mut index = 0;
   while index + 1 < lines.len() {
      let parsed = parse_table_at(&lines, index, &fenced)
         .or_else(|| parse_loose_rows_at(&lines, index, &fenced));
      let Some((table, next)) = parsed else {
         index += 1;
         continue;
      };
      let Some(block) = render(&table) else {
         index = next;
         continue;
      };
      out.extend(raw[copied..index].iter().map(|line| (*line).to_owned()));
      out.push(block);
      copied = next;
      index = next;
      changed = true;
   }
   if !changed {
      return None;
   }
   out.extend(raw[copied..].iter().map(|line| (*line).to_owned()));
   Some(out.join("\n"))
}

fn skip_author(author: Option<u64>) -> bool {
   !Options::load().format_own && author.is_some() && author == current_user()
}

fn rewrite_message(message: &Message) {
   if skip_author(message.author().and_then(|author| author.id())) {
      return;
   }
   let Some(laid_out) = message.content().as_deref().and_then(transform) else {
      return;
   };
   if let Err(err) = message.set_content(&laid_out) {
      write(Level::Warn, &format!("rewriting message: {err:?}"));
   }
}

struct MarkdownTables;

#[sunbird_sdk::plugin(
   grants: [rewrite, discord_write],
   description: "Shows GitHub-style markdown tables in messages as aligned columns",
   version: "1.0.0",
   author: "Cindercord",
   tags: Hook,
   settings: Options,
)]
impl Plugin for MarkdownTables {
   async fn init() -> Result<(), String> {
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      HOOKS.set(vec![
         intercept(Hook::Message.into(), Event::MessageCreate.name(), all)?,
         intercept(Hook::Message.into(), Event::MessageUpdate.name(), all)?,
      ]);
      let interceptors = [Api::Messages, Api::Message, Api::Search, Api::Pins]
         .into_iter()
         .map(|api| {
            intercept_responses(Hook::Response.into(), &Route {
               method:   Some(Method::Get),
               endpoint: api.into(),
            })
         })
         .collect();
      INTERCEPTORS.set(interceptors);
      Ok(())
   }

   fn rewrite(_tag: Hook, payload: &Payload) -> rewrite_handler::Verdict {
      if skip_author(payload.author()) {
         return rewrite_handler::Verdict::Keep;
      }
      if let Some(laid_out) = payload.content().as_deref().and_then(transform)
         && let Err(err) = set_content(payload, &laid_out)
      {
         write(Level::Warn, &format!("rewriting message: {err:?}"));
      }
      rewrite_handler::Verdict::Keep
   }

   async fn discord_rewrite_response(
      _tag: Hook,
      _request: Request,
      status: u16,
      body: &Body,
   ) -> Option<Response> {
      if (200..300).contains(&status) {
         for message in body.messages() {
            rewrite_message(&message);
         }
      }
      None
   }
}
