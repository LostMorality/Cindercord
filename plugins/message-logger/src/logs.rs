//! The logs page: every deleted and edited message the logger holds, searchable, plus an export
//! of all of it to a JSON file.

use std::cell::RefCell;

use crate::sunbird::plugin::{
   files::save,
   host::local_offset,
   json::Value,
   log::{
      Level,
      write,
   },
   ui::{
      Align,
      Button,
      ButtonStyle,
      Component,
      Input,
      InputStyle,
      Mounted,
      Node,
      Scroll,
      Space,
      Stack,
      Text,
      TextStyle,
      open_page,
      toast,
   },
};

use crate::{
   Entry,
   Hook,
   STATE,
   clear_saved,
   ensure_account,
   last_at,
};

/// Rows drawn at once; "Show more" adds this many again.
const PAGE_ROWS: usize = 100;
const DELETED_COLOR: u32 = 0xF23F43;
const EXPORT_NAME: &str = "message-logger-logs.json";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
   Deleted,
   Edited,
   GhostPings,
}

impl Tab {
   const ALL: [Tab; 3] = [Tab::Deleted, Tab::Edited, Tab::GhostPings];

   fn label(self) -> &'static str {
      match self {
         Tab::Deleted => "Deleted",
         Tab::Edited => "Edited",
         Tab::GhostPings => "Ghost Pings",
      }
   }

   fn tag(self) -> Hook {
      match self {
         Tab::Deleted => Hook::LogsDeleted,
         Tab::Edited => Hook::LogsEdited,
         Tab::GhostPings => Hook::LogsGhost,
      }
   }

   fn empty(self) -> &'static str {
      match self {
         Tab::Deleted => "No deleted messages logged.",
         Tab::Edited => "No edited messages logged.",
         Tab::GhostPings => "No ghost pings logged.",
      }
   }
}

struct Page {
   _mounted:   Mounted,
   root:       Node,
   tabs:       Vec<Node>,
   sort:       Node,
   clear:      Node,
   body:       Option<Node>,
   tab:        Tab,
   query:      String,
   newest:     bool,
   shown:      usize,
   clear_armed: bool,
}

thread_local! {
   static PAGE: RefCell<Option<Page>> = const { RefCell::new(None) };
}

/// One logged message, flattened for drawing, searching and export.
struct Row {
   id:      u64,
   entry:   Entry,
   author:  String,
   at:      u64,
}

fn node(tag: Hook, component: &Component) -> Result<Node, String> {
   Node::create(tag.into(), component).map_err(|err| err.name().to_owned())
}

fn stack(gap: Space, align: Align) -> Stack {
   Stack {
      gap,
      align,
      wrap: false,
   }
}

fn text(value: &str, style: TextStyle, color: Option<u32>) -> Result<Node, String> {
   node(Hook::LogsStatic, &Component::Text(Text {
      value: value.to_owned(),
      style,
      color,
   }))
}

fn button(label: &str, style: ButtonStyle, active: bool) -> Button {
   Button {
      label: label.to_owned(),
      icon: None,
      style,
      active,
      disabled: false,
   }
}

fn tab_button(tab: Tab, current: Tab) -> Button {
   let active = tab == current;
   button(tab.label(), if active { ButtonStyle::Primary } else { ButtonStyle::Secondary }, active)
}

fn sort_label(newest: bool) -> &'static str {
   if newest { "Oldest first" } else { "Newest first" }
}

fn clear_label(armed: bool) -> &'static str {
   if armed { "Press again to clear" } else { "Clear all logs" }
}

/// `ms` as `YYYY-MM-DD HH:MM` in the device's time zone.
fn date_time(ms: u64) -> String {
   let offset = i64::from(local_offset(ms).unwrap_or(0));
   let secs = i64::try_from(ms / 1000).unwrap_or(i64::MAX / 2) + offset;
   let days = secs.div_euclid(86_400);
   let of_day = secs.rem_euclid(86_400);
   let z = days + 719_468;
   let era = z.div_euclid(146_097);
   let doe = z - era * 146_097;
   let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
   let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
   let mp = (5 * doy + 2) / 153;
   let day = doy - (153 * mp + 2) / 5 + 1;
   let month = if mp < 10 { mp + 3 } else { mp - 9 };
   let year = yoe + era * 400 + i64::from(month <= 2);
   format!("{year:04}-{month:02}-{day:02} {:02}:{:02}", of_day / 3600, of_day / 60 % 60)
}

fn author_name(entry: &Entry) -> String {
   let named = entry.message.as_deref().and_then(Value::parse).and_then(|message| {
      let author = message.get("author")?;
      let global = author.get("global_name").and_then(|name| name.text()).filter(|n| !n.is_empty());
      global.or_else(|| author.get("username").and_then(|name| name.text()))
   });
   match (named, entry.author) {
      (Some(name), _) => name,
      (None, Some(id)) => id.to_string(),
      (None, None) => "Unknown author".to_owned(),
   }
}

fn pings(entry: &Entry, account: Option<u64>) -> bool {
   let Some(account) = account else {
      return false;
   };
   entry.author != Some(account)
      && (entry.content.contains(&format!("<@{account}>"))
         || entry.content.contains(&format!("<@!{account}>")))
}

fn in_tab(tab: Tab, entry: &Entry, account: Option<u64>) -> bool {
   match tab {
      Tab::Deleted => entry.deleted_at.is_some(),
      Tab::Edited => entry.changes.iter().any(|change| !change.removed),
      Tab::GhostPings => entry.deleted_at.is_some() && pings(entry, account),
   }
}

/// `from:<user>`, `in:<channel>` and `server:<id>` narrow by id; other words must all appear in
/// the text, the author or an id.
fn matches(row: &Row, query: &str) -> bool {
   query.split_whitespace().all(|word| {
      let word = word.to_lowercase();
      let id_is = |prefix: &str, id: Option<u64>| {
         word.strip_prefix(prefix).map(|wanted| id.is_some_and(|id| id.to_string() == wanted))
      };
      if let Some(hit) = id_is("from:", row.entry.author)
         .or_else(|| id_is("in:", row.entry.channel))
         .or_else(|| id_is("server:", row.entry.guild))
      {
         return hit;
      }
      row.entry.content.to_lowercase().contains(&word)
         || row.author.to_lowercase().contains(&word)
         || row.entry.changes.iter().any(|change| change.text.to_lowercase().contains(&word))
         || row.id.to_string() == word
   })
}

/// A delete of a message that was never cached: kept only so desktop can mark the row, with
/// nothing worth listing.
fn placeholder(entry: &Entry) -> bool {
   entry.author.is_none()
      && entry.message.is_none()
      && entry.content.is_empty()
      && entry.attachments.is_empty()
      && entry.changes.is_empty()
}

fn collect(tab: Option<Tab>, query: &str, newest: bool) -> Vec<Row> {
   let (seen, account) = STATE.with_borrow(|state| {
      let seen: Vec<(u64, Entry)> = state
         .seen
         .iter()
         .filter(|(_, entry)| entry.deleted_at.is_some() || !entry.changes.is_empty())
         .filter(|(_, entry)| !placeholder(entry))
         .map(|(id, entry)| (*id, entry.clone()))
         .collect();
      (seen, state.account)
   });
   let mut rows: Vec<Row> = seen
      .into_iter()
      .filter(|(_, entry)| tab.is_none_or(|tab| in_tab(tab, entry, account)))
      .map(|(id, entry)| Row {
         id,
         author: author_name(&entry),
         at: last_at(&entry),
         entry,
      })
      .filter(|row| matches(row, query))
      .collect();
   rows.sort_by(|a, b| if newest { b.at.cmp(&a.at) } else { a.at.cmp(&b.at) });
   rows
}

fn draw_row(row: &Row, tab: Tab) -> Result<Node, String> {
   let item = node(Hook::LogsStatic, &Component::Column(stack(Space::Xs, Align::Stretch)))?;
   let mut place = Vec::new();
   if let Some(channel) = row.entry.channel {
      place.push(format!("<#{channel}>"));
   }
   if row.at > 0 {
      place.push(date_time(row.at));
   }
   let header = if place.is_empty() {
      row.author.clone()
   } else {
      format!("{} · {}", row.author, place.join(" · "))
   };
   item.insert(&text(&header, TextStyle::Label, None)?, None);
   let content = if row.entry.content.is_empty() {
      "(no text)".to_owned()
   } else {
      row.entry.content.clone()
   };
   let deleted = row.entry.deleted_at.is_some() && tab != Tab::Edited;
   item.insert(&text(&content, TextStyle::Body, deleted.then_some(DELETED_COLOR))?, None);
   for attachment in &row.entry.attachments {
      item.insert(&text(&format!("Attachment: {}", attachment.filename), TextStyle::Muted, None)?, None);
   }
   for change in &row.entry.changes {
      let line = if change.removed {
         format!("Removed {} · {}", change.text, date_time(change.at))
      } else if change.text.is_empty() {
         format!("(empty) · edited {}", date_time(change.at))
      } else {
         format!("{} · edited {}", change.text, date_time(change.at))
      };
      item.insert(&text(&line, TextStyle::Muted, None)?, None);
   }
   Ok(item)
}

fn draw_body(page: &Page) -> Result<Node, String> {
   let scroll = node(Hook::LogsStatic, &Component::Scroll(Scroll {
      max_height: None,
      columns:    1,
   }))?;
   let list = node(Hook::LogsStatic, &Component::Column(stack(Space::Md, Align::Stretch)))?;
   let rows = collect(Some(page.tab), &page.query, page.newest);
   if rows.is_empty() {
      let empty = if page.query.trim().is_empty() {
         page.tab.empty()
      } else {
         "Nothing matches the search."
      };
      list.insert(&text(empty, TextStyle::Muted, None)?, None);
   } else {
      list.insert(
         &text(&format!("{} logged", rows.len()), TextStyle::Muted, None)?,
         None,
      );
   }
   for row in rows.iter().take(page.shown) {
      list.insert(&draw_row(row, page.tab)?, None);
   }
   if rows.len() > page.shown {
      let more = node(
         Hook::LogsMore,
         &Component::Button(button(
            &format!("Show more ({} left)", rows.len() - page.shown),
            ButtonStyle::Secondary,
            false,
         )),
      )?;
      list.insert(&more, None);
   }
   scroll.insert(&list, None);
   Ok(scroll)
}

fn redraw(page: &mut Page) {
   if let Some(old) = page.body.take() {
      page.root.remove(&old);
   }
   match draw_body(page) {
      Ok(body) => {
         page.root.insert(&body, None);
         page.body = Some(body);
      },
      Err(err) => write(Level::Warn, &format!("drawing the logs: {err}")),
   }
}

/// Opens the logs page, or brings the open one up to date.
pub fn open() {
   ensure_account();
   if let Err(err) = try_open() {
      write(Level::Warn, &format!("opening the logs: {err}"));
      toast(&format!("Couldn't open the logs: {err}"));
   }
}

fn try_open() -> Result<(), String> {
   PAGE.set(None);
   let root = node(Hook::LogsRoot, &Component::Column(stack(Space::Md, Align::Stretch)))?;
   let bar = node(Hook::LogsStatic, &Component::Row(Stack {
      wrap: true,
      ..stack(Space::Sm, Align::Center)
   }))?;
   let mut tabs = Vec::new();
   for tab in Tab::ALL {
      let tab_node = node(tab.tag(), &Component::Button(tab_button(tab, Tab::Deleted)))?;
      bar.insert(&tab_node, None);
      tabs.push(tab_node);
   }
   root.insert(&bar, None);

   let tools = node(Hook::LogsStatic, &Component::Row(Stack {
      wrap: true,
      ..stack(Space::Sm, Align::Center)
   }))?;
   let search = node(Hook::LogsSearch, &Component::Input(Input {
      initial:     String::new(),
      placeholder: "Search (from:id in:id server:id)".to_owned(),
      style:       InputStyle::Search,
      multiline:   false,
   }))?;
   tools.insert(&search, None);
   let sort = node(Hook::LogsSort, &Component::Button(button(sort_label(true), ButtonStyle::Secondary, false)))?;
   tools.insert(&sort, None);
   let export_button =
      node(Hook::LogsExport, &Component::Button(button("Export logs", ButtonStyle::Secondary, false)))?;
   tools.insert(&export_button, None);
   let clear = node(Hook::LogsClear, &Component::Button(button(clear_label(false), ButtonStyle::Danger, false)))?;
   tools.insert(&clear, None);
   root.insert(&tools, None);

   let mounted = open_page("Message Logs", &root).map_err(|err| err.name().to_owned())?;
   let mut page = Page {
      _mounted: mounted,
      root,
      tabs,
      sort,
      clear,
      body: None,
      tab: Tab::Deleted,
      query: String::new(),
      newest: true,
      shown: PAGE_ROWS,
      clear_armed: false,
   };
   redraw(&mut page);
   PAGE.set(Some(page));
   Ok(())
}

fn disarm_clear(page: &mut Page) {
   if page.clear_armed {
      page.clear_armed = false;
      let _ = page.clear.update(&Component::Button(button(clear_label(false), ButtonStyle::Danger, false)));
   }
}

/// Handles input on the logs page. Returns false for tags the page does not own.
pub async fn event(tag: Hook, event: crate::ui_handler::Event) -> bool {
   use crate::ui_handler::Event;

   match (tag, event) {
      (Hook::LogsRoot, Event::Dismissed) => {
         PAGE.set(None);
      },
      (Hook::LogsDeleted | Hook::LogsEdited | Hook::LogsGhost, Event::Press) => {
         let Some(tab) = Tab::ALL.into_iter().find(|tab| tab.tag() == tag) else {
            return true;
         };
         PAGE.with_borrow_mut(|page| {
            if let Some(page) = page {
               disarm_clear(page);
               page.tab = tab;
               page.shown = PAGE_ROWS;
               for (node, each) in page.tabs.iter().zip(Tab::ALL) {
                  let _ = node.update(&Component::Button(tab_button(each, tab)));
               }
               redraw(page);
            }
         });
      },
      (Hook::LogsSearch, Event::Input(query) | Event::Submit(query)) => {
         PAGE.with_borrow_mut(|page| {
            if let Some(page) = page
               && page.query != query
            {
               page.query = query;
               page.shown = PAGE_ROWS;
               redraw(page);
            }
         });
      },
      (Hook::LogsSort, Event::Press) => {
         PAGE.with_borrow_mut(|page| {
            if let Some(page) = page {
               disarm_clear(page);
               page.newest = !page.newest;
               let _ = page
                  .sort
                  .update(&Component::Button(button(sort_label(page.newest), ButtonStyle::Secondary, false)));
               redraw(page);
            }
         });
      },
      (Hook::LogsMore, Event::Press) => {
         PAGE.with_borrow_mut(|page| {
            if let Some(page) = page {
               page.shown += PAGE_ROWS;
               redraw(page);
            }
         });
      },
      (Hook::LogsExport, Event::Press) => export().await,
      (Hook::LogsClear, Event::Press) => {
         let confirmed = PAGE.with_borrow_mut(|page| {
            let Some(page) = page else {
               return false;
            };
            if page.clear_armed {
               return true;
            }
            page.clear_armed = true;
            let _ = page.clear.update(&Component::Button(button(clear_label(true), ButtonStyle::Danger, true)));
            false
         });
         if confirmed {
            clear_saved();
            PAGE.with_borrow_mut(|page| {
               if let Some(page) = page {
                  disarm_clear(page);
                  redraw(page);
               }
            });
         }
      },
      (
         Hook::LogsRoot
         | Hook::LogsStatic
         | Hook::LogsDeleted
         | Hook::LogsEdited
         | Hook::LogsGhost
         | Hook::LogsSearch
         | Hook::LogsSort
         | Hook::LogsMore
         | Hook::LogsExport
         | Hook::LogsClear,
         _,
      ) => {},
      _ => return false,
   }
   true
}

fn json_string(value: &str) -> String {
   let mut out = String::with_capacity(value.len() + 2);
   out.push('"');
   for c in value.chars() {
      match c {
         '"' => out.push_str("\\\""),
         '\\' => out.push_str("\\\\"),
         '\n' => out.push_str("\\n"),
         '\r' => out.push_str("\\r"),
         '\t' => out.push_str("\\t"),
         c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
         c => out.push(c),
      }
   }
   out.push('"');
   out
}

fn id_or_null(id: Option<u64>) -> String {
   id.map_or_else(|| "null".to_owned(), |id| json_string(&id.to_string()))
}

/// One record in the export: Discord's message object when the logger kept it, with the
/// logger's fields beside it.
fn record(row: &Row) -> String {
   let history: Vec<String> = row
      .entry
      .changes
      .iter()
      .map(|change| {
         format!(
            "{{\"content\":{},\"removed\":{},\"at\":{}}}",
            json_string(&change.text),
            change.removed,
            change.at
         )
      })
      .collect();
   let attachments: Vec<String> = row
      .entry
      .attachments
      .iter()
      .map(|attachment| {
         format!(
            "{{\"id\":{},\"filename\":{}}}",
            json_string(&attachment.id.to_string()),
            json_string(&attachment.filename)
         )
      })
      .collect();
   format!(
      "{{\"message_id\":{},\"channel_id\":{},\"guild_id\":{},\"author_id\":{},\"author\":{},\
       \"content\":{},\"deleted\":{},\"deleted_at\":{},\"edit_history\":[{}],\
       \"removed_attachments\":[{}],\"message\":{}}}",
      json_string(&row.id.to_string()),
      id_or_null(row.entry.channel),
      id_or_null(row.entry.guild),
      id_or_null(row.entry.author),
      json_string(&row.author),
      json_string(&row.entry.content),
      row.entry.deleted_at.is_some(),
      row.entry.deleted_at.map_or_else(|| "null".to_owned(), |at| at.to_string()),
      history.join(","),
      attachments.join(","),
      row.entry
         .message
         .as_deref()
         .and_then(Value::parse)
         .map_or_else(|| "null".to_owned(), |message| message.to_text()),
   )
}

/// Saves every logged message to a JSON file through the host's save dialog.
pub async fn export() {
   ensure_account();
   let rows = collect(None, "", false);
   if rows.is_empty() {
      toast("No logs to export");
      return;
   }
   let mut out = String::from("{\n  \"messages\": [\n");
   for (index, row) in rows.iter().enumerate() {
      if index > 0 {
         out.push_str(",\n");
      }
      out.push_str("    ");
      out.push_str(&record(row));
   }
   out.push_str("\n  ]\n}\n");
   let count = rows.len();
   match save(EXPORT_NAME.to_owned(), out.into_bytes()).await {
      Ok(_) => toast(&format!("Exported {count} logs")),
      Err(err) => {
         write(Level::Warn, &format!("exporting the logs: {err}"));
         toast(&format!("Export failed: {err}"));
      },
   }
}
