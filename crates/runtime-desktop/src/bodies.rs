//! What a plugin draws in place of a message's text: the `message-body` area
//! of the plugin surfaces.
//!
//! Discord names the box around a message's text `message-content-{message}`,
//! so as one's layout begins its own children are hidden and the plugin's
//! blocks are drawn there instead: markup as Discord draws it, and tables,
//! which Discord has none of. One whose text a plugin has not seen yet is
//! reported as `drawn` first, once for each text it gets.

use std::{
   collections::{
      HashMap,
      HashSet,
   },
   ffi::c_void,
   sync::{
      Arc,
      LazyLock,
      Mutex,
      MutexGuard,
      PoisonError,
      atomic::{
         AtomicBool,
         AtomicU64,
         AtomicUsize,
         Ordering,
      },
      mpsc,
   },
};

use phoenix_runtime::{
   Surface,
   SurfaceCall,
   SurfaceError,
   SurfaceListener,
   markup,
};

use crate::{
   gpui::{
      self,
      RawDiv,
      RcFnVtbl,
      zoomed,
   },
   markup::Prepared,
   modal,
   popout,
   scrolling::Handle,
   surfaces,
   views::Put,
};

const DRAWN: &str = "drawn";
/// Its listeners' plugins may say which messages are deleted.
const DELETED: &str = "deleted";
/// What the name of a message's text starts with, before the message.
const PREFIX: &[u8] = b"message-content-";
/// Messages kept, past which all are asked for again.
const MOST: usize = 2048;
/// A cell's text and lines, at Discord's own text size.
const TEXT_PX: f32 = 14.0;
/// A cell is this wide at most, before its padding.
const CELL_MOST: f32 = 440.0;
const PAD_X: f32 = 8.0;
const PAD_Y: f32 = 5.0;
/// Room for letters drawn wider than they were measured.
const SLACK: f32 = 1.04;
/// How much wider a heading's heavier letters are.
const HEAVY: f32 = 1.05;
/// The fade over an edge with more behind it.
const FADE: f32 = 30.0;
const BAR: f32 = 8.0;

static TOGGLE_VTBL: RcFnVtbl = RcFnVtbl::zst(press_toggle as *const c_void);
static THUMB_VTBL: RcFnVtbl = RcFnVtbl::zst(press_thumb as *const c_void);

/// How many listen for messages. None is drawn into without one.
static LISTENING: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum Align {
   Left,
   Center,
   Right,
}

#[derive(Debug, serde::Deserialize)]
struct TablePart {
   #[serde(default)]
   header: Vec<String>,
   #[serde(default)]
   align:  Vec<Option<Align>>,
   rows:   Vec<Vec<String>>,
   /// The table as it was written.
   raw:    String,
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum Part {
   Text(String),
   Table(TablePart),
}

#[derive(Debug, serde::Deserialize)]
struct Set {
   message: String,
   blocks:  Vec<Part>,
   /// Tables get buttons that switch between them and what was written.
   #[serde(default)]
   toggle:  bool,
}

#[derive(Debug, serde::Deserialize)]
struct Forget {
   #[serde(default)]
   message: Option<String>,
}

#[derive(Debug, serde::Deserialize)]
struct Marked {
   ids: Vec<String>,
}

/// What a message's JSON holds that matters here.
#[derive(serde::Deserialize)]
struct Written {
   #[serde(default)]
   content:          String,
   #[serde(default)]
   edited_timestamp: Option<String>,
}

type Cell = Option<Arc<Prepared>>;

struct Table {
   /// Names it to its buttons and its scroll position.
   id:     u64,
   header: Vec<Cell>,
   align:  Vec<Option<Align>>,
   rows:   Vec<Vec<Cell>>,
   /// How wide each column is with its padding.
   widths: Vec<f32>,
   raw:    Cell,
}

impl Drop for Table {
   fn drop(&mut self) {
      raw().remove(&self.id);
      GONE
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .push(self.id);
   }
}

enum Block {
   Text(Arc<Prepared>),
   Table(Table),
}

struct Body {
   blocks: Vec<Block>,
   toggle: bool,
}

struct Held {
   /// The message's JSON as last looked at, by which a change is noticed.
   json:   Option<Arc<str>>,
   text:   String,
   edited: bool,
   body:   Option<Arc<Body>>,
}

static BODIES: LazyLock<Mutex<HashMap<u64, Held>>> = LazyLock::new(Mutex::default);
/// Tables no longer drawn, whose scroll positions go on the UI thread.
static GONE: Mutex<Vec<u64>> = Mutex::new(Vec::new());
/// Tables shown as they were written.
static RAW: LazyLock<Mutex<HashSet<u64>>> = LazyLock::new(Mutex::default);

/// Messages plugins keep in the chat after they were deleted, by plugin.
static DELETED_IDS: LazyLock<Mutex<HashMap<String, HashSet<u64>>>> =
   LazyLock::new(Mutex::default);

fn deleted_ids() -> MutexGuard<'static, HashMap<String, HashSet<u64>>> {
   DELETED_IDS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a message's JSON ends with when a plugin keeps it deleted.
const FLAG: &str = ",\"deleted\":true}";

/// `json` of message `id`, saying whether a plugin keeps it after it was
/// deleted.
pub fn flagged(json: String, id: u64) -> String {
   let deleted = deleted_ids().values().any(|ids| ids.contains(&id));
   flag(json, deleted)
}

fn flag(mut json: String, deleted: bool) -> String {
   if json.ends_with(FLAG) != deleted {
      if deleted {
         if json.len() > 2 && json.ends_with('}') {
            json.truncate(json.len() - 1);
            json.push_str(FLAG);
         }
      } else {
         json.truncate(json.len() - FLAG.len());
         json.push('}');
      }
   }
   json
}

/// Whether `plugin` listens for deleted messages, and so may keep some.
fn keeps_deleted(plugin: &str) -> bool {
   surfaces::of(Surface::MessageBody, DELETED)
      .iter()
      .any(|listener| listener.plugin == plugin)
}

/// Makes `ids` the messages `plugin` keeps after they were deleted.
fn keep_deleted(plugin: &str, ids: &HashSet<u64>) {
   let mut held = deleted_ids();
   let before = if ids.is_empty() {
      held.remove(plugin)
   } else {
      held.insert(plugin.to_owned(), ids.clone())
   }
   .unwrap_or_default();
   drop(held);
   for &id in ids.symmetric_difference(&before) {
      crate::rows::flag(id);
   }
}

fn bodies() -> MutexGuard<'static, HashMap<u64, Held>> {
   BODIES.lock().unwrap_or_else(PoisonError::into_inner)
}

fn raw() -> MutexGuard<'static, HashSet<u64>> {
   RAW.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs an operation of the area.
pub fn call(call: &SurfaceCall<'_>) -> Result<String, SurfaceError> {
   let number = |text: &str| text.parse::<u64>().map_err(|_| SurfaceError::Invalid);
   match call.op {
      "set" => {
         let set: Set = serde_json::from_str(call.args).map_err(|_| SurfaceError::Invalid)?;
         let message = number(&set.message)?;
         // Names are looked up in Discord's cache, not under the lock.
         let body = Arc::new(Body {
            blocks: set
               .blocks
               .into_iter()
               .filter_map(|part| block(part, message))
               .collect(),
            toggle: set.toggle,
         });
         if let Some(held) = bodies().get_mut(&message) {
            held.body = Some(body);
         }
      },
      "forget" => {
         let forget: Forget = serde_json::from_str(call.args).map_err(|_| SurfaceError::Invalid)?;
         match forget.message {
            Some(message) => {
               let message = number(&message)?;
               bodies().remove(&message);
            },
            None => clear(),
         }
      },
      "mark-deleted" => {
         let marked: Marked = serde_json::from_str(call.args).map_err(|_| SurfaceError::Invalid)?;
         if !keeps_deleted(call.plugin) {
            return Err(SurfaceError::Invalid);
         }
         let ids = marked
            .ids
            .iter()
            .map(|id| number(id))
            .collect::<Result<_, _>>()?;
         keep_deleted(call.plugin, &ids);
         return Ok("null".to_owned());
      },
      other => return Err(surfaces::unhooked(Surface::MessageBody, other)),
   }
   crate::accessories::invalidate_discord_windows();
   Ok("null".to_owned())
}

/// Starts `listener`'s events, refusing kinds this build does not hook.
pub fn listened(listener: &SurfaceListener) -> Result<(), SurfaceError> {
   if listener.kind == DELETED {
      return Ok(());
   }
   if listener.kind != DRAWN {
      return Err(surfaces::unhooked(Surface::MessageBody, &listener.kind));
   }
   if !crate::elements::supported() || gpui::layout().is_none() {
      return Err(SurfaceError::NotFoundInThisBuild);
   }
   LISTENING.fetch_add(1, Ordering::AcqRel);
   // The hook that lays them out goes in, and out, at the next flush.
   crate::mana_theme::request_apply();
   crate::accessories::invalidate_discord_windows();
   Ok(())
}

/// Stops what [`listened`] started, and gives the messages their text back
/// with the last.
pub fn unlistened(listener: &SurfaceListener) {
   if listener.kind == DELETED {
      if !keeps_deleted(&listener.plugin) {
         keep_deleted(&listener.plugin, &HashSet::new());
      }
      return;
   }
   if LISTENING.fetch_sub(1, Ordering::AcqRel) == 1 {
      clear();
      crate::mana_theme::request_apply();
      crate::accessories::invalidate_discord_windows();
   }
}

fn clear() {
   bodies().clear();
   raw().clear();
}

/// Whether messages may be drawn by a plugin.
pub fn wanted() -> bool {
   LISTENING.load(Ordering::Acquire) > 0 || versioning()
}

/// A plugin gave earlier versions of a message as markdown.
static VERSIONED: AtomicBool = AtomicBool::new(false);

/// Has earlier versions drawn above the text of their messages from here on.
pub fn versioned() {
   if draws_versions() && !VERSIONED.swap(true, Ordering::AcqRel) {
      crate::mana_theme::request_apply();
   }
}

fn versioning() -> bool {
   VERSIONED.load(Ordering::Acquire)
      && phoenix_runtime::wasm_decorates(phoenix_runtime::Decoration::MessageEdits)
}

/// Whether this build can draw above a message's text.
pub fn draws_versions() -> bool {
   crate::elements::supported() && gpui::layout().is_some()
}

/// Whether the earlier versions of `message` are drawn here, which takes a
/// message with a text, and element rules that were not switched off since.
pub fn has_versions(message: u64) -> bool {
   versioning()
      && draws_versions()
      && crate::accessories::cached_versions(message).is_some()
      && crate::rows::json(message)
         .and_then(|json| serde_json::from_str::<Written>(&json).ok())
         .is_some_and(|written| !written.content.trim().is_empty())
}

fn block(part: Part, message: u64) -> Option<Block> {
   static NEXT: AtomicU64 = AtomicU64::new(1);
   let part = match part {
      Part::Text(text) => return crate::markup::prepare(&text, message).map(Block::Text),
      Part::Table(part) => part,
   };
   let cells = |row: &[String]| {
      row.iter()
         .map(|cell| crate::markup::prepare_inline(cell, message))
         .collect::<Vec<_>>()
   };
   let header = cells(&part.header);
   let rows = part.rows.iter().map(|row| cells(row)).collect::<Vec<_>>();
   Some(Block::Table(Table {
      id: NEXT.fetch_add(1, Ordering::Relaxed),
      widths: widths(&header, &rows),
      header,
      align: part.align,
      rows,
      raw: crate::markup::prepare(&format!("```markdown\n{}\n```", part.raw), message),
   }))
}

/// How wide each column is: as its widest cell on one line, up to
/// [`CELL_MOST`], and its padding.
fn widths(header: &[Cell], rows: &[Vec<Cell>]) -> Vec<f32> {
   let columns = rows
      .iter()
      .map(Vec::len)
      .chain([header.len()])
      .max()
      .unwrap_or(0);
   (0..columns)
      .map(|at| {
         let head = header.get(at).map_or(0.0, |cell| across(cell) * HEAVY);
         let widest = rows
            .iter()
            .filter_map(|row| row.get(at))
            .map(across)
            .fold(head, f32::max);
         let text = (widest * SLACK).ceil().min(CELL_MOST);
         2.0f32.mul_add(PAD_X, text) + 1.0
      })
      .collect()
}

/// How wide `cell`'s text is on one line.
fn across(cell: &Cell) -> f32 {
   let Some(cell) = cell else {
      return 0.0;
   };
   let plain = markup::plain(
      &cell.markup,
      &cell.names,
      &crate::markup::clock(),
      crate::markup::now(),
   );
   crate::tab_bar::wide(&plain, TEXT_PX)
}

/// The message in the name of the box around its text.
fn named(name: &[u8]) -> Option<u64> {
   std::str::from_utf8(name.strip_prefix(PREFIX)?)
      .ok()?
      .parse()
      .ok()
}

/// Draws a plugin's blocks in place of a message's text among the children of
/// `div`, or reports the text. Whether it drew any. `row` in a message's row.
///
/// # Safety
/// `div` is a live `Div` whose layout begins, on the UI thread.
pub unsafe fn lay_out(div: *mut u8, row: bool) -> bool {
   // SAFETY: the caller's live `Div`, before it reads its children.
   unsafe {
      crate::views::swap_named(div, &[PREFIX], row, &|name| {
         let message = named(name)?;
         let body = (LISTENING.load(Ordering::Acquire) > 0)
            .then(|| body_of(message))
            .flatten();
         let versions = versioning()
            .then(|| crate::accessories::cached_versions(message))
            .flatten();
         if body.is_none() && versions.is_none() {
            return None;
         }
         // The text a plugin set for the message goes before its own with
         // what changed.
         let above = body.is_none()
            && versions
               .as_ref()
               .is_some_and(|(versions, _)| versions.current.is_none());
         let element = gpui::with_app(gpui::known_app(), || {
            let mut column = gpui::v_stack(0.0)?;
            if let Some((versions, color)) = &versions {
               column = draw_versions(column, message, versions, *color, body.is_none());
            }
            if let Some((body, edited)) = &body {
               column = gpui::push_div(column, draw(body, *edited)?);
            }
            Some(column)
         })
         .and_then(gpui::div_any)?;
         Some(if above { Put::Above(element) } else { Put::Over(element) })
      })
   }
}

/// What the names of a message's boxes start with that are no `Div`s, before
/// the message.
#[cfg(x86_desktop)]
const HELD: [&[u8]; 1] = [PREFIX];

/// Whether `pattern` is of boxes that are no `Div`s of their own.
#[cfg(x86_desktop)]
pub fn is_held(pattern: &str) -> bool {
   HELD
      .iter()
      .any(|prefix| {
         pattern.as_bytes().starts_with(prefix)
            || pattern
               .strip_suffix('*')
               .is_some_and(|start| prefix.starts_with(start.as_bytes()))
      })
}

/// Puts those boxes among the children of `div` that something goes in, or
/// hears of, in a `Div` with the name Discord gives them, so that what goes by
/// the names of `Div`s finds them. Discord makes one of a text's box itself
/// only while something reads the app for assistive technology. `row` in a
/// message's row.
///
/// # Safety
/// `div` is a live `Div` named `own` whose layout begins, on the UI thread.
#[cfg(x86_desktop)]
pub unsafe fn name_held(div: *mut u8, own: Option<&[u8]>, row: bool) {
   if own.is_some_and(|own| HELD.iter().any(|prefix| own.starts_with(prefix))) {
      return;
   }
   // SAFETY: the caller's live `Div`, before it reads its children.
   unsafe {
      crate::views::swap_named(div, &HELD, row, &|name| {
         let name = std::str::from_utf8(name).ok()?;
         if !crate::box_trees::goes_by(name)
            && !crate::pins::goes_by(name)
            && !crate::elements::goes_by(name)
         {
            return None;
         }
         let mut holder = gpui::raw_div()?;
         modal::set_div_id(&mut holder, name).then(|| Put::In(Box::new(holder)))
      });
   }
}

/// Adds the earlier versions of `message` to `column`, then its own text with
/// what changed when it has that and is to be drawn.
fn draw_versions(
   mut column: RawDiv,
   message: u64,
   versions: &crate::accessories::Versions,
   color: Option<[f32; 4]>,
   own: bool,
) -> RawDiv {
   let note = crate::edits::edited_label();
   let old = versions.old.iter().map(|text| (text, true));
   let current = versions.current.iter().filter(|_| own).map(|text| (text, false));
   for (text, old) in old.chain(current) {
      let look = gpui::VersionLook {
         message,
         color,
         note: Some(&note),
         old,
      };
      if let Some(drawn) = gpui::version_div(text, look) {
         column = gpui::push_div(column, drawn);
      }
   }
   column
}

/// What a plugin draws for `message` as it reads now, and whether it was
/// edited. Reports a text not seen before.
fn body_of(message: u64) -> Option<(Arc<Body>, bool)> {
   let json = crate::rows::json(message);
   let mut bodies = bodies();
   if let Some(held) = bodies.get_mut(&message) {
      let same = match (&held.json, &json) {
         (Some(old), Some(new)) => Arc::ptr_eq(old, new),
         (_, None) => true,
         (None, Some(_)) => false,
      };
      if same {
         return Some((held.body.clone()?, held.edited));
      }
   }
   let json = json?;
   let written = serde_json::from_str::<Written>(&json).ok()?;
   let edited = written.edited_timestamp.is_some();
   if let Some(held) = bodies.get_mut(&message)
      && held.text == written.content
   {
      held.json = Some(json);
      held.edited = edited;
      return Some((held.body.clone()?, edited));
   }
   if bodies.len() >= MOST {
      bodies.clear();
   }
   bodies.insert(message, Held {
      json: Some(json),
      text: written.content.clone(),
      edited,
      body: None,
   });
   drop(bodies);
   if !report(message, &written.content) {
      // Its next frame tries again.
      self::bodies().remove(&message);
   }
   None
}

/// Tells the listeners, off the UI thread since a plugin may be busy. Whether
/// it could.
fn report(message: u64, content: &str) -> bool {
   static TELL: Mutex<Option<mpsc::Sender<String>>> = Mutex::new(None);
   let mut tell = TELL.lock().unwrap_or_else(PoisonError::into_inner);
   if tell.is_none() {
      let (tx, rx) = mpsc::channel::<String>();
      let worker = std::thread::Builder::new()
         .name("sunbird-bodies".to_owned())
         .spawn(move || {
            while let Ok(payload) = rx.recv() {
               surfaces::emit(Surface::MessageBody, DRAWN, &payload);
            }
         });
      match worker {
         Ok(_) => *tell = Some(tx),
         Err(err) => {
            log::warn!("message bodies: no worker: {err}");
            return false;
         },
      }
   }
   let payload =
      serde_json::json!({ "message": message.to_string(), "content": content }).to_string();
   let sent = tell.as_ref().is_some_and(|tell| tell.send(payload).is_ok());
   if !sent {
      *tell = None;
   }
   sent
}

/// `color` at `share` of its strength.
const fn faint([h, s, l, a]: [f32; 4], share: f32) -> [f32; 4] {
   [h, s, l, a * share]
}

fn draw(body: &Body, edited: bool) -> Option<RawDiv> {
   let note = edited.then(crate::edits::edited_label);
   let mut column = gpui::v_stack(0.0)?;
   for (at, block) in body.blocks.iter().enumerate() {
      let last = at + 1 == body.blocks.len();
      let drawn = match block {
         Block::Text(text) => gpui::message_text_div(text, None, note.as_deref().filter(|_| last)),
         Block::Table(table) => draw_table(table, body.toggle),
      };
      if let Some(drawn) = drawn {
         column = gpui::push_div(column, drawn);
      }
   }
   if let Some(note) = note
      && matches!(body.blocks.last(), Some(Block::Table(_)))
      && let Some(line) = gpui::chat_text_line(&note, crate::markup::palette().muted, 10.0, None)
   {
      column = gpui::push_div(column, line);
   }
   Some(column)
}

fn draw_table(table: &Table, toggle: bool) -> Option<RawDiv> {
   let mut root = gpui::v_stack(4.0)?;
   gpui::style_div(&mut root, |s| {
      s.length(s.at.max_size[0], gpui::W_FULL);
      s.lengths(&[s.at.margin[0], s.at.margin[2]], zoomed(4.0));
   });
   let text = crate::markup::palette().text;
   if toggle {
      let shows_raw = raw().contains(&table.id);
      root = gpui::push_div(root, toolbar(table.id, shows_raw, text)?);
      if shows_raw {
         let written = table.raw.as_ref()?;
         return Some(gpui::push_div(
            root,
            gpui::message_text_div(written, None, None)?,
         ));
      }
   }
   Some(gpui::push_div(root, frame(table, text)?))
}

fn toolbar(table: u64, shows_raw: bool, text: [f32; 4]) -> Option<RawDiv> {
   const CENTER: u8 = 4;
   const START: u8 = 0;
   let muted = crate::markup::palette().muted;
   let mut bar = gpui::h_row(1.0, false)?;
   gpui::style_div(&mut bar, |s| {
      s.lengths(&s.at.padding, gpui::gpui_px(1.0));
      s.lengths(&s.at.border_widths, gpui::gpui_px(1.0));
      s.hsla(s.at.border_color, faint(text, 0.08));
      s.lengths(&s.at.corner_radii, gpui::gpui_px(4.0));
   });
   for (label, raw) in [("Table", false), ("Raw", true)] {
      let on = raw == shows_raw;
      let mut button = gpui::h_row(0.0, false)?;
      gpui::style_div(&mut button, |s| {
         s.length(s.at.min_size[0], zoomed(38.0));
         s.lengths(&[s.at.padding[0], s.at.padding[2]], zoomed(1.0));
         s.lengths(&[s.at.padding[1], s.at.padding[3]], zoomed(6.0));
         s.lengths(&s.at.corner_radii, gpui::gpui_px(3.0));
         s.set(s.at.justify_content, CENTER);
         if on {
            s.solid_background(faint(text, 0.07));
         }
      });
      gpui::hover_background(
         &mut button,
         &format!("sunbird-table-{table}-{label}"),
         faint(text, if on { 0.09 } else { 0.06 }),
      );
      gpui::pointing(&mut button);
      let word = usize::try_from(table).ok()? * 2 + usize::from(raw);
      modal::listen_mouse_down(
         &mut button,
         std::ptr::without_provenance_mut(word),
         &TOGGLE_VTBL,
      );
      let color = if on { faint(text, 0.86) } else { muted };
      button = gpui::push_div(button, gpui::chat_text_line(label, color, 12.0, None)?);
      bar = gpui::push_div(bar, button);
   }
   // Keeps the bar to its buttons instead of the message's width.
   let mut line = gpui::v_stack(0.0)?;
   gpui::style_div(&mut line, |s| s.set(s.at.align_items, START));
   Some(gpui::push_div(line, bar))
}

/// The table in its border, scrolling sideways when it is too wide.
fn frame(table: &Table, text: [f32; 4]) -> Option<RawDiv> {
   const POSITION_RELATIVE: u8 = 0;
   const OVERFLOW_HIDDEN: u8 = 2;
   let full = table.widths.iter().sum::<f32>();
   let mut rows = gpui::v_stack(0.0)?;
   let last = table.rows.len().wrapping_sub(1);
   if !table.header.is_empty() {
      let mut row = draw_row(table, &table.header, full, true, true, text)?;
      gpui::style_div(&mut row, |s| s.solid_background(faint(text, 0.04)));
      rows = gpui::push_div(rows, row);
   }
   for (at, cells) in table.rows.iter().enumerate() {
      let mut row = draw_row(table, cells, full, false, at != last, text)?;
      gpui::hover_background(
         &mut row,
         &format!("sunbird-table-{}-{at}", table.id),
         faint(text, 0.04),
      );
      rows = gpui::push_div(rows, row);
   }
   gpui::style_div(&mut rows, |s| {
      s.length(s.at.max_size[0], gpui::W_FULL);
      // An upright wheel scrolls the chat, not the table sideways.
      if let Some(restrict) = s.at.restrict_scroll {
         s.set(restrict, 1);
      }
   });
   let mut rows = modal::scroll_sideways(rows, &format!("sunbird-table-{}", table.id))?;
   let view = side_bar(table.id, full, &mut rows);
   let mut frame = gpui::v_stack(0.0)?;
   gpui::style_div(&mut frame, |s| {
      s.set(s.at.position, POSITION_RELATIVE);
      s.length(s.at.max_size[0], gpui::W_FULL);
      s.lengths(&s.at.border_widths, gpui::gpui_px(1.0));
      s.hsla(s.at.border_color, faint(text, 0.14));
      s.lengths(&s.at.corner_radii, gpui::gpui_px(4.0));
      s.set(s.at.overflow_x, OVERFLOW_HIDDEN);
      s.set(s.at.overflow_y, OVERFLOW_HIDDEN);
   });
   frame = gpui::push_div(frame, rows);
   if let Some(view) = view {
      if view.lead > 0.0 {
         frame = gpui::push_div(frame, fade(true)?);
      }
      if view.lead + view.share < 0.999 {
         frame = gpui::push_div(frame, fade(false)?);
      }
      frame = gpui::push_div(frame, draw_bar(table.id, view, text)?);
   }
   Some(frame)
}

fn draw_row(
   table: &Table,
   cells: &[Cell],
   full: f32,
   heavy: bool,
   ruled: bool,
   text: [f32; 4],
) -> Option<RawDiv> {
   const FLEX: u8 = 1;
   const FLEX_END: u8 = 3;
   const CENTER: u8 = 4;
   let mut row = gpui::raw_div()?;
   gpui::style_div(&mut row, |s| {
      s.set(s.at.display, FLEX);
      s.length(s.at.size[0], gpui::W_FULL);
      s.length(s.at.min_size[0], zoomed(full));
      s.float(s.at.flex_shrink, 0.0);
   });
   for (at, width) in table.widths.iter().enumerate() {
      let mut cell = gpui::raw_div()?;
      gpui::style_div(&mut cell, |s| {
         s.set(s.at.display, FLEX);
         // A share of the row, so that columns line up and fill it.
         s.length(s.at.size[0], gpui::fraction(width / full));
         s.float(s.at.flex_shrink, 0.0);
         s.lengths(&[s.at.padding[0], s.at.padding[2]], zoomed(PAD_Y));
         s.lengths(&[s.at.padding[1], s.at.padding[3]], zoomed(PAD_X));
         s.hsla(s.at.border_color, faint(text, 0.12));
         if at + 1 < table.widths.len() {
            s.length(s.at.border_widths[1], gpui::gpui_px(1.0));
         }
         if ruled {
            s.length(s.at.border_widths[2], gpui::gpui_px(1.0));
         }
         match table.align.get(at).copied().flatten() {
            Some(Align::Center) => s.set(s.at.justify_content, CENTER),
            Some(Align::Right) => s.set(s.at.justify_content, FLEX_END),
            Some(Align::Left) | None => {},
         }
         if heavy && let Some(weight) = s.at.font_weight {
            s.float(weight, 600.0);
         }
      });
      if let Some(prepared) = cells.get(at).and_then(Option::as_ref)
         && let Some(mut drawn) = gpui::small_text_div(prepared, text)
      {
         gpui::style_div(&mut drawn, |s| {
            s.length(s.at.min_size[0], gpui::gpui_px(0.0));
            s.length(s.at.max_size[0], gpui::W_FULL);
         });
         cell = gpui::push_div(cell, drawn);
      }
      row = gpui::push_div(row, cell);
   }
   Some(row)
}

/// The part of a table in view: where it starts and how much of the table it
/// is.
#[derive(Clone, Copy, Debug, PartialEq)]
struct View {
   lead:  f32,
   share: f32,
}

/// Where the view is in a table `view` wide with `range` more, scrolled to
/// `offset`. `None` when all of it shows.
fn part(view: f32, offset: f32, range: f32) -> Option<View> {
   if range < 1.0 || view <= 0.0 {
      return None;
   }
   let whole = view + range;
   Some(View {
      lead:  (-offset).clamp(0.0, range) / whole,
      share: view / whole,
   })
}

/// A table's sideways scrolling between frames.
struct Scroll {
   handle: Handle,
   /// The pointer's `x` and the table's offset when its bar was pressed.
   drag:   Option<(f32, f32)>,
}

static SCROLLS: LazyLock<Mutex<HashMap<u64, Scroll>>> = LazyLock::new(Mutex::default);

fn scrolls() -> MutexGuard<'static, HashMap<u64, Scroll>> {
   SCROLLS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Has `rows`, the scrolling box of `table`, `full` wide in all, keep its
/// place, follows a drag of its bar, and returns what of it is in view when
/// not all is.
fn side_bar(table: u64, full: f32, rows: &mut RawDiv) -> Option<View> {
   let mut scrolls = scrolls();
   let new = !scrolls.contains_key(&table);
   if new {
      let gone = std::mem::take(&mut *GONE.lock().unwrap_or_else(PoisonError::into_inner));
      for table in gone {
         scrolls.remove(&table);
      }
      let handle = Handle::new()?;
      scrolls.insert(table, Scroll { handle, drag: None });
   }
   let scroll = scrolls.get_mut(&table)?;
   scroll.handle.track(rows);
   if new {
      drop(scrolls);
      // GPUI knows how far it scrolls once it was laid out.
      crate::accessories::invalidate_discord_windows();
      return None;
   }
   let mut at = scroll.handle.position()?;
   let view = crate::elements::at_zoom(full) - at.range[0];
   let dragged = if let Some((from, offset)) = scroll.drag {
      match phoenix_ui_desktop::pointer() {
         Some(pointer) if pointer.primary_down && view > 0.0 => {
            let moved = (pointer.x - from) * (view + at.range[0]) / view;
            at.offset[0] = (offset - moved).clamp(-at.range[0], 0.0);
            scroll.handle.scroll_to(at.offset);
            true
         },
         _ => {
            scroll.drag = None;
            false
         },
      }
   } else {
      false
   };
   drop(scrolls);
   if dragged {
      crate::accessories::invalidate_discord_windows();
   }
   part(view, at.offset[0], at.range[0])
}

/// The bar under a table too wide for its message.
fn draw_bar(table: u64, view: View, text: [f32; 4]) -> Option<RawDiv> {
   const FLEX: u8 = 1;
   let mut track = gpui::raw_div()?;
   gpui::style_div(&mut track, |s| {
      s.set(s.at.display, FLEX);
      s.length(s.at.size[0], gpui::W_FULL);
      s.length(s.at.size[1], gpui::gpui_px(BAR));
      s.length(s.at.padding[3], gpui::fraction(view.lead));
   });
   let mut thumb = gpui::raw_div()?;
   gpui::style_div(&mut thumb, |s| {
      // Of what the padding leaves.
      s.length(
         s.at.size[0],
         gpui::fraction((view.share / (1.0 - view.lead)).min(1.0)),
      );
      s.length(s.at.size[1], gpui::gpui_px(BAR));
      s.float(s.at.flex_shrink, 0.0);
      s.lengths(&s.at.corner_radii, gpui::gpui_px(BAR / 2.0));
      s.solid_background(faint(text, 0.24));
   });
   modal::listen_mouse_down(
      &mut thumb,
      std::ptr::without_provenance_mut(usize::try_from(table).ok()?),
      &THUMB_VTBL,
   );
   Some(gpui::push_div(track, thumb))
}

/// The fade over the left or right edge of a table with more behind it.
fn fade(left: bool) -> Option<RawDiv> {
   let [h, s, l, _] = popout::token("background-base-lower", crate::markup::palette().code_bg);
   let (solid, clear) = ([h, s, l, 1.0], [h, s, l, 0.0]);
   let mut edge = gpui::raw_div()?;
   gpui::style_div(&mut edge, |style| {
      style.set(style.at.position, gpui::POSITION_ABSOLUTE);
      style.length(style.at.inset[0], gpui::gpui_px(0.0));
      style.length(style.at.inset[2], gpui::gpui_px(BAR));
      style.length(style.at.inset[if left { 3 } else { 1 }], gpui::gpui_px(0.0));
      style.length(style.at.size[0], gpui::gpui_px(FADE));
      let stops = if left {
         [(solid, 0.0), (clear, 1.0)]
      } else {
         [(clear, 0.0), (solid, 1.0)]
      };
      style.gradient_background(90.0, stops);
   });
   Some(edge)
}

/// Whether a press the listener of a box under the pointer hears is a first
/// one of the left button, which nothing else hears of then.
///
/// # Safety
/// The arguments are those GPUI hands a mouse-down listener.
unsafe fn pressed(
   event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   app: *mut u8,
) -> bool {
   let ours = phase == modal::PHASE_BUBBLE
      && modal::hovered(hitbox, window)
      && crate::double_click::primary_press(event.cast());
   if ours {
      // SAFETY: GPUI hands mouse listeners the live `&mut App`.
      unsafe { modal::stop_propagation(app) };
   }
   ours
}

/// Switches a table between itself and what was written.
///
/// # Safety
/// Called by GPUI with the Rust ABI of a mouse-down listener.
unsafe fn press_toggle(
   data: *const u8,
   event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      // SAFETY: GPUI's own arguments.
      if !unsafe { pressed(event, phase, hitbox, window, app) } {
         return;
      }
      let word = data.addr() as u64;
      if word % 2 == 1 {
         raw().insert(word / 2);
      } else {
         raw().remove(&(word / 2));
      }
      crate::accessories::invalidate_discord_windows();
   });
}

/// Starts dragging a table's bar from where the pointer is.
///
/// # Safety
/// Called by GPUI with the Rust ABI of a mouse-down listener.
unsafe fn press_thumb(
   data: *const u8,
   event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      // SAFETY: GPUI's own arguments.
      if !unsafe { pressed(event, phase, hitbox, window, app) } {
         return;
      }
      let Some(pointer) = phoenix_ui_desktop::pointer() else {
         return;
      };
      if let Some(scroll) = scrolls().get_mut(&(data.addr() as u64))
         && let Some(at) = scroll.handle.position()
      {
         scroll.drag = Some((pointer.x, at.offset[0]));
      }
      // Nothing repaints while the pointer rests, so the first frame of the
      // drag is asked for here.
      crate::accessories::invalidate_discord_windows();
   });
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn only_the_box_around_the_text_is_one() {
      assert_eq!(
         named(b"message-content-1583000000000000001"),
         Some(1_583_000_000_000_000_001)
      );
      for other in [
         &b"message-content-"[..],
         b"message-content-1-2",
         b"message-1583000000000000001",
         b"edited-1583000000000000001",
      ] {
         assert_eq!(named(other), None);
      }
   }

   #[cfg(x86_desktop)]
   #[test]
   fn a_family_around_the_text_is_held() {
      for held in ["message-content-900", "message-content-*", "message-content*", "message-*"] {
         assert!(is_held(held), "{held}");
      }
      for other in ["message-content", "message-row-*", "quest-tile"] {
         assert!(!is_held(other), "{other}");
      }
   }

   #[test]
   fn deleted_messages_stay_until_the_last_listener_goes() {
      const PLUGIN: &str = "keeps-deleted";
      let [first, last] = [(); 2].map(|()| {
         SurfaceListener {
            id:      phoenix_runtime::next_surface_id(),
            plugin:  PLUGIN.to_owned(),
            area:    Surface::MessageBody,
            kind:    DELETED.to_owned(),
            options: "null".to_owned(),
            owner:   phoenix_runtime::SurfaceOwner::Js,
         }
      });
      for listener in [&first, &last] {
         surfaces::listened(listener).expect("every build takes it");
      }
      keep_deleted(PLUGIN, &HashSet::from([5]));
      surfaces::unlistened(&first);
      assert_eq!(deleted_ids().get(PLUGIN), Some(&HashSet::from([5])));
      surfaces::unlistened(&last);
      assert_eq!(deleted_ids().get(PLUGIN), None);
   }

   #[test]
   fn a_deleted_message_says_so_until_it_is_not() {
      let json = r#"{"id":"5","content":"hi"}"#;
      let deleted = flag(json.to_owned(), true);
      assert_eq!(deleted, r#"{"id":"5","content":"hi","deleted":true}"#);
      assert_eq!(flag(deleted.clone(), true), deleted);
      assert_eq!(flag(deleted, false), json);
      assert_eq!(flag(json.to_owned(), false), json);
   }

   #[test]
   fn a_bar_shows_only_while_something_is_out_of_view() {
      assert_eq!(part(400.0, 0.0, 0.0), None);
      assert_eq!(
         part(400.0, 0.0, 400.0),
         Some(View {
            lead:  0.0,
            share: 0.5,
         })
      );
      assert_eq!(
         part(400.0, -400.0, 400.0),
         Some(View {
            lead:  0.5,
            share: 0.5,
         })
      );
   }

   #[test]
   fn columns_are_as_wide_as_their_widest_cell_up_to_the_most() {
      let cell = |text: &str| crate::markup::prepare_inline(text, 0);
      let long = "wide ".repeat(400);
      let widths = widths(&[cell("a"), cell("b")], &[
         vec![cell("aaaaaaaaaa"), cell(&long)],
         vec![cell(""), None, cell("c")],
      ]);
      assert_eq!(widths.len(), 3);
      assert!(widths[0] > widths[2]);
      assert!((widths[1] - (2.0_f32.mul_add(PAD_X, CELL_MOST) + 1.0)).abs() < 0.01);
   }

   #[test]
   fn blocks_are_read_as_plugins_write_them() {
      let set: Set = serde_json::from_str(
         r#"{"message":"5","toggle":true,"blocks":[{"text":"hi"},{"table":{"header":["a"],"align":[null,"right"],"rows":[["1","2"]],"raw":"|a|"}}]}"#,
      )
      .expect("reads");
      assert!(set.toggle && set.blocks.len() == 2);
      assert!(
         matches!(&set.blocks[1], Part::Table(table) if table.align == [None, Some(Align::Right)])
      );
   }
}
