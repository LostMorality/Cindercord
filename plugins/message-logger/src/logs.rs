//! The logs dialog, as the original's "Open Logs" modal: Deleted, Edited and
//! Ghost Pinged tabs, a filter, a right-click menu on each log, sorting and
//! clearing, plus an export of all of it to a JSON file and an import of one.

use std::{
   cell::RefCell,
   collections::{
      HashMap,
      HashSet,
   },
};

use sunbird_sdk::ToastKind;

use crate::{
   Entry,
   Hook,
   Options,
   STATE,
   ToJson as _,
   clear_history,
   clear_saved,
   desktop,
   ensure_account,
   has_history,
   history,
   import,
   pictures,
   rows::{
      self,
      Author,
      COLUMN_BOX,
      Places,
      ROW_BOX,
      Shown,
      label,
      put,
      sent,
   },
   say,
   sunbird::plugin::{
      files::{
         open as open_file,
         save,
      },
      host::defer,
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
         BoxStyle,
         Button,
         ButtonStyle,
         Choice,
         Component,
         Dialog,
         DialogSize,
         Input,
         InputStyle,
         Justify,
         Mounted,
         Node,
         Scroll,
         Select,
         SelectEntry,
         Space,
         Stack,
         Text,
         TextStyle,
         UiError,
         choose,
         copy,
         open_dialog,
         open_url,
         toast,
      },
   },
};

const EXPORT_NAME: &str = "message-logger-logs-idb.json";
const IMPORT_FAILED: &str = "Error importing logs. Check the console for more information";
const LIST_HEIGHT: u32 = 520;
/// The original's list fills its dialog, which the window caps.
const FILLED: u32 = 2000;
const DELETED_COLOR: u32 = 0xFFF0_4747;
/// The action of a log's menu button on phones.
const MENU: u32 = 15;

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

   /// Its button, where there is no tab bar.
   const fn tag(self) -> Hook {
      match self {
         Tab::Deleted => Hook::LogsDeleted,
         Tab::Edited => Hook::LogsEdited,
         Tab::GhostPinged => Hook::LogsGhost,
      }
   }

   fn index(self) -> usize {
      match self {
         Tab::Deleted => 0,
         Tab::Edited => 1,
         Tab::GhostPinged => 2,
      }
   }

   /// What the original files a log under, which an export of its can be told
   /// by.
   const fn status(self) -> &'static str {
      match self {
         Tab::Deleted => "DELETED",
         Tab::Edited => "EDITED",
         Tab::GhostPinged => "GHOST_PINGED",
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
   /// The tabs where they are buttons.
   tabs:        Vec<(Tab, Node)>,
   root:        Node,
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
   places:      Places,
   /// The attachments there are copies of, and the links to those read for this
   /// dialog.
   kept:        HashSet<u64>,
   copies:      HashMap<u64, String>,
   /// How many bytes of copies may still be drawn.
   room:        usize,
   /// The logs whose spoilers were opened.
   opened:      HashSet<u64>,
}

thread_local! {
   static PAGE: RefCell<Option<Page>> = const { RefCell::new(None) };
}

/// One logged message, with its saved copy read.
struct Row {
   id:      u64,
   entry:   Entry,
   message: Option<Value>,
   author:  Author,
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

fn button(label: &str, style: ButtonStyle, active: bool, disabled: bool) -> Button {
   Button {
      label: label.to_owned(),
      icon: None,
      style,
      active,
      disabled,
   }
}

fn tab_bar(current: Tab) -> Select {
   Select {
      entries:  Tab::ALL
         .into_iter()
         .map(|tab| {
            SelectEntry {
               value: tab.index().to_string(),
               label: tab.label().to_owned(),
            }
         })
         .collect(),
      selected: Some(current.index().to_string()),
   }
}

fn tab_button(tab: Tab, current: Tab) -> Button {
   let style = if tab == current {
      ButtonStyle::Primary
   } else {
      ButtonStyle::Secondary
   };
   button(tab.label(), style, tab == current, false)
}

fn sort_label(newest: bool) -> &'static str {
   if newest { "Sort Oldest First" } else { "Sort Newest First" }
}

fn clear_shown_button(count: usize) -> Button {
   button("Clear Visible Logs", ButtonStyle::Danger, false, count == 0)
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

/// Whether `text` pings `account` by name.
pub fn mentions(text: &str, account: u64) -> bool {
   text.contains(&format!("<@{account}>")) || text.contains(&format!("<@!{account}>"))
}

pub fn pings(entry: &Entry, account: Option<u64>) -> bool {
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
   everyone || mentions(&entry.content, account)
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

/// The day a filter names, `2026-12-23` or `12/23/2026`, in the units of
/// [`rows::civil`].
fn day(value: &str) -> Option<(i64, i64, i64)> {
   let parts =
      |by: char| -> Option<Vec<i64>> { value.split(by).map(|part| part.parse().ok()).collect() };
   let (year, month, day) = if let Some([year, month, day]) = parts('-').as_deref() {
      (*year, *month, *day)
   } else if let Some([month, day, year]) = parts('/').as_deref() {
      (*year, *month, *day)
   } else {
      return None;
   };
   let real = (1970..=9999).contains(&year) && (1..=12).contains(&month) && (1..=31).contains(&day);
   real.then_some((year, month, day))
}

/// Days since 1970 of a date, near enough to compare two of them.
const fn ordinal((year, month, day): (i64, i64, i64)) -> i64 {
   let year = if month <= 2 { year - 1 } else { year };
   let month = (month + 9) % 12;
   year * 365 + year.div_euclid(4) - year.div_euclid(100)
      + year.div_euclid(400)
      + (month * 153 + 2) / 5
      + day
}

fn has_link(text: &str) -> bool {
   text.split_whitespace().any(|word| {
      word.rsplit_once('.').is_some_and(|(host, end)| {
         host.ends_with(|c: char| c.is_ascii_alphanumeric())
            && end.starts_with(|c: char| c.is_ascii_alphanumeric())
      })
   })
}

/// Whether `row` has what the original's `key:value` filter asks for, or `None`
/// for a word that is no filter.
fn filtered(row: &Row, places: &Places, key: &str, value: &str) -> Option<bool> {
   let entry = &row.entry;
   let is = |id: Option<u64>| id.is_some_and(|id| id.to_string() == value);
   let wanted = value.to_lowercase();
   let named = |name: &Option<String>| {
      name
         .as_deref()
         .is_some_and(|name| name.to_lowercase().contains(&wanted))
   };
   let sent_on = || {
      let (year, month, day, _) = rows::civil(sent(row.id));
      ordinal((year, month, day))
   };
   let away = || day(value).map(|day| sent_on() - ordinal(day));
   let list = |key: &str| {
      row.message
         .as_ref()
         .and_then(|message| message.get(key))
         .map(|list| list.items())
         .unwrap_or_default()
   };
   let files_of = |kind: &str| {
      list("attachments").iter().any(|attachment| {
         attachment
            .get("content_type")
            .and_then(|found| found.text())
            .is_some_and(|found| found.starts_with(kind))
      })
   };
   let embeds_with = |key: &str| list("embeds").iter().any(|embed| embed.get(key).is_some());
   Some(match key {
      "in" | "channel" => is(entry.channel) || places.channel_named(entry, &wanted),
      "message" => row.id.to_string() == value,
      "from" | "user" => {
         is(entry.author) || named(&row.author.username) || named(&row.author.global)
      },
      "guild" | "server" => is(places.guild_of(entry)) || places.guild_named(entry, &wanted),
      "before" => away().is_some_and(|days| days < 0),
      "after" => away().is_some_and(|days| days >= 0),
      "around" | "near" | "during" => away().is_some_and(|days| days.abs() <= 1),
      "has" => {
         match value {
            "attachment" => !entry.attachments.is_empty() || !list("attachments").is_empty(),
            "image" => files_of("image") || embeds_with("image") || embeds_with("thumbnail"),
            "video" => files_of("video") || embeds_with("video"),
            "embed" => !list("embeds").is_empty(),
            "link" => has_link(&entry.content),
            _ => false,
         }
      },
      _ => return None,
   })
}

/// The original's filter: `key:value` words narrow by place, person, time and
/// content, a `!` in front turns one around, and every other word must appear
/// in the text.
fn matches(row: &Row, places: &Places, query: &str) -> bool {
   query.split_whitespace().all(|word| {
      let (turned, plain) = word
         .strip_prefix('!')
         .map_or((false, word), |rest| (true, rest));
      if let Some((key, value)) = plain.split_once(':').filter(|(_, value)| !value.is_empty())
         && let Some(found) = filtered(row, places, key, value)
      {
         return found != turned;
      }
      row.entry
         .content
         .to_lowercase()
         .contains(&word.to_lowercase())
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

/// Every logged message, from memory first and then from `saved`. A message in
/// memory that was compared with the database already is the newer of the two,
/// even with no history left. One the cleanup took off the logs is in neither.
fn logged(saved: Option<&HashMap<u64, Entry>>) -> (Vec<(u64, Entry)>, Option<u64>) {
   STATE.with_borrow(|state| {
      let listed = |entry: &Entry| has_history(entry) && !placeholder(entry);
      let mut all: Vec<(u64, Entry)> = state
         .seen
         .iter()
         .filter(|(id, entry)| listed(entry) && !history::cleaned(**id))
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

/// The logs of `tab`, or all of them, that `query` finds, by when they were
/// sent.
fn collect(
   (seen, account): (Vec<(u64, Entry)>, Option<u64>),
   tab: Option<Tab>,
   places: &Places,
   query: &str,
   newest: bool,
) -> Vec<Row> {
   let mut found: Vec<(u64, Entry)> = seen
      .into_iter()
      .filter(|(_, entry)| tab.is_none_or(|tab| in_tab(tab, entry, account)))
      .collect();
   found.sort_by(|(a, _), (b, _)| if newest { b.cmp(a) } else { a.cmp(b) });
   let mut rows = Vec::with_capacity(found.len());
   for (id, entry) in found {
      let message = entry.message.as_deref().and_then(Value::parse);
      let row = Row {
         id,
         author: Author::of(message.as_ref()),
         message,
         entry,
      };
      if query.trim().is_empty() || matches(&row, places, query) {
         rows.push(row);
      }
   }
   rows
}

/// Whether `row` draws its author, as a message does unless the one drawn
/// before it is by the same person and less than five minutes away.
fn starts(row: &Row, before: Option<&Row>) -> bool {
   const APART: u64 = 5 * 60 * 1000;
   before.is_none_or(|before| {
      before.entry.author != row.entry.author || sent(before.id).abs_diff(sent(row.id)) >= APART
   })
}

/// `parts` on one line, every other one bold, in the middle of the list.
fn note(parts: &[&str]) -> Result<Node, UiError> {
   let line = put(BoxStyle {
      justify: Justify::Center,
      fill: true,
      ..ROW_BOX
   })?;
   for (at, part) in parts.iter().enumerate() {
      let weight = if at % 2 == 1 { 700 } else { 400 };
      line.insert(&label(part, 20, weight, Some("text-default"))?, None);
   }
   Ok(line)
}

/// The original's note for no logs at all: "Empty eh", its info icon, and
/// Import Logs.
fn draw_empty(list: &Node, searching: bool) -> Result<(), UiError> {
   list.insert(&note(&["Empty eh"])?, None);
   if searching {
      return Ok(());
   }
   let line = put(BoxStyle {
      gap: 8,
      align: Align::Center,
      justify: Justify::Center,
      fill: true,
      ..ROW_BOX
   })?;
   let press = Component::Button(button("Import Logs", ButtonStyle::Primary, false, false));
   line.insert(&Node::create(Hook::LogsImport.into(), &press)?, None);
   let info = Component::Button(Button {
      label:    "Reads a file of exported logs, from here or from Equicord. Importing won't \
                 overwrite existing logs"
         .to_owned(),
      icon:     Some(Icon::Mana("CircleInformation".to_owned())),
      style:    ButtonStyle::Icon,
      active:   false,
      disabled: false,
   });
   line.insert(&Node::create(Hook::LogsStatic.into(), &info)?, None);
   list.insert(&line, None);
   Ok(())
}

fn plain(text: impl Into<String>, style: TextStyle, color: Option<u32>) -> Result<Node, UiError> {
   Node::create(
      Hook::LogsStatic.into(),
      &Component::Text(Text {
         value: text.into(),
         style,
         color,
      }),
   )
}

/// A log on phones, which have none of what [`rows::draw`] is made of.
fn draw_plain(row: &Row, tab: Tab, index: u32) -> Result<Node, UiError> {
   let create = |component| Node::create(Hook::LogsStatic.into(), &component);
   let item = create(Component::Column(stack(Space::Xs, Align::Stretch)))?;
   let top = create(Component::Row(stack(Space::Sm, Align::Center)))?;
   let name = row.author.name().map_or_else(
      || {
         row.entry
            .author
            .map_or_else(|| "Unknown User".to_owned(), |id| id.to_string())
      },
      str::to_owned,
   );
   top.insert(&plain(name, TextStyle::Label, None)?, None);
   top.insert(
      &plain(rows::time(sent(row.id)), TextStyle::Muted, None)?,
      None,
   );
   let menu = Component::Button(Button {
      label:    "Message Logger".to_owned(),
      icon:     Some(Icon::Mana("MoreHorizontal".to_owned())),
      style:    ButtonStyle::Icon,
      active:   false,
      disabled: false,
   });
   top.insert(
      &Node::create(Hook::LogsRow(index, MENU).into(), &menu)?,
      None,
   );
   item.insert(&top, None);
   let red = (row.entry.deleted_at.is_some() && tab != Tab::Edited).then_some(DELETED_COLOR);
   for change in row.entry.changes.iter().filter(|change| !change.removed) {
      item.insert(
         &plain(format!("{} (edited)", change.text), TextStyle::Muted, None)?,
         None,
      );
   }
   if !row.entry.content.is_empty() {
      item.insert(
         &plain(row.entry.content.as_str(), TextStyle::Body, red)?,
         None,
      );
   }
   for attachment in &row.entry.attachments {
      let line = format!("Attachment: {}", attachment.filename);
      item.insert(&plain(line, TextStyle::Muted, red)?, None);
   }
   for change in row.entry.changes.iter().filter(|change| change.removed) {
      item.insert(
         &plain(format!("Removed {}", change.text), TextStyle::Muted, None)?,
         None,
      );
   }
   Ok(item)
}

fn draw_plain_list(page: &mut Page, list: &Node) -> Result<(), UiError> {
   let Some(saved) = &page.saved else {
      let loading = format!("Loading {} Logs...", page.tab.label());
      list.insert(&plain(loading, TextStyle::Body, None)?, None);
      return Ok(());
   };
   let found = logged(Some(saved));
   if found.0.is_empty() {
      list.insert(&plain("Empty eh", TextStyle::Heading, None)?, None);
   }
   let rows = collect(
      found,
      Some(page.tab),
      &page.places,
      &page.query,
      page.newest,
   );
   if rows.is_empty() {
      let (next, last) = page.tab.others();
      let none = format!("No results in {}.", page.tab.label());
      list.insert(&plain(none, TextStyle::Heading, None)?, None);
      let other = format!("Maybe try {} or {}", next.label(), last.label());
      list.insert(&plain(other, TextStyle::Body, None)?, None);
      return Ok(());
   }
   for (index, row) in (0u32..).zip(rows.iter().take(page.shown)) {
      list.insert(&draw_plain(row, page.tab, index)?, None);
      page.visible.push((row.id, row.entry.clone()));
   }
   if rows.len() > page.shown {
      let more = Component::Button(button("Load More", ButtonStyle::Secondary, false, false));
      list.insert(&Node::create(Hook::LogsMore.into(), &more)?, None);
   }
   Ok(())
}

fn draw_list(page: &mut Page, list: &Node) -> Result<(), UiError> {
   page.visible.clear();
   if !desktop() {
      return draw_plain_list(page, list);
   }
   let Some(saved) = &page.saved else {
      // As tall as a full list, so the tabs don't move from under the pointer
      // when the logs arrive.
      let room = put(BoxStyle {
         height: Some(FILLED),
         ..COLUMN_BOX
      })?;
      room.insert(
         &note(&[&format!("Loading {} Logs...", page.tab.label())])?,
         None,
      );
      list.insert(&room, None);
      return Ok(());
   };
   let found = logged(Some(saved));
   if found.0.is_empty() {
      draw_empty(list, !page.query.is_empty())?;
   }
   let rows = collect(
      found,
      Some(page.tab),
      &page.places,
      &page.query,
      page.newest,
   );
   if rows.is_empty() {
      let (next, last) = page.tab.others();
      let notes = put(BoxStyle {
         gap: 3,
         ..COLUMN_BOX
      })?;
      notes.insert(&note(&["No results in ", page.tab.label(), "."])?, None);
      notes.insert(
         &note(&["Maybe try ", next.label(), " or ", last.label()])?,
         None,
      );
      list.insert(&notes, None);
      return Ok(());
   }
   let options = Options::load();
   let mut before = None;
   for (index, row) in (0u32..).zip(rows.iter().take(page.shown)) {
      let log = Shown {
         id:      row.id,
         entry:   &row.entry,
         message: row.message.as_ref(),
         author:  &row.author,
         starts:  starts(row, before),
         copies:  &page.copies,
         opened:  page.opened.contains(&row.id),
      };
      list.insert(
         &rows::draw(&log, &page.places, index, options.delete_style, options.show_from)?,
         None,
      );
      page.visible.push((row.id, row.entry.clone()));
      before = Some(row);
   }
   if rows.len() > page.shown {
      let more = Component::Button(button("Load More", ButtonStyle::Primary, false, false));
      let wide = put(BoxStyle {
         margin: (16, 0),
         ..COLUMN_BOX
      })?;
      wide.insert(&Node::create(Hook::LogsMore.into(), &more)?, None);
      list.insert(&wide, None);
   }
   Ok(())
}

fn draw_body(page: &mut Page) -> Result<Node, String> {
   let scroll = node(
      Hook::LogsStatic,
      &Component::Scroll(Scroll {
         max_height: Some(if desktop() { FILLED } else { LIST_HEIGHT }),
         columns:    1,
      }),
   )?;
   let list = if desktop() {
      put(BoxStyle {
         padding: (0, 36),
         ..COLUMN_BOX
      })
      .map_err(|err| err.name().to_owned())?
   } else {
      node(
         Hook::LogsStatic,
         &Component::Column(stack(Space::Md, Align::Stretch)),
      )?
   };
   draw_list(page, &list).map_err(|err| err.name().to_owned())?;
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
         if !unread(page).is_empty() {
            defer(Hook::LogsPictures.into(), 0);
         }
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

/// Reads the saved logs into the open dialog, then the names of where they are
/// from.
pub async fn load() {
   let saved: HashMap<u64, Entry> = history::logged().await.into_iter().collect();
   let (all, _) = logged(Some(&saved));
   let places = Places::read(
      all.iter()
         .map(|(_, entry)| (entry.channel, entry.guild, entry.author))
         .collect(),
   )
   .await;
   let kept = pictures::kept().await;
   PAGE.with_borrow_mut(|page| {
      if let Some(page) = page {
         page.saved = Some(saved);
         page.places = places;
         page.kept = kept;
         redraw(page);
      }
   });
}

/// The attachments drawn whose copy is still to be read.
fn unread(page: &Page) -> Vec<u64> {
   if page.kept.is_empty() {
      return Vec::new();
   }
   page
      .visible
      .iter()
      .flat_map(|(_, entry)| &entry.attachments)
      .map(|attachment| attachment.id)
      .filter(|id| page.kept.contains(id) && !page.copies.contains_key(id))
      .collect()
}

/// Reads the copies of the attachments drawn, and draws them.
pub async fn load_pictures() {
   let (ids, started) = PAGE
      .with_borrow(|page| page.as_ref().map(|page| (unread(page), page.room)))
      .unwrap_or_default();
   if ids.is_empty() {
      return;
   }
   let mut room = started;
   let (found, unread) = pictures::shown(ids.clone(), &mut room).await;
   PAGE.with_borrow_mut(|page| {
      if let Some(page) = page {
         // One that is no picture, or had no room, is not asked for again.
         page.kept.retain(|id| unread.contains(id) || !ids.contains(id));
         page.room = page.room.saturating_sub(started - room);
         if !found.is_empty() {
            page.copies.extend(found);
            redraw(page);
         }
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

/// Takes the saved logs the cleanup deleted, which `takes` tells, out of the
/// open dialog. `gone` says it took some in memory off too.
pub fn clean(gone: bool, takes: impl Fn(u64, &Entry) -> bool) {
   PAGE.with_borrow_mut(|page| {
      if let Some(page) = page {
         let mut fewer = false;
         if let Some(saved) = &mut page.saved {
            let count = saved.len();
            saved.retain(|id, entry| !takes(*id, entry));
            fewer = saved.len() < count;
         }
         if gone || fewer {
            redraw(page);
         }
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
   let named = |err: UiError| err.name().to_owned();
   // First, so it is drawn in the title's place, as the original's.
   let mut tabs = Vec::new();
   if desktop() {
      let bar = Node::create_tab_bar(Hook::LogsTabs.into(), &tab_bar(Tab::Deleted));
      root.insert(&bar.map_err(named)?, None);
   } else {
      let bar = node(
         Hook::LogsStatic,
         &Component::Row(stack(Space::Sm, Align::Center)),
      )?;
      for tab in Tab::ALL {
         let press = node(tab.tag(), &Component::Button(tab_button(tab, Tab::Deleted)))?;
         bar.insert(&press, None);
         tabs.push((tab, press));
      }
      root.insert(&bar, None);
   }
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
      &Component::Button(button("Clear All Logs", ButtonStyle::Danger, true, false)),
   )?;
   footer.insert(&clear_all, None);

   let mounted = open_dialog(
      &Dialog {
         title:    if desktop() { String::new() } else { "Message Logger".to_owned() },
         subtitle: None,
         size:     DialogSize::Medium,
      },
      &root,
      Some(&footer),
   )
   .map_err(|err| err.name().to_owned())?;
   let mut page = Page {
      _mounted: mounted,
      tabs,
      root,
      sort,
      clear_shown,
      body: None,
      tab: Tab::Deleted,
      query,
      newest,
      shown: logs_at_once(),
      visible: Vec::new(),
      saved: None,
      places: Places::default(),
      kept: HashSet::new(),
      copies: HashMap::new(),
      room: pictures::ROOM,
      opened: HashSet::new(),
   };
   redraw(&mut page);
   PAGE.set(Some(page));
   defer(Hook::LogsLoad.into(), 0);
   Ok(())
}

/// Asks before clearing, as the original's alert.
pub async fn confirm(body: String) -> bool {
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

/// The right-click menu on log `index` where there is no right click.
async fn row_menu(index: u32) {
   let Some((entry, guild)) = PAGE.with_borrow(|page| {
      let page = page.as_ref()?;
      let (_, entry) = page.visible.get(usize::try_from(index).ok()?)?;
      Some((entry.clone(), page.places.guild_of(entry)))
   }) else {
      return;
   };
   let (actions, choices): (Vec<u32>, Vec<Choice>) = rows::actions(&entry, guild)
      .map(|(at, name, danger)| {
         (at, Choice {
            label: name.to_owned(),
            icon: None,
            danger,
         })
      })
      .unzip();
   if let Some(picked) = choose(None, None, choices).await
      && let Some(action) = usize::try_from(picked).ok().and_then(|at| actions.get(at))
   {
      act(index, *action);
   }
}

fn switch_tab(tab: Tab) {
   let shown = logs_at_once();
   PAGE.with_borrow_mut(|page| {
      if let Some(page) = page {
         page.tab = tab;
         page.shown = shown;
         for (each, press) in &page.tabs {
            let _ = press.update(&Component::Button(tab_button(*each, tab)));
         }
         redraw(page);
      }
   });
}

/// What a row of the right-click menu on log `index` does.
fn act(index: u32, action: u32) {
   let Some((id, entry, guild)) = PAGE.with_borrow(|page| {
      let page = page.as_ref()?;
      let (id, entry) = page.visible.get(usize::try_from(index).ok()?)?.clone();
      let guild = page.places.guild_of(&entry);
      Some((id, entry, guild))
   }) else {
      return;
   };
   let copied = |value: &str| {
      copy(value);
      say("Copied to clipboard!", ToastKind::Success);
   };
   let copy_id = |value: Option<u64>| {
      if let Some(value) = value {
         copied(&value.to_string());
      }
   };
   let go = |link: &str, failed: &str| {
      if let Err(err) = open_url(link) {
         write(Level::Warn, &format!("{failed} {}", err.name()));
         toast(failed);
      } else {
         PAGE.set(None);
      }
   };
   match action {
      0 => {
         let Some(channel) = entry.channel else {
            return;
         };
         let place = guild.map_or_else(|| "@me".to_owned(), |guild| guild.to_string());
         go(
            &format!("discord://-/channels/{place}/{channel}/{id}"),
            "Failed to jump to the message.",
         );
      },
      1 => {
         if let Some(author) = entry.author {
            go(&format!("discord://-/users/{author}"), "Failed to open the profile.");
         }
      },
      2 => copied(&entry.content),
      3 => copy_id(entry.author),
      4 => copy_id(Some(id)),
      5 => copy_id(entry.channel),
      6 => copy_id(guild),
      7 => clear(&[id]),
      rows::OPEN_SPOILERS => PAGE.with_borrow_mut(|page| {
         if let Some(page) = page
            && page.opened.insert(id)
         {
            redraw(page);
         }
      }),
      _ => {},
   }
}

/// Handles input in the logs. Returns false for tags the logs do not own.
pub async fn event(tag: Hook, event: crate::ui_handler::Event) -> bool {
   use crate::ui_handler::Event;

   match (tag, event) {
      (Hook::LogsRoot, Event::Dismissed) => {
         PAGE.set(None);
      },
      (Hook::LogsTabs, Event::Input(value) | Event::Submit(value)) => {
         let Some(tab) = Tab::ALL.into_iter().find(|tab| tab.index().to_string() == value) else {
            return true;
         };
         switch_tab(tab);
      },
      (Hook::LogsDeleted, Event::Press) => switch_tab(Tab::Deleted),
      (Hook::LogsEdited, Event::Press) => switch_tab(Tab::Edited),
      (Hook::LogsGhost, Event::Press) => switch_tab(Tab::GhostPinged),
      (Hook::LogsImport, Event::Press) => import().await,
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
      (Hook::LogsRow(index, MENU), Event::Press) => row_menu(index).await,
      (Hook::LogsRow(index, action), Event::Press) => act(index, action),
      (
         Hook::LogsRoot
         | Hook::LogsStatic
         | Hook::LogsTabs
         | Hook::LogsDeleted
         | Hook::LogsEdited
         | Hook::LogsGhost
         | Hook::LogsImport
         | Hook::LogsSearch
         | Hook::LogsSort
         | Hook::LogsMore
         | Hook::LogsClearVisible
         | Hook::LogsClear
         | Hook::LogsRow(..),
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

/// The saved copy with the fields the original keeps on its own, so that
/// Equicord reads the export too.
fn portable(row: &Row) -> Option<String> {
   let message = Value::parse(&row.message.as_ref()?.to_text())?;
   let edits: Vec<String> = row
      .entry
      .changes
      .iter()
      .filter(|change| !change.removed)
      .map(|change| {
         format!(
            "{{\"content\":{},\"timestamp\":{}}}",
            json_string(&change.text),
            json_string(&import::iso(change.at))
         )
      })
      .collect();
   message.set("editHistory", &format!("[{}]", edits.join(",")));
   message.set("content", &json_string(&row.entry.content));
   message.set("guildId", &id_or_null(row.entry.guild));
   if row.entry.channel.is_some() {
      message.set("channel_id", &id_or_null(row.entry.channel));
   }
   if !row.entry.gone.is_empty()
      && let Some(attachments) = message.get("attachments").map(|list| list.items())
   {
      for attachment in &attachments {
         let id = attachment.get("id").and_then(|id| id.unsigned());
         if id.is_some_and(|id| row.entry.gone.contains(&id)) {
            attachment.set("deleted", "true");
         }
      }
      message.set("attachments", &attachments.to_json());
   }
   if let Some(at) = row.entry.deleted_at {
      message.set("deleted", "true");
      message.set("deletedTimestamp", &json_string(&import::iso(at)));
   }
   Some(message.to_text())
}

/// One record in the export: Discord's message object when the logger kept it, with the
/// logger's fields beside it.
fn record(row: &Row, account: Option<u64>) -> String {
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
   let status = Tab::ALL
      .into_iter()
      .find(|tab| in_tab(*tab, &row.entry, account))
      .unwrap_or(Tab::Edited)
      .status();
   format!(
      "{{\"message_id\":{},\"channel_id\":{},\"guild_id\":{},\"author_id\":{},\"author\":{},\
       \"status\":\"{status}\",\"content\":{},\"deleted\":{},\"deleted_at\":{},\
       \"edit_history\":[{}],\"removed_attachments\":[{}],\"message\":{}}}",
      json_string(&row.id.to_string()),
      id_or_null(row.entry.channel),
      id_or_null(row.entry.guild),
      id_or_null(row.entry.author),
      row.author.name().map_or_else(|| "null".to_owned(), json_string),
      json_string(&row.entry.content),
      row.entry.deleted_at.is_some(),
      row.entry.deleted_at.map_or_else(|| "null".to_owned(), |at| at.to_string()),
      history.join(","),
      attachments.join(","),
      portable(row).unwrap_or_else(|| "null".to_owned()),
   )
}

/// Adds the logs in a file the user picks to the saved ones.
pub async fn import() {
   ensure_account();
   if !Options::load().keep_across_restarts {
      toast("Turn on Save Messages first");
      return;
   }
   let picked = match open_file("Import Logs".to_owned(), vec!["json".to_owned()]).await {
      Ok(Some(picked)) => picked,
      Ok(None) => return,
      Err(err) => {
         write(Level::Warn, &format!("importing logs: {err}"));
         say(IMPORT_FAILED, ToastKind::Critical);
         return;
      },
   };
   let file = String::from_utf8(picked.bytes)
      .ok()
      .and_then(|text| Value::parse(text.trim_start_matches('\u{feff}')));
   let Some(file) = file else {
      write(Level::Warn, "importing logs: the file is no JSON");
      say(IMPORT_FAILED, ToastKind::Critical);
      return;
   };
   let found = import::read(&file);
   if found.is_empty() {
      say("No messages found in log file", ToastKind::Critical);
      return;
   }
   let all = found.len();
   match history::add(found).await {
      Ok(0) => toast("Those logs are here already, or older than Days to keep"),
      Ok(added) if added < all => {
         say(
            &format!("Imported {added} of {all} logs"),
            ToastKind::Success,
         )
      },
      Ok(added) => {
         say(
            &format!("Successfully imported {added} logs"),
            ToastKind::Success,
         )
      },
      Err(err) => {
         write(Level::Warn, &format!("saving imported logs: {err}"));
         say(IMPORT_FAILED, ToastKind::Critical);
      },
   }
   load().await;
}

/// Saves every logged message to a JSON file through the host's save dialog.
pub async fn export() {
   ensure_account();
   let saved = history::logged().await.into_iter().collect();
   let all = logged(Some(&saved));
   let account = all.1;
   let rows = collect(all, None, &Places::default(), "", false);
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
      out.push_str(&record(row, account));
   }
   out.push_str("\n  ]\n}\n");
   match save(EXPORT_NAME.to_owned(), out.into_bytes()).await {
      Ok(_) => say("Successfully exported logs", ToastKind::Success),
      Err(err) => {
         write(Level::Warn, &format!("exporting the logs: {err}"));
         say(
            "Error exporting logs. Check the console for more information",
            ToastKind::Critical,
         );
      },
   }
}
