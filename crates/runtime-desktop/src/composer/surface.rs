//! The `composer` surface (B7): the draft, keys, paste, popups and
//! autocomplete. See `work/w2-contract.md` for its operations and events.
//!
//! Operations:
//!
//! | op | args | answer |
//! |---|---|---|
//! | `get-draft` | `{}` | `{channel, text, selection: [start, end], editing, thread, reply}` |
//! | `set-draft` | `{text, selection?: [start, end]}` | `null` |
//! | `replace-range` | `{start, end, text}` | `null` |
//! | `insert` | `{text}` | `null` |
//! | `set-overlay` | `{text: string \| null, tone?: "normal" \| "warning" \| "danger"}` | `null` |
//! | `set-popup` | `{items: [string] \| null, selected?, title?}` | `null` |
//! | `set-strip` | `{chips: [{text, kind?, hint?}] \| null, place?, anchor?}` | `null` |
//! | `set-pager` | `{page, pages} \| {pages: null}` | `null` |
//! | `set-hold-shortcut` | `{id, keys: "ctrl+shift+k" \| null}` | `null` |
//!
//! Events: `draft-changed`, `key` (filter, `{handled: true}` swallows the
//! key), `paste` (filter, `{text}` or `{cancel: true}`), `autocomplete`
//! (filter, `{items: [{id}]}` reorders), `button-context`, `hold` and
//! `popup` (`{action: "pick", index, item}` or `{action: "dismiss"}`, to
//! the popup's plugin; a pager sends `{action: "page", page}` and
//! `{action: "page-close"}`).
//!
//! Offsets are UTF-16, the selection and the draft are the active window's
//! message box. Filters run on GPUI's thread and block it, so they fire
//! only while something listens.

use std::sync::{
   Mutex,
   OnceLock,
   PoisonError,
   mpsc,
};

use phoenix_runtime::{
   Surface,
   SurfaceCall,
   SurfaceError,
   SurfaceListener,
   SurfaceOwner,
};
use serde_json::{
   Value,
   json,
};

#[cfg(x86_desktop)]
use super::popup::Nav;
use super::popup::{
   self,
   Chip,
   ChipKind,
   Place,
   Tone,
};
use crate::surfaces::{
   self,
   unhooked,
};

const AREA: Surface = Surface::Composer;
/// The longest text an edit, popup row or line takes.
const MAX_TEXT: usize = 64 * 1024;
/// The most pages a pager counts.
const MAX_PAGES: usize = 99_999;
/// The most characters of a strip's `anchor` laid out.
const MAX_ANCHOR: usize = 512;
/// The most hold shortcuts one plugin sets.
const MAX_HOLDS: usize = 32;

/// A key as the key-down dispatch saw it.
#[expect(
   clippy::struct_excessive_bools,
   clippy::struct_field_names,
   reason = "mirrors the DOM KeyboardEvent: its `key` and one flag per modifier"
)]
#[cfg_attr(not(x86_desktop), allow(dead_code, reason = "only the x86 key hook uses it"))]
pub struct Key<'a> {
   pub key:    &'a str,
   pub ctrl:   bool,
   pub shift:  bool,
   pub alt:    bool,
   pub meta:   bool,
   /// What the key types, when it types.
   pub text:   Option<&'a str>,
   /// An auto-repeat of a key held down.
   pub repeat: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "one flag per modifier key, as in a key event")]
struct Hold {
   plugin: String,
   id:     String,
   key:    String,
   ctrl:   bool,
   shift:  bool,
   alt:    bool,
   meta:   bool,
}

static HOLDS: Mutex<Vec<Hold>> = Mutex::new(Vec::new());

/// An event the worker sends: to all listeners of a kind, or to one
/// plugin's.
struct Event {
   kind:    &'static str,
   plugin:  Option<String>,
   payload: String,
}

/// Sends events off GPUI's thread, which must never wait for a JS engine a
/// waiting caller holds.
fn worker() -> &'static mpsc::Sender<Event> {
   static WORKER: OnceLock<mpsc::Sender<Event>> = OnceLock::new();
   WORKER.get_or_init(|| {
      let (tx, rx) = mpsc::channel::<Event>();
      let _ = std::thread::Builder::new()
         .name("sunbird-composer-events".to_owned())
         .spawn(move || {
            while let Ok(event) = rx.recv() {
               for listener in surfaces::of(AREA, event.kind) {
                  if event.plugin.as_ref().is_none_or(|plugin| *plugin == listener.plugin) {
                     surfaces::fire_event(&listener, &event.payload);
                  }
               }
            }
         });
      tx
   })
}

fn send(kind: &'static str, plugin: Option<String>, payload: String) {
   let _ = worker().send(Event {
      kind,
      plugin,
      payload,
   });
}

fn offset(value: Option<&Value>) -> Result<usize, SurfaceError> {
   value
      .and_then(Value::as_u64)
      .and_then(|value| usize::try_from(value).ok())
      .ok_or(SurfaceError::Invalid)
}

/// [`offset`], or `default` for an argument left out.
fn offset_or(value: Option<&Value>, default: usize) -> Result<usize, SurfaceError> {
   match value {
      None | Some(Value::Null) => Ok(default),
      value => offset(value),
   }
}

/// Runs `call`, answering JSON.
pub fn call(call: &SurfaceCall<'_>) -> Result<String, SurfaceError> {
   let args: Value = if call.args.trim().is_empty() {
      Value::Null
   } else {
      serde_json::from_str(call.args).map_err(|_| SurfaceError::Invalid)?
   };
   let text = |name: &str| -> Result<String, SurfaceError> {
      args
         .get(name)
         .and_then(Value::as_str)
         .filter(|text| text.len() <= MAX_TEXT)
         .map(str::to_owned)
         .ok_or(SurfaceError::Invalid)
   };
   match call.op {
      "get-draft" => {
         draft_ready()?;
         Ok(current().map_or_else(|| "null".to_owned(), |draft| draft.json()))
      },
      "set-draft" => {
         draft_ready()?;
         let selection = match args.get("selection") {
            None | Some(Value::Null) => None,
            Some(Value::Array(pair)) if pair.len() == 2 => {
               Some((offset(pair.first())?, offset(pair.get(1))?))
            },
            Some(_) => return Err(SurfaceError::Invalid),
         };
         edit(super::input::Change::Set {
            text: text("text")?,
            selection,
         })
      },
      "replace-range" => {
         draft_ready()?;
         let (start, end) = (offset(args.get("start"))?, offset(args.get("end"))?);
         if start > end {
            return Err(SurfaceError::Invalid);
         }
         edit(super::input::Change::Replace {
            start,
            end,
            text: text("text")?,
         })
      },
      "insert" => edit(super::input::Change::Insert(text("text")?)),
      "set-overlay" => {
         let channel = drawn()?;
         let tone = Tone::parse(args.get("tone").and_then(Value::as_str))
            .ok_or(SurfaceError::Invalid)?;
         let line = match args.get("text") {
            None | Some(Value::Null) => None,
            Some(Value::String(line)) if line.len() <= MAX_TEXT => Some(line.as_str()),
            Some(_) => return Err(SurfaceError::Invalid),
         };
         popup::set_line(call.plugin, channel, line, tone);
         Ok("null".to_owned())
      },
      "set-popup" => {
         let channel = drawn()?;
         let items = match args.get("items") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(items)) => {
               items
                  .iter()
                  .map(|item| item.as_str().map(str::to_owned).ok_or(SurfaceError::Invalid))
                  .collect::<Result<Vec<_>, _>>()?
            },
            Some(_) => return Err(SurfaceError::Invalid),
         };
         let selected = offset_or(args.get("selected"), 0)?;
         let title = args.get("title").and_then(Value::as_str);
         popup::set_popup(call.plugin, channel, title, &items, selected);
         Ok("null".to_owned())
      },
      "set-strip" => {
         let channel = drawn()?;
         let chips = parse_chips(args.get("chips"))?;
         popup::set_strip(call.plugin, channel, chips, parse_place(&args)?);
         Ok("null".to_owned())
      },
      "set-pager" => {
         let channel = drawn()?;
         let (page, pages) = (offset_or(args.get("page"), 1)?, offset_or(args.get("pages"), 0)?);
         popup::set_pager(call.plugin, channel, page, pages.min(MAX_PAGES));
         Ok("null".to_owned())
      },
      "set-hold-shortcut" => hold_shortcut(call.plugin, &args),
      op => Err(unhooked(AREA, op)),
   }
}

/// The `chips` argument of `set-strip`.
fn parse_chips(value: Option<&Value>) -> Result<Vec<Chip>, SurfaceError> {
   match value {
      None | Some(Value::Null) => Ok(Vec::new()),
      Some(Value::Array(chips)) if chips.len() <= popup::MAX_CHIPS => {
         chips
            .iter()
            .map(|chip| {
               let text = chip
                  .get("text")
                  .and_then(Value::as_str)
                  .filter(|text| !text.is_empty() && text.len() <= MAX_TEXT)
                  .ok_or(SurfaceError::Invalid)?;
               let kind = ChipKind::parse(chip.get("kind").and_then(Value::as_str))
                  .ok_or(SurfaceError::Invalid)?;
               let hint = match chip.get("hint") {
                  None | Some(Value::Null) => None,
                  Some(Value::String(hint)) if hint.len() <= 32 => Some(hint.clone()),
                  Some(_) => return Err(SurfaceError::Invalid),
               };
               Ok(Chip {
                  text: text.to_owned(),
                  kind,
                  hint,
               })
            })
            .collect()
      },
      Some(_) => Err(SurfaceError::Invalid),
   }
}

/// The `place` and `anchor` arguments of `set-strip`.
fn parse_place(args: &Value) -> Result<Place, SurfaceError> {
   match args.get("place") {
      None | Some(Value::Null) => Ok(Place::Left),
      Some(Value::String(place)) => match place.as_str() {
         "left" => Ok(Place::Left),
         "right" => Ok(Place::Right),
         "center" => Ok(Place::Center),
         "word" => {
            let anchor = args.get("anchor").and_then(Value::as_str).unwrap_or_default();
            // Text wider than any box ends at its right edge all the same.
            let from = anchor.char_indices().rev().nth(MAX_ANCHOR).map_or(0, |(at, _)| at);
            Ok(Place::Word(anchor[from..].replace(['\n', '\r'], " ")))
         },
         _ => Err(SurfaceError::Invalid),
      },
      Some(_) => Err(SurfaceError::Invalid),
   }
}

/// `set-hold-shortcut` for `plugin`.
fn hold_shortcut(plugin: &str, args: &Value) -> Result<String, SurfaceError> {
   let id = match args.get("id") {
      Some(Value::String(id)) => id.clone(),
      Some(Value::Number(id)) => id.to_string(),
      _ => return Err(SurfaceError::Invalid),
   };
   let keys = match args.get("keys") {
      None | Some(Value::Null) => None,
      Some(Value::String(keys)) => Some(parse_keys(keys).ok_or(SurfaceError::Invalid)?),
      Some(_) => return Err(SurfaceError::Invalid),
   };
   set_hold(plugin, &id, keys)?;
   Ok("null".to_owned())
}

/// Starts `listener`'s events, refusing kinds this build does not hook.
pub fn listened(listener: &SurfaceListener) -> Result<(), SurfaceError> {
   let hooked = match listener.kind.as_str() {
      "draft-changed" => draft_located(),
      "key" | "hold" | "popup" => keys_hooked(),
      "paste" => keys_hooked() && cfg!(windows),
      "autocomplete" => crate::completions::hooked(),
      "button-context" => super::buttons::hooked(),
      _ => false,
   };
   if hooked {
      Ok(())
   } else {
      Err(unhooked(AREA, &listener.kind))
   }
}

/// Stops what [`listened`] started. A plugin's last listener going drops
/// what it floats and the shortcuts it holds.
pub fn unlistened(listener: &SurfaceListener) {
   let keeps = ["popup", "hold", "draft-changed", "key"].iter().any(|kind| {
      surfaces::of(AREA, kind)
         .iter()
         .any(|held| held.plugin == listener.plugin && held.id != listener.id)
   });
   if !keeps {
      popup::forget(&listener.plugin);
      HOLDS
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .retain(|hold| hold.plugin != listener.plugin);
   }
}

#[cfg(x86_desktop)]
fn draft_located() -> bool {
   super::draft::located()
}

#[cfg(not(x86_desktop))]
const fn draft_located() -> bool {
   false
}

#[cfg(x86_desktop)]
fn current() -> Option<super::draft::Draft> {
   super::draft::current()
}

#[cfg(not(x86_desktop))]
const fn current() -> Option<String> {
   None
}

#[cfg(not(x86_desktop))]
trait Json {
   fn json(&self) -> String;
}

#[cfg(not(x86_desktop))]
impl Json for String {
   fn json(&self) -> String {
      self.clone()
   }
}

#[cfg(any(x86_desktop, target_os = "macos"))]
fn keys_hooked() -> bool {
   draft_located() && crate::gpui_shortcuts::ready()
}

#[cfg(not(any(x86_desktop, target_os = "macos")))]
const fn keys_hooked() -> bool {
   false
}

#[cfg_attr(
   not(x86_desktop),
   allow(clippy::missing_const_for_fn, reason = "reads a hook on x86")
)]
fn draft_ready() -> Result<(), SurfaceError> {
   if draft_located() {
      Ok(())
   } else {
      Err(SurfaceError::NotFoundInThisBuild)
   }
}

#[cfg(any(x86_desktop, arm64_desktop))]
fn drawn() -> Result<u64, SurfaceError> {
   super::input::drawn_channel().ok_or(SurfaceError::Failed)
}

#[cfg(not(any(x86_desktop, arm64_desktop)))]
const fn drawn() -> Result<u64, SurfaceError> {
   Err(SurfaceError::NotFoundInThisBuild)
}

#[cfg(any(x86_desktop, arm64_desktop))]
fn edit(change: super::input::Change) -> Result<String, SurfaceError> {
   super::input::edit(change)?;
   Ok("null".to_owned())
}

#[cfg(not(any(x86_desktop, arm64_desktop)))]
fn edit(_change: Change) -> Result<String, SurfaceError> {
   Err(SurfaceError::NotFoundInThisBuild)
}

/// The edits other desktops can't run.
#[cfg(not(any(x86_desktop, arm64_desktop)))]
mod input {
   pub enum Change {
      Insert(String),
      Replace {
         start: usize,
         end:   usize,
         text:  String,
      },
      Set {
         text:      String,
         selection: Option<(usize, usize)>,
      },
   }
}

#[cfg(not(any(x86_desktop, arm64_desktop)))]
use input::Change;

/// Tells `draft-changed` listeners about a new draft, its JSON.
#[cfg_attr(not(x86_desktop), allow(dead_code, reason = "only the x86 key hook uses it"))]
pub(super) fn changed(payload: String) {
   if surfaces::any(AREA, "draft-changed") {
      send("draft-changed", None, payload);
   }
}

/// Tells the popup's plugin a row was picked, or with `None` that Escape
/// closed it.
pub(super) fn picked(plugin: &str, row: Option<(usize, &str)>) {
   let payload = match row {
      Some((index, item)) => json!({ "action": "pick", "index": index, "item": item }),
      None => json!({ "action": "dismiss" }),
   };
   send("popup", Some(plugin.to_owned()), payload.to_string());
}

/// Tells the pager's plugin which page was picked, or with `None` that it
/// was closed.
pub(super) fn paged(plugin: &str, page: Option<usize>) {
   let payload = page.map_or_else(
      || json!({ "action": "page-close" }),
      |page| json!({ "action": "page", "page": page }),
   );
   send("popup", Some(plugin.to_owned()), payload.to_string());
}

/// Tells `plugin`'s `popup` listeners that strip chip `index` was pressed,
/// right-clicked when `right`.
pub(super) fn chip_pressed(plugin: &str, index: usize, item: &str, right: bool) {
   let action = if right { "context" } else { "chip" };
   let payload = json!({ "action": action, "index": index, "item": item });
   send("popup", Some(plugin.to_owned()), payload.to_string());
}

/// The mouse button of a plugin button's context press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextButton {
   Right,
   Middle,
}

impl ContextButton {
   const fn name(self) -> &'static str {
      match self {
         Self::Right => "right",
         Self::Middle => "middle",
      }
   }
}

/// Tells the `button-context` listeners of the plugin owning button `button`
/// that it was right- or middle-clicked, answering whether any listens. A
/// wasm plugin's button goes only to that plugin, with its node's `tag`; a JS
/// plugin's button goes to every JS listener, as JS buttons have no owner on
/// this side. `channel` is the channel of the bar the button sat in, when
/// known.
pub(super) fn button_context(button: u64, mouse: ContextButton, channel: Option<u64>) -> bool {
   if !surfaces::any(AREA, "button-context") {
      return false;
   }
   let owner = if button & phoenix_runtime::wasm::OWNED != 0 {
      match phoenix_runtime::wasm::imports::mounted_by(button) {
         Some(owner) => Some(owner),
         None => return false,
      }
   } else {
      None
   };
   let mut plugins: Vec<String> = surfaces::of(AREA, "button-context")
      .into_iter()
      .filter(|listener| {
         match &owner {
            Some((plugin, _)) => listener.plugin == *plugin,
            None => matches!(listener.owner, SurfaceOwner::Js),
         }
      })
      .map(|listener| listener.plugin)
      .collect();
   plugins.sort_unstable();
   plugins.dedup();
   if plugins.is_empty() {
      return false;
   }
   let channel = channel.or_else(|| drawn().ok()).map(|channel| channel.to_string());
   let tag = owner.map(|(_, tag)| tag);
   let payload =
      json!({ "button": button, "tag": tag, "mouse": mouse.name(), "channel": channel }).to_string();
   for plugin in plugins {
      send("button-context", Some(plugin), payload.clone());
   }
   true
}

/// `"ctrl+shift+k"` as a hold, its plugin and id left empty.
fn parse_keys(keys: &str) -> Option<Hold> {
   let mut hold = Hold {
      plugin: String::new(),
      id:     String::new(),
      key:    String::new(),
      ctrl:   false,
      shift:  false,
      alt:    false,
      meta:   false,
   };
   let parts: Vec<&str> = keys.split('+').map(str::trim).collect();
   let (key, modifiers) = parts.split_last()?;
   for modifier in modifiers {
      let flag = match modifier.to_ascii_lowercase().as_str() {
         "ctrl" | "control" => &mut hold.ctrl,
         "shift" => &mut hold.shift,
         "alt" | "option" => &mut hold.alt,
         "meta" | "cmd" | "command" | "super" | "win" => &mut hold.meta,
         _ => return None,
      };
      if *flag {
         return None;
      }
      *flag = true;
   }
   if key.is_empty() || key.len() > 32 || key.chars().any(char::is_control) {
      return None;
   }
   hold.key = key.to_ascii_lowercase();
   Some(hold)
}

fn set_hold(plugin: &str, id: &str, keys: Option<Hold>) -> Result<(), SurfaceError> {
   if id.is_empty() || id.len() > 64 {
      return Err(SurfaceError::Invalid);
   }
   let mut holds = HOLDS.lock().unwrap_or_else(PoisonError::into_inner);
   holds.retain(|hold| hold.plugin != plugin || hold.id != id);
   if let Some(mut hold) = keys {
      if holds.iter().filter(|hold| hold.plugin == plugin).count() >= MAX_HOLDS {
         return Err(SurfaceError::Failed);
      }
      plugin.clone_into(&mut hold.plugin);
      id.clone_into(&mut hold.id);
      holds.push(hold);
   }
   drop(holds);
   Ok(())
}

/// The holds `key` presses.
#[cfg_attr(not(x86_desktop), allow(dead_code, reason = "only the x86 key hook uses it"))]
fn holds_of(key: &Key<'_>) -> Vec<Hold> {
   HOLDS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .iter()
      .filter(|hold| {
         hold.key.eq_ignore_ascii_case(key.key)
            && hold.ctrl == key.ctrl
            && hold.shift == key.shift
            && hold.alt == key.alt
            && hold.meta == key.meta
      })
      .cloned()
      .collect()
}

/// What the composer does with a key-down `window` dispatches: answers
/// whether it was taken, so Discord never sees it.
///
/// # Safety
///
/// `window` is the live `&mut Window` the key is dispatched to, on GPUI's
/// thread.
#[cfg(x86_desktop)]
pub unsafe fn key_down(window: *const std::ffi::c_void, key: &Key<'_>) -> bool {
   std::panic::catch_unwind(|| {
      let holds = holds_of(key);
      if !holds.is_empty() {
         if !key.repeat {
            for hold in holds {
               send(
                  "hold",
                  Some(hold.plugin),
                  json!({ "id": hold.id, "down": true }).to_string(),
               );
            }
         }
         return true;
      }
      // SAFETY: forwarded from the caller.
      let focus = unsafe { super::draft::window_focus(window) };
      let Some(channel) = super::draft::focused_channel(focus) else {
         return false;
      };
      let bare = !key.ctrl && !key.shift && !key.alt && !key.meta;
      if bare && popup::pager_key(channel, key.key) {
         return true;
      }
      if bare && popup::open_on(channel) {
         match popup::navigate(channel, key.key) {
            Nav::Pass => {},
            Nav::Moved => return true,
            Nav::Picked(plugin, index, item) => {
               picked(&plugin, Some((index, &item)));
               return true;
            },
            Nav::Dismissed(plugin) => {
               picked(&plugin, None);
               return true;
            },
         }
      }
      if is_paste(key) && surfaces::any(AREA, "paste") && let Some(taken) = paste(channel) {
         return taken;
      }
      if surfaces::any(AREA, "key") {
         let payload = json!({
            "key": key.key,
            "ctrl": key.ctrl,
            "shift": key.shift,
            "alt": key.alt,
            "meta": key.meta,
            "text": key.text,
            "repeat": key.repeat,
            "channel": channel.to_string(),
         })
         .to_string();
         if let Some(answer) = surfaces::filter(AREA, "key", &payload) {
            return serde_json::from_str::<Value>(&answer)
               .is_ok_and(|answer| answer.get("handled").and_then(Value::as_bool) == Some(true));
         }
      }
      false
   })
   .unwrap_or(false)
}

#[cfg_attr(not(x86_desktop), allow(dead_code, reason = "only the x86 key hook uses it"))]
fn is_paste(key: &Key<'_>) -> bool {
   let ctrl_v = key.ctrl && !key.shift && !key.alt && !key.meta && key.key.eq_ignore_ascii_case("v");
   let shift_insert = key.shift && !key.ctrl && !key.alt && !key.meta && key.key == "insert";
   ctrl_v || shift_insert
}

/// Runs the paste filter on the clipboard's text: `Some(true)` when a
/// listener replaced or cancelled the paste, `None` to let Discord paste.
#[cfg(x86_desktop)]
pub fn paste(channel: u64) -> Option<bool> {
   let text = clipboard::text()?;
   let payload = json!({ "channel": channel.to_string(), "text": text }).to_string();
   let answer: Value = serde_json::from_str(&surfaces::filter(AREA, "paste", &payload)?).ok()?;
   if answer.get("cancel").and_then(Value::as_bool) == Some(true) {
      return Some(true);
   }
   let text = answer
      .get("text")
      .and_then(Value::as_str)
      .filter(|text| text.len() <= MAX_TEXT)?;
   super::input::push(channel, super::input::Change::Insert(text.to_owned()));
   Some(true)
}

/// The clipboard's text, read with Win32's clipboard calls.
#[cfg(all(x86_desktop, windows))]
mod clipboard {
   use std::ffi::c_void;

   const CF_UNICODETEXT: u32 = 13;
   /// The most UTF-16 units read off the clipboard.
   const MAX_UNITS: usize = 1 << 20;

   #[link(name = "user32")]
   unsafe extern "system" {
      fn OpenClipboard(hwnd: *mut c_void) -> i32;
      fn CloseClipboard() -> i32;
      fn GetClipboardData(format: u32) -> *mut c_void;
   }

   #[link(name = "kernel32")]
   unsafe extern "system" {
      fn GlobalLock(mem: *mut c_void) -> *mut c_void;
      fn GlobalUnlock(mem: *mut c_void) -> i32;
      fn GlobalSize(mem: *mut c_void) -> usize;
   }

   pub fn text() -> Option<String> {
      // SAFETY: Win32's clipboard calls, the clipboard closed on every path
      // after it opened and the global memory unlocked after it was locked.
      unsafe {
         if OpenClipboard(std::ptr::null_mut()) == 0 {
            return None;
         }
         let text = read();
         CloseClipboard();
         text
      }
   }

   /// # Safety
   ///
   /// The clipboard is open on this thread.
   unsafe fn read() -> Option<String> {
      // SAFETY: as the caller vouches.
      unsafe {
         let mem = GetClipboardData(CF_UNICODETEXT);
         if mem.is_null() {
            return None;
         }
         let units = (GlobalSize(mem) / 2).min(MAX_UNITS);
         let data = GlobalLock(mem).cast::<u16>();
         if data.is_null() {
            return None;
         }
         let wide = std::slice::from_raw_parts(data, units);
         let len = wide.iter().position(|&unit| unit == 0).unwrap_or(units);
         let text = String::from_utf16_lossy(&wide[..len]);
         GlobalUnlock(mem);
         Some(text)
      }
   }
}

#[cfg(all(x86_desktop, not(windows)))]
mod clipboard {
   pub const fn text() -> Option<String> {
      None
   }
}

/// Runs the `autocomplete` filter on the suggestions Discord built, its
/// `trigger` character, `query` and item labels: the order a listener
/// wants, as indexes into `labels`, every index once.
pub fn autocomplete_order(trigger: char, query: &str, labels: &[String]) -> Option<Vec<usize>> {
   if !surfaces::any(AREA, "autocomplete") {
      return None;
   }
   let items: Vec<Value> = labels
      .iter()
      .enumerate()
      .map(|(index, name)| json!({ "kind": "native", "id": index.to_string(), "name": name }))
      .collect();
   let payload = json!({ "prefix": trigger.to_string(), "query": query, "items": items }).to_string();
   let answer = surfaces::filter(AREA, "autocomplete", &payload)?;
   order_of(&answer, labels.len())
}

/// The order an `autocomplete` filter answer gives: its listed ids first,
/// then the rest as they were.
fn order_of(answer: &str, count: usize) -> Option<Vec<usize>> {
   let answer: Value = serde_json::from_str(answer).ok()?;
   let mut order = Vec::with_capacity(count);
   let mut seen = vec![false; count];
   for item in answer.get("items")?.as_array()? {
      let id = match item.get("id").unwrap_or(item) {
         Value::String(id) => id.parse::<usize>().ok(),
         Value::Number(id) => id.as_u64().and_then(|id| usize::try_from(id).ok()),
         _ => None,
      };
      if let Some(id) = id
         && id < count
         && !seen[id]
      {
         seen[id] = true;
         order.push(id);
      }
   }
   order.extend((0..count).filter(|&index| !seen[index]));
   Some(order)
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn keys_parse() {
      let hold = parse_keys("Ctrl+Shift+K").unwrap();
      assert!(hold.ctrl && hold.shift && !hold.alt && !hold.meta);
      assert_eq!(hold.key, "k");
      assert_eq!(parse_keys("f8").unwrap().key, "f8");
      assert!(parse_keys("ctrl+ctrl+k").is_none());
      assert!(parse_keys("hyper+k").is_none());
      assert!(parse_keys("ctrl+").is_none());
   }

   #[test]
   fn holds_are_per_plugin_and_id() {
      set_hold("a", "x", parse_keys("ctrl+j")).unwrap();
      set_hold("a", "x", parse_keys("ctrl+k")).unwrap();
      set_hold("b", "x", parse_keys("ctrl+k")).unwrap();
      let key = Key {
         key:    "k",
         ctrl:   true,
         shift:  false,
         alt:    false,
         meta:   false,
         text:   None,
         repeat: false,
      };
      assert_eq!(holds_of(&key).len(), 2);
      set_hold("a", "x", None).unwrap();
      assert_eq!(holds_of(&key).len(), 1);
      set_hold("b", "x", None).unwrap();
      assert_eq!(holds_of(&key), [] as [Hold; 0]);
   }

   #[test]
   fn autocomplete_answers_reorder() {
      assert_eq!(
         order_of(r#"{"items":[{"id":"2"},{"id":"0"},{"id":"9"},{"id":"2"}]}"#, 4),
         Some(vec![2, 0, 1, 3])
      );
      assert_eq!(order_of(r#"{"items":[1]}"#, 2), Some(vec![1, 0]));
      assert_eq!(order_of("{}", 2), None);
   }

   #[test]
   fn pastes_are_ctrl_v_and_shift_insert() {
      let key = |key, ctrl, shift| Key {
         key,
         ctrl,
         shift,
         alt: false,
         meta: false,
         text: None,
         repeat: false,
      };
      assert!(is_paste(&key("v", true, false)));
      assert!(is_paste(&key("insert", false, true)));
      assert!(!is_paste(&key("v", true, true)));
      assert!(!is_paste(&key("v", false, false)));
   }
}
