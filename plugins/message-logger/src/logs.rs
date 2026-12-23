//! The logs dialog, as the original's "Open Logs" modal: Deleted, Edited and Ghost Pinged tabs, a
//! filter, a menu on each log, sorting and clearing, plus an export of all of it to a JSON file.

use std::{
   cell::RefCell,
   collections::HashMap,
};

use crate::sunbird::plugin::{
   files::save,
   host::{
      defer,
      local_offset,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   settings::{
      self as plugin_settings,
      Value as SettingValue,
   },
   types::Icon,
   ui::{
      Align,
      Button,
      ButtonStyle,
      Choice,
      Component,
      Dialog,
      DialogSize,
      Input,
      InputStyle,
      Mounted,
      Node,
      Scroll,
      Space,
      Stack,
      Text,
      TextStyle,
      choose,
      copy,
      open_dialog,
      open_url,
      toast,
   },
};

use crate::{
   Entry,
   Hook,
   Options,
   STATE,
   clear_history,
   clear_saved,
   ensure_account,
   has_history,
   history,
   last_at,
};

const DELETED_COLOR: u32 = 0xF23F43;
const EXPORT_NAME: &str = "message-logger-logs.json";
const LIST_HEIGHT: u32 = 520;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
   Deleted,
   Edited,
   GhostPinged,
}

impl Tab {
   const ALL: [Tab; 3] = [Tab::Deleted, Tab::Edited, Tab::GhostPinged];

   fn label(self) -> &'static str {
      match self {
         Tab::Deleted => "Deleted",
         Tab::Edited => "Edited",
         Tab::GhostPinged => "Ghost Pinged",
      }
   }

   fn tag(self) -> Hook {
      match self {
         Tab::Deleted => Hook::LogsDeleted,
         Tab::Edited => Hook::LogsEdited,
         Tab::GhostPinged => Hook::LogsGhost,
      }
   }

   /// The two tabs the empty message points to, as the original's.
   fn others(self) -> (Tab, Tab) {
      match self {
         Tab::Deleted => (Tab::Edited, Tab::GhostPinged),
         Tab::Edited => (Tab::GhostPinged, Tab::Deleted),
         Tab::GhostPinged => (Tab::Deleted, Tab::Edited),
      }
   }
}

struct Page {
   _mounted:    Mounted,
   root:        Node,
   tabs:        Vec<Node>,
   sort:        Node,
   clear_shown: Node,
   body:        Option<Node>,
   tab:         Tab,
   query:       String,
   newest:      bool,
   shown:       usize,
   /// The logs drawn, in order, so a row's menu button finds its log.
   visible:     Vec<(u64, Entry)>,
   /// What the database holds, or `None` until it is read.
   saved:       Option<HashMap<u64, Entry>>,
}

thread_local! {
   static PAGE: RefCell<Option<Page>> = const { RefCell::new(None) };
}

/// One logged message, flattened for drawing, searching and export.
struct Row {
   id:     u64,
   entry:  Entry,
   author: String,
   at:     u64,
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

fn button(label: &str, style: ButtonStyle, active: bool, disabled: bool) -> Button {
   Button {
      label: label.to_owned(),
      icon: None,
      style,
      active,
      disabled,
   }
}

fn tab_button(tab: Tab, current: Tab) -> Button {
   let active = tab == current;
   button(
      tab.label(),
      if active { ButtonStyle::Primary } else { ButtonStyle::Ghost },
      active,
      false,
   )
}

fn sort_label(newest: bool) -> &'static str {
   if newest { "Sort Oldest First" } else { "Sort Newest First" }
}

fn clear_shown_button(count: usize) -> Button {
   button("Clear Visible Logs", ButtonStyle::Secondary, false, count == 0)
}

fn logs_at_once() -> usize {
   let wanted = Options::load().logs_at_once;
   if wanted.is_finite() && wanted >= 1.0 {
      // Clamped first, so the cast can't truncate.
      wanted.min(10_000.0) as usize
   } else {
      100
   }
}

fn civil(ms: u64) -> (i64, i64, i64, i64) {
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
   (year, month, day, of_day)
}

/// `ms` in the device's time zone, as Discord writes a message's time: `12/11/2026 10:55 AM`.
fn date_time(ms: u64) -> String {
   let (year, month, day, of_day) = civil(ms);
   let hour = of_day / 3600;
   let minute = of_day / 60 % 60;
   let half = if hour < 12 { "AM" } else { "PM" };
   let hour12 = match hour % 12 {
      0 => 12,
      hour => hour,
   };
   format!("{month:02}/{day:02}/{year} {hour12}:{minute:02} {half}")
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
   if entry.author == Some(account) {
      return false;
   }
   let everyone = entry
      .message
      .as_deref()
      .and_then(Value::parse)
      .and_then(|message| message.get("mention_everyone")?.boolean())
      .unwrap_or(false);
   everyone
      || entry.content.contains(&format!("<@{account}>"))
      || entry.content.contains(&format!("<@!{account}>"))
}

/// One tab per log, as the original files each under one status: a deleted ping is only a
/// ghost ping, and a deleted edit is only deleted.
fn in_tab(tab: Tab, entry: &Entry, account: Option<u64>) -> bool {
   let deleted = entry.deleted_at.is_some();
   let ghost = deleted && pings(entry, account);
   match tab {
      Tab::Deleted => deleted && !ghost,
      Tab::Edited => !deleted && entry.changes.iter().any(|change| !change.removed),
      Tab::GhostPinged => ghost,
   }
}

const IMAGE_EXTENSIONS: [&str; 7] = [".png", ".jpg", ".jpeg", ".gif", ".webp", ".avif", ".bmp"];

/// The original's filter: `user:`/`from:`, `channel:`/`in:`, `server:`/`guild:` and `message:`
/// narrow by id, `has:attachment` and `has:image` by attachments; other words must all appear
/// in the text or the author.
fn matches(row: &Row, query: &str) -> bool {
   query.split_whitespace().all(|word| {
      let word = word.to_lowercase();
      if let Some((key, value)) = word.split_once(':') {
         let id_is = |id: Option<u64>| id.is_some_and(|id| id.to_string() == value);
         match key {
            "from" | "user" => return id_is(row.entry.author),
            "in" | "channel" => return id_is(row.entry.channel),
            "server" | "guild" => return id_is(row.entry.guild),
            "message" => return row.id.to_string() == value,
            "has" => {
               let images = row.entry.attachments.iter().any(|attachment| {
                  let name = attachment.filename.to_lowercase();
                  IMAGE_EXTENSIONS.iter().any(|ext| name.ends_with(ext))
               });
               match value {
                  "attachment" | "file" => return !row.entry.attachments.is_empty(),
                  "image" => return images,
                  _ => {},
               }
            },
            _ => {},
         }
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

/// Every logged message, from memory first and then from `saved`. A message in memory that was
/// compared with the database already is the newer of the two, even with no history left.
fn logged(saved: Option<&HashMap<u64, Entry>>) -> (Vec<(u64, Entry)>, Option<u64>) {
   STATE.with_borrow(|state| {
      let listed = |entry: &Entry| has_history(entry) && !placeholder(entry);
      let mut all: Vec<(u64, Entry)> = state
         .seen
         .iter()
         .filter(|(_, entry)| listed(entry))
         .map(|(id, entry)| (*id, entry.clone()))
         .collect();
      all.extend(
         saved
            .into_iter()
            .flatten()
            .filter(|(id, entry)| {
               listed(entry)
                  && state
                     .seen
                     .get(*id)
                     .is_none_or(|known| !has_history(known) && !state.checked.contains(*id))
            })
            .map(|(id, entry)| (*id, entry.clone())),
      );
      (all, state.account)
   })
}

fn collect(
   (seen, account): (Vec<(u64, Entry)>, Option<u64>),
   tab: Option<Tab>,
   query: &str,
   newest: bool,
) -> Vec<Row> {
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

fn draw_row(row: &Row, tab: Tab, index: usize) -> Result<Node, String> {
   let item = node(Hook::LogsStatic, &Component::Column(stack(Space::Xs, Align::Stretch)))?;
   let top = node(Hook::LogsStatic, &Component::Row(stack(Space::Sm, Align::Center)))?;
   top.insert(&text(&row.author, TextStyle::Label, None)?, None);
   if row.at > 0 {
      top.insert(&text(&date_time(row.at), TextStyle::Muted, None)?, None);
   }
   let menu = node(
      Hook::LogsRow(u32::try_from(index).unwrap_or_default()),
      &Component::Button(Button {
         label:    "Message Logger".to_owned(),
         icon:     Some(Icon::Mana("MoreHorizontal".to_owned())),
         style:    ButtonStyle::Icon,
         active:   false,
         disabled: false,
      }),
   )?;
   top.insert(&menu, None);
   item.insert(&top, None);
   let deleted = row.entry.deleted_at.is_some() && tab != Tab::Edited;
   // The edits come first and the text last, as the original draws a message's history.
   for change in row.entry.changes.iter().filter(|change| !change.removed) {
      let line = if change.text.is_empty() {
         format!("(empty) · edited {}", date_time(change.at))
      } else {
         format!("{} · edited {}", change.text, date_time(change.at))
      };
      item.insert(&text(&line, TextStyle::Muted, None)?, None);
   }
   if !row.entry.content.is_empty() {
      item.insert(&text(&row.entry.content, TextStyle::Body, deleted.then_some(DELETED_COLOR))?, None);
   }
   for attachment in &row.entry.attachments {
      item.insert(
         &text(
            &format!("Attachment: {}", attachment.filename),
            TextStyle::Muted,
            deleted.then_some(DELETED_COLOR),
         )?,
         None,
      );
   }
   for change in row.entry.changes.iter().filter(|change| change.removed) {
      item.insert(
         &text(&format!("Removed {} · {}", change.text, date_time(change.at)), TextStyle::Muted, None)?,
         None,
      );
   }
   Ok(item)
}

fn draw_body(page: &mut Page) -> Result<Node, String> {
   let scroll = node(Hook::LogsStatic, &Component::Scroll(Scroll {
      max_height: Some(LIST_HEIGHT),
      columns:    1,
   }))?;
   let list = node(Hook::LogsStatic, &Component::Column(stack(Space::Md, Align::Stretch)))?;
   let found = logged(page.saved.as_ref());
   let none = found.0.is_empty();
   let rows = collect(found, Some(page.tab), &page.query, page.newest);
   let read = page.saved.is_some();
   page.visible.clear();
   // As the original: "Empty eh" when nothing is logged at all, over the tab's own empty note.
   if none && read {
      list.insert(&text("Empty eh", TextStyle::Heading, None)?, None);
   }
   if rows.is_empty() && read {
      let (next, last) = page.tab.others();
      list.insert(&text(&format!("No results in {}.", page.tab.label()), TextStyle::Heading, None)?, None);
      list.insert(
         &text(&format!("Maybe try {} or {}", next.label(), last.label()), TextStyle::Body, None)?,
         None,
      );
   }
   for (index, row) in rows.iter().take(page.shown).enumerate() {
      list.insert(&draw_row(row, page.tab, index)?, None);
      page.visible.push((row.id, row.entry.clone()));
   }
   if rows.len() > page.shown {
      list.insert(
         &node(Hook::LogsMore, &Component::Button(button("Load More", ButtonStyle::Secondary, false, false)))?,
         None,
      );
   }
   let _ = page.clear_shown.update(&Component::Button(clear_shown_button(page.visible.len())));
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

fn redraw_open() {
   PAGE.with_borrow_mut(|page| {
      if let Some(page) = page {
         redraw(page);
      }
   });
}

/// Reads the saved logs into the open dialog.
pub async fn load() {
   let saved = history::logged().await.into_iter().collect();
   PAGE.with_borrow_mut(|page| {
      if let Some(page) = page {
         page.saved = Some(saved);
         redraw(page);
      }
   });
}

/// Lists only what is in memory, after the saved logs are cleared or turned off.
pub fn forget_saved() {
   PAGE.with_borrow_mut(|page| {
      if let Some(page) = page {
         page.saved = Some(HashMap::new());
      }
   });
}

/// Clears `ids` and takes them out of the open dialog.
fn clear(ids: &[u64]) {
   clear_history(ids);
   PAGE.with_borrow_mut(|page| {
      if let Some(page) = page {
         if let Some(saved) = &mut page.saved {
            for id in ids {
               saved.remove(id);
            }
         }
         redraw(page);
      }
   });
}

/// Opens the logs, filtered by `query` when given, as the original's "Open Logs For".
pub fn open(query: Option<String>) {
   ensure_account();
   if let Err(err) = try_open(query.unwrap_or_default()) {
      write(Level::Warn, &format!("opening the logs: {err}"));
      toast(&format!("Couldn't open the logs: {err}"));
   }
}

fn try_open(query: String) -> Result<(), String> {
   PAGE.set(None);
   let newest = Options::load().sort_newest;
   let root = node(Hook::LogsRoot, &Component::Column(stack(Space::Md, Align::Stretch)))?;
   let bar = node(Hook::LogsStatic, &Component::Row(stack(Space::Sm, Align::Center)))?;
   let mut tabs = Vec::new();
   for tab in Tab::ALL {
      let tab_node = node(tab.tag(), &Component::Button(tab_button(tab, Tab::Deleted)))?;
      bar.insert(&tab_node, None);
      tabs.push(tab_node);
   }
   root.insert(&bar, None);
   let filter = node(Hook::LogsSearch, &Component::Input(Input {
      initial:     query.clone(),
      placeholder: "Filter Messages".to_owned(),
      style:       InputStyle::Plain,
      multiline:   false,
   }))?;
   root.insert(&filter, None);

   let footer = node(Hook::LogsStatic, &Component::Row(stack(Space::Sm, Align::Center)))?;
   let sort = node(
      Hook::LogsSort,
      &Component::Button(button(sort_label(newest), ButtonStyle::Secondary, false, false)),
   )?;
   footer.insert(&sort, None);
   let clear_shown = node(Hook::LogsClearVisible, &Component::Button(clear_shown_button(0)))?;
   footer.insert(&clear_shown, None);
   let clear_all = node(
      Hook::LogsClear,
      &Component::Button(button("Clear All Logs", ButtonStyle::Danger, false, false)),
   )?;
   footer.insert(&clear_all, None);

   let mounted = open_dialog(
      &Dialog {
         title:    "Message Logger".to_owned(),
         subtitle: None,
         size:     DialogSize::Large,
      },
      &root,
      Some(&footer),
   )
   .map_err(|err| err.name().to_owned())?;
   let mut page = Page {
      _mounted: mounted,
      root,
      tabs,
      sort,
      clear_shown,
      body: None,
      tab: Tab::Deleted,
      query,
      newest,
      shown: logs_at_once(),
      visible: Vec::new(),
      saved: None,
   };
   redraw(&mut page);
   PAGE.set(Some(page));
   defer(Hook::LogsLoad.into(), 0);
   Ok(())
}

/// Asks before clearing, as the original's alert.
async fn confirm(body: String) -> bool {
   choose(Some("Clear Logs".to_owned()), Some(body), vec![
      Choice {
         label:  "Clear".to_owned(),
         icon:   None,
         danger: true,
      },
      Choice {
         label:  "Cancel".to_owned(),
         icon:   None,
         danger: false,
      },
   ])
   .await
      == Some(0)
}

const ROW_ACTIONS: [&str; 6] = [
   "Jump To Message",
   "Copy Content",
   "Copy User ID",
   "Copy Message ID",
   "Copy Channel ID",
   "Copy Server ID",
];

/// The original's right-click menu on a log, from the row's menu button.
async fn row_menu(index: u32) {
   let Some((id, entry)) = PAGE.with_borrow(|page| {
      page.as_ref()?.visible.get(usize::try_from(index).ok()?).cloned()
   }) else {
      return;
   };
   let mut rows: Vec<(usize, Choice)> = ROW_ACTIONS
      .iter()
      .enumerate()
      .filter(|(at, _)| match at {
         2 => entry.author.is_some(),
         4 | 0 => entry.channel.is_some(),
         5 => entry.guild.is_some(),
         _ => true,
      })
      .map(|(at, label)| {
         (at, Choice {
            label:  (*label).to_owned(),
            icon:   None,
            danger: false,
         })
      })
      .collect();
   rows.push((ROW_ACTIONS.len(), Choice {
      label:  "Delete Log".to_owned(),
      icon:   None,
      danger: true,
   }));
   let (actions, choices): (Vec<usize>, Vec<Choice>) = rows.into_iter().unzip();
   let Some(picked) = choose(None, None, choices).await else {
      return;
   };
   let Some(action) = usize::try_from(picked).ok().and_then(|at| actions.get(at).copied()) else {
      return;
   };
   let copied = |value: &str| {
      copy(value);
      toast("Copied to clipboard!");
   };
   let copy_id = |value: Option<u64>| {
      if let Some(value) = value {
         copied(&value.to_string());
      }
   };
   match action {
      0 => {
         let Some(channel) = entry.channel else {
            return;
         };
         let place = entry.guild.map_or_else(|| "@me".to_owned(), |guild| guild.to_string());
         if let Err(err) = open_url(&format!("discord://-/channels/{place}/{channel}/{id}")) {
            write(Level::Warn, &format!("jumping to a log: {}", err.name()));
            toast("Failed to jump to the message.");
            return;
         }
         PAGE.set(None);
      },
      1 => copied(&entry.content),
      2 => copy_id(entry.author),
      3 => copy_id(Some(id)),
      4 => copy_id(entry.channel),
      5 => copy_id(entry.guild),
      _ => {
         clear(&[id]);
      },
   }
}

/// Handles input in the logs. Returns false for tags the logs do not own.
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
         let shown = logs_at_once();
         PAGE.with_borrow_mut(|page| {
            if let Some(page) = page {
               page.tab = tab;
               page.shown = shown;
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
               redraw(page);
            }
         });
      },
      (Hook::LogsSort, Event::Press) => {
         let newest = PAGE.with_borrow_mut(|page| {
            let page = page.as_mut()?;
            page.newest = !page.newest;
            let _ = page.sort.update(&Component::Button(button(
               sort_label(page.newest),
               ButtonStyle::Secondary,
               false,
               false,
            )));
            redraw(page);
            Some(page.newest)
         });
         if let Some(newest) = newest {
            let _ = plugin_settings::set("sortNewest", &SettingValue::Switch(newest));
         }
      },
      (Hook::LogsMore, Event::Press) => {
         let more = logs_at_once();
         PAGE.with_borrow_mut(|page| {
            if let Some(page) = page {
               page.shown += more;
               redraw(page);
            }
         });
      },
      (Hook::LogsClearVisible, Event::Press) => {
         let ids: Vec<u64> = PAGE.with_borrow(|page| {
            page.as_ref().map(|page| page.visible.iter().map(|(id, _)| *id).collect()).unwrap_or_default()
         });
         if ids.is_empty() {
            return true;
         }
         if confirm(format!("Are you sure you want to clear {} logs", ids.len())).await {
            clear(&ids);
         }
      },
      (Hook::LogsClear, Event::Press) => {
         if confirm("Are you sure you want to clear all the logs".to_owned()).await {
            clear_saved();
            forget_saved();
            redraw_open();
         }
      },
      (Hook::LogsRow(index), Event::Press) => row_menu(index).await,
      (
         Hook::LogsRoot
         | Hook::LogsStatic
         | Hook::LogsDeleted
         | Hook::LogsEdited
         | Hook::LogsGhost
         | Hook::LogsSearch
         | Hook::LogsSort
         | Hook::LogsMore
         | Hook::LogsClearVisible
         | Hook::LogsClear
         | Hook::LogsRow(_),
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
   let saved = history::logged().await.into_iter().collect();
   let rows = collect(logged(Some(&saved)), None, "", false);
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
