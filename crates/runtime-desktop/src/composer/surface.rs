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
//! | `set-overlay` | `{text: string \| null, tone?, color?} \| {parts: [{text, tone?, color?}]}` with `place?: "over" \| "inside"` | `null` |
//! | `set-popup` | `{items: [string] \| null, selected?, title?}` | `null` |
//! | `set-strip` | `{chips: [{text, kind?, hint?, tooltip?}] \| null, place?, anchor?}` | `null` |
//! | `set-mark` | `{start, text, ms?}` | `null` |
//! | `set-pager` | `{page, pages} \| {pages: null}` | `null` |
//! | `set-reply` | `{open: false} \| {mention: bool}` | `null` |
//! | `hold-tooltip` | `{tag, text, ms?}` | `null` |
//! | `set-button-text` | `{tag, text, color?}` | `null` |
//! | `set-upload-button` | `{id, label, icon?, clips?, uploads?: {"<upload>": {label?, icon?}}} \| {id, label: null}` | `null` |
//! | `uploads` | `{}` | `[{upload, clip}]` |
//! | `sending-files` | `{channel}` | `[{name, size, file: "<id>" \| null}] \| null` |
//! | `read-file` | `{file, offset, length}` | base64 |
//! | `spell-learn` | `{words: [string]}` | `null` |
//! | `spell-unlearn` | `{words: [string]}` | `null` |
//! | `sending` | `{}` | `{files, stickers, voice, forward, reply, poll} \| null` |
//! | `set-hold-shortcut` | `{id, keys: "ctrl+shift+k" \| null}` | `null` |
//! | `end-edit` | `{}` | `null` |
//!
//! Events: `draft-changed`, `key` (filter, `{handled: true}` swallows the
//! key), `paste` (filter, `{text}` or `{cancel: true}`), `autocomplete`
//! (filter, `{items: [{id}]}` reorders), `time-mention` (filter,
//! `{rows}`), `reply` (filter as a reply opens, `{mention?, toggle?}`), `button-context`,
//! `upload-button` (`{id, upload, clip}`, to the button's plugin),
//! `custom-status` (`{text, emoji: {id, name} | null, clearAfter}` as the
//! listener's button `{label, margin?}` in that dialog is pressed), `hold` and
//! `popup` (`{action: "pick", index, item}` or `{action: "dismiss"}`, to
//! the popup's plugin; a pager sends `{action: "page", page}` and
//! `{action: "page-close"}`).
//!
//! With `{fields: "all"}` as its options a `draft-changed` or `key` listener
//! also hears of the other text boxes people write in, and with
//! `{fields: [name]}` a `draft-changed` listener hears only of the boxes with
//! those names, focused or not. Such a payload has `field: {id, name, names,
//! focused}`, whose `id` as the argument `field` has `get-draft`,
//! `replace-range`, `set-draft`, `set-strip` and `set-popup` act on that box.
//! A field that lost the focus is told of once more with `focused: false`.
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
#[cfg(x86_desktop)]
use super::mark;
use super::popup::{
   self,
   Chip,
   ChipKind,
   Part,
   Place,
   Tone,
};
use crate::{
   completions::TimeRow,
   reply_commands::Reply,
   surfaces::{
      self,
      unhooked,
   },
};

const AREA: Surface = Surface::Composer;
/// The longest text an edit, popup row or line takes.
const MAX_TEXT: usize = 64 * 1024;
/// The most pages a pager counts.
const MAX_PAGES: usize = 99_999;
/// The most characters of a strip's `anchor` laid out.
const MAX_ANCHOR: usize = 512;
/// The longest a tooltip is held open.
const MAX_TOOLTIP_MS: usize = 10_000;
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
   /// Where the pressed button of a `button-context` is.
   place:   Option<ButtonPlace>,
   /// The ids of the listeners told of a field beside the message box.
   fields:  Option<Vec<u64>>,
   payload: String,
}

impl Event {
   fn reaches(&self, listener: &SurfaceListener) -> bool {
      self.plugin.as_ref().is_none_or(|plugin| *plugin == listener.plugin)
         && self.place.is_none_or(|place| place.heard(&listener.options))
         && self.fields.as_ref().map_or_else(
            || self.kind != "draft-changed" || hears_message_box(listener),
            |ids| ids.contains(&listener.id),
         )
   }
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
                  if event.reaches(&listener) {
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
      place: None,
      fields: None,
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

fn popup_items(items: Option<&Value>) -> Result<Vec<String>, SurfaceError> {
   match items {
      None | Some(Value::Null) => Ok(Vec::new()),
      Some(Value::Array(items)) => {
         items
            .iter()
            .map(|item| item.as_str().map(str::to_owned).ok_or(SurfaceError::Invalid))
            .collect()
      },
      Some(_) => Err(SurfaceError::Invalid),
   }
}

/// Writes text beside the icon of one of the plugin's buttons.
fn set_button_text(call: &SurfaceCall<'_>, args: &Value) -> Result<String, SurfaceError> {
   let text = args
      .get("text")
      .and_then(Value::as_str)
      .filter(|text| text.len() <= MAX_TEXT)
      .ok_or(SurfaceError::Invalid)?;
   if !super::buttons::hooked() {
      return Err(unhooked(AREA, call.op));
   }
   let color = match args.get("color") {
      None | Some(Value::Null) => None,
      Some(color) => {
         Some(
            color
               .as_u64()
               .and_then(|rgb| u32::try_from(rgb).ok())
               .filter(|rgb| *rgb <= 0x00FF_FFFF)
               .map(|rgb| 0xFF00_0000 | rgb)
               .ok_or(SurfaceError::Invalid)?,
         )
      },
   };
   let set = super::buttons::set_text(
      call.plugin,
      u32::try_from(offset(args.get("tag"))?).map_err(|_| SurfaceError::Invalid)?,
      text,
      color,
   );
   if set { Ok("null".to_owned()) } else { Err(SurfaceError::Failed) }
}

/// Runs `call`, answering JSON.
#[expect(clippy::too_many_lines, reason = "one arm per operation")]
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
         if let Some(field) = field_of(&args)? {
            return Ok(field_draft(field));
         }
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
         let change = super::input::Change::Set {
            text: text("text")?,
            selection,
         };
         match field_of(&args)? {
            Some(field) => edit_field(field, change),
            None => edit(change),
         }
      },
      "replace-range" => {
         draft_ready()?;
         let (start, end) = (offset(args.get("start"))?, offset(args.get("end"))?);
         if start > end {
            return Err(SurfaceError::Invalid);
         }
         let change = super::input::Change::Replace {
            start,
            end,
            text: text("text")?,
         };
         match field_of(&args)? {
            Some(field) => edit_field(field, change),
            None => edit(change),
         }
      },
      "insert" => edit(super::input::Change::Insert(text("text")?)),
      "set-overlay" => {
         let channel = drawn()?;
         let (parts, inside) = parse_line(&args)?;
         popup::set_line(call.plugin, channel, parts, inside);
         Ok("null".to_owned())
      },
      "set-popup" => {
         let channel = floats_on(&args)?;
         let items = popup_items(args.get("items"))?;
         let selected = offset_or(args.get("selected"), 0)?;
         let title = args.get("title").and_then(Value::as_str);
         popup::set_popup(call.plugin, channel, title, &items, selected);
         Ok("null".to_owned())
      },
      "set-strip" => {
         let channel = floats_on(&args)?;
         let chips = parse_chips(args.get("chips"))?;
         popup::set_strip(call.plugin, channel, chips, parse_place(&args)?);
         Ok("null".to_owned())
      },
      #[cfg(not(x86_desktop))]
      "set-mark" => Err(unhooked(AREA, "set-mark")),
      #[cfg(x86_desktop)]
      "set-mark" => {
         let channel = draft_ready().and_then(|()| drawn())?;
         if !mark::supported() {
            return Err(unhooked(AREA, "set-mark"));
         }
         let start = offset(args.get("start"))?;
         let text = args
            .get("text")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty() && text.len() <= MAX_TEXT)
            .ok_or(SurfaceError::Invalid)?;
         let ms = match args.get("ms") {
            None | Some(Value::Null) => mark::MS,
            value => value.and_then(Value::as_u64).ok_or(SurfaceError::Invalid)?,
         };
         mark::set(call.plugin, channel, start, text, ms);
         Ok("null".to_owned())
      },
      "set-pager" => {
         let channel = drawn()?;
         let (page, pages) = (offset_or(args.get("page"), 1)?, offset_or(args.get("pages"), 0)?);
         popup::set_pager(call.plugin, channel, page, pages.min(MAX_PAGES));
         Ok("null".to_owned())
      },
      "set-reply" => set_reply(&args),
      "hold-tooltip" => {
         if !super::buttons::hooked() {
            return Err(unhooked(AREA, call.op));
         }
         let tag = offset(args.get("tag"))?;
         let time = offset_or(args.get("ms"), 2000)?.min(MAX_TOOLTIP_MS);
         let held = super::buttons::hold_tooltip(
            call.plugin,
            u32::try_from(tag).map_err(|_| SurfaceError::Invalid)?,
            &text("text")?,
            std::time::Duration::from_millis(time as u64),
         );
         if held { Ok("null".to_owned()) } else { Err(SurfaceError::Failed) }
      },
      "set-button-text" => set_button_text(call, &args),
      "set-upload-button" => set_upload_button(call.plugin, &args),
      "uploads" => waiting_uploads(),
      "sending" => Ok(phoenix_runtime::sending::now().unwrap_or_else(|| "null".to_owned())),
      "sending-files" => sending_files(call.plugin, &args),
      "read-file" => read_file(call.plugin, &args),
      "spell-learn" => change_spelling(call.plugin, &args, false),
      "spell-unlearn" => change_spelling(call.plugin, &args, true),
      "set-hold-shortcut" => hold_shortcut(call.plugin, &args),
      "end-edit" => end_edit(),
      op => Err(unhooked(AREA, op)),
   }
}

/// `args`' `key`, an id or a number.
#[cfg(all(x86_desktop, windows))]
fn whole(args: &Value, key: &str) -> Result<u64, SurfaceError> {
   let value = args.get(key).ok_or(SurfaceError::Invalid)?;
   value
      .as_u64()
      .or_else(|| value.as_str()?.parse().ok())
      .ok_or(SurfaceError::Invalid)
}

#[cfg(all(x86_desktop, windows))]
fn sending_files(plugin: &str, args: &Value) -> Result<String, SurfaceError> {
   if !crate::chat_files::ready() {
      return Err(unhooked(AREA, "sending-files"));
   }
   Ok(crate::sent_files::sending(plugin, whole(args, "channel")?))
}

#[cfg(not(all(x86_desktop, windows)))]
fn sending_files(_plugin: &str, _args: &Value) -> Result<String, SurfaceError> {
   Err(unhooked(AREA, "sending-files"))
}

#[cfg(all(x86_desktop, windows))]
fn read_file(plugin: &str, args: &Value) -> Result<String, SurfaceError> {
   crate::sent_files::read(
      plugin,
      whole(args, "file")?,
      whole(args, "offset")?,
      whole(args, "length")?,
   )
}

#[cfg(not(all(x86_desktop, windows)))]
fn read_file(_plugin: &str, _args: &Value) -> Result<String, SurfaceError> {
   Err(unhooked(AREA, "read-file"))
}

/// Teaches Discord's spellcheck the words of `args` or has it forget them.
/// The plugin hears which with `spell-changed`.
#[cfg(all(x86_desktop, windows))]
fn change_spelling(plugin: &str, args: &Value, forget: bool) -> Result<String, SurfaceError> {
   use crate::spell_words::{
      LONGEST,
      MOST,
   };

   let words = args
      .get("words")
      .and_then(Value::as_array)
      .filter(|words| words.len() <= MOST)
      .ok_or(SurfaceError::Invalid)?
      .iter()
      .map(|word| {
         word
            .as_str()
            .filter(|word| {
               !word.is_empty() && word.len() <= LONGEST && !word.contains(char::is_whitespace)
            })
            .map(str::to_owned)
      })
      .collect::<Option<Vec<_>>>()
      .ok_or(SurfaceError::Invalid)?;
   crate::spell_words::change(plugin, words, forget)?;
   Ok("null".to_owned())
}

#[cfg(not(all(x86_desktop, windows)))]
fn change_spelling(_plugin: &str, _args: &Value, _forget: bool) -> Result<String, SurfaceError> {
   Err(unhooked(AREA, "spell-learn"))
}

/// Tells `plugin` which of the words it asked for Discord's spellcheck
/// learned or forgot.
#[cfg(all(x86_desktop, windows))]
pub fn spell_changed(plugin: &str, forgot: bool, words: &[String], running: bool) {
   let payload = json!({"forgot": forgot, "words": words, "running": running}).to_string();
   send("spell-changed", Some(plugin.to_owned()), payload);
}

#[cfg(all(x86_desktop, windows))]
fn spelling_hooked() -> bool {
   crate::spell_words::hooked()
}

#[cfg(not(all(x86_desktop, windows)))]
const fn spelling_hooked() -> bool {
   false
}

/// Closes the edit of a message that has the focus, as Escape does. Discord
/// takes it with its next frame, which nobody waits for here.
#[cfg(any(x86_desktop, target_os = "macos"))]
fn end_edit() -> Result<String, SurfaceError> {
   const CANCEL: &str = "chat::EditCancel";
   if !crate::gpui_actions::names().contains(&CANCEL) {
      return Err(unhooked(AREA, "end-edit"));
   }
   std::thread::Builder::new()
      .name("sunbird-end-edit".to_owned())
      .spawn(|| {
         if let Err(err) = crate::gpui_actions::dispatch(CANCEL) {
            log::warn!("composer: the edit stays open: {err}");
         }
      })
      .map_err(|_| SurfaceError::Failed)?;
   Ok("null".to_owned())
}

#[cfg(not(any(x86_desktop, target_os = "macos")))]
fn end_edit() -> Result<String, SurfaceError> {
   Err(unhooked(AREA, "end-edit"))
}

/// The parts of a `set-overlay` line, none for one to clear, and whether it
/// goes inside the box.
fn parse_line(args: &Value) -> Result<(Vec<Part>, bool), SurfaceError> {
   let inside = match args.get("place") {
      None | Some(Value::Null) => false,
      Some(Value::String(place)) => {
         match place.as_str() {
            "over" => false,
            "inside" => true,
            _ => return Err(SurfaceError::Invalid),
         }
      },
      Some(_) => return Err(SurfaceError::Invalid),
   };
   let part = |value: &Value| -> Result<Option<Part>, SurfaceError> {
      let text = match value.get("text") {
         None | Some(Value::Null) => return Ok(None),
         Some(Value::String(text)) if text.len() <= MAX_TEXT => text.clone(),
         Some(_) => return Err(SurfaceError::Invalid),
      };
      let tone = match value.get("color") {
         None | Some(Value::Null) => Tone::parse(value.get("tone").and_then(Value::as_str)),
         Some(color) => {
            color
               .as_u64()
               .and_then(|color| u32::try_from(color).ok())
               .filter(|&color| color <= 0xFF_FFFF)
               .map(Tone::Color)
         },
      };
      Ok(Some(Part {
         text,
         tone: tone.ok_or(SurfaceError::Invalid)?,
      }))
   };
   let parts = match args.get("parts") {
      None | Some(Value::Null) => part(args)?.into_iter().collect(),
      Some(Value::Array(parts)) if parts.len() <= popup::MAX_PARTS => {
         parts
            .iter()
            .map(|value| part(value)?.ok_or(SurfaceError::Invalid))
            .collect::<Result<_, _>>()?
      },
      Some(_) => return Err(SurfaceError::Invalid),
   };
   Ok((parts, inside))
}

/// `set-reply`: closes the open reply or switches its ping.
#[cfg(x86_desktop)]
fn set_reply(args: &Value) -> Result<String, SurfaceError> {
   use crate::reply_commands::{
      self,
      Change,
   };
   if !reply_commands::changes() {
      return Err(unhooked(AREA, "set-reply"));
   }
   let change = match (args.get("open"), args.get("mention")) {
      (Some(Value::Bool(false)), None) => Change::Close,
      (None, Some(Value::Bool(on))) => Change::Mention(*on),
      _ => return Err(SurfaceError::Invalid),
   };
   edit(super::input::Change::Reply(change))
}

#[cfg(not(x86_desktop))]
fn set_reply(_args: &Value) -> Result<String, SurfaceError> {
   Err(unhooked(AREA, "set-reply"))
}

/// The field an operation is for, `None` for the message box.
fn field_of(args: &Value) -> Result<Option<u64>, SurfaceError> {
   match args.get("field") {
      None | Some(Value::Null) => Ok(None),
      Some(Value::String(id)) => id.parse().map(Some).map_err(|_| SurfaceError::Invalid),
      Some(_) => Err(SurfaceError::Invalid),
   }
}

/// What a strip or popup set with `args` goes with: the open channel, or a
/// field while someone writes there.
fn floats_on(args: &Value) -> Result<u64, SurfaceError> {
   match field_of(args)? {
      None => drawn(),
      #[cfg(x86_desktop)]
      Some(field) if super::fields::writing_in(field) => Ok(field),
      Some(_) => Err(SurfaceError::Failed),
   }
}

#[cfg(x86_desktop)]
fn field_draft(field: u64) -> String {
   super::fields::json(field).map_or_else(|| "null".to_owned(), |draft| draft.to_string())
}

#[cfg(not(x86_desktop))]
fn field_draft(_field: u64) -> String {
   "null".to_owned()
}

#[cfg(x86_desktop)]
fn edit_field(field: u64, change: super::input::Change) -> Result<String, SurfaceError> {
   if super::fields::edit(field, change) {
      Ok("null".to_owned())
   } else {
      Err(SurfaceError::Failed)
   }
}

#[cfg(all(arm64_desktop, not(x86_desktop)))]
fn edit_field(_field: u64, _change: super::input::Change) -> Result<String, SurfaceError> {
   Err(unhooked(AREA, "field"))
}

/// Tells the `draft-changed` listeners whose options `hears` takes of a field.
#[cfg(x86_desktop)]
pub(super) fn field_changed(payload: String, hears: impl Fn(&str) -> bool) {
   let to = surfaces::of(AREA, "draft-changed")
      .into_iter()
      .filter(|listener| hears(&listener.options))
      .map(|listener| listener.id)
      .collect::<Vec<_>>();
   if !to.is_empty() {
      let _ = worker().send(Event {
         kind: "draft-changed",
         plugin: None,
         place: None,
         fields: Some(to),
         payload,
      });
   }
}

/// Whether `listener` hears of the message box, which one that named the fields
/// it is after doesn't.
#[cfg(x86_desktop)]
fn hears_message_box(listener: &SurfaceListener) -> bool {
   super::fields::hears_message_box(&listener.options)
}

#[cfg(not(x86_desktop))]
const fn hears_message_box(_listener: &SurfaceListener) -> bool {
   true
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
               let tooltip = match chip.get("tooltip") {
                  None | Some(Value::Null) => None,
                  Some(Value::String(tooltip)) if tooltip.len() <= MAX_TEXT => Some(tooltip.clone()),
                  Some(_) => return Err(SurfaceError::Invalid),
               };
               Ok(Chip {
                  text: text.to_owned(),
                  kind,
                  hint,
                  tooltip,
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

#[cfg(x86_desktop)]
fn uploads_hooked() -> bool {
   super::uploads::hooked()
}

#[cfg(not(x86_desktop))]
const fn uploads_hooked() -> bool {
   false
}

#[cfg(x86_desktop)]
fn set_upload_button(plugin: &str, args: &Value) -> Result<String, SurfaceError> {
   if !super::uploads::hooked() {
      return Err(unhooked(AREA, "set-upload-button"));
   }
   super::uploads::set(plugin, args).ok_or(SurfaceError::Invalid)?;
   Ok("null".to_owned())
}

#[cfg(not(x86_desktop))]
fn set_upload_button(_plugin: &str, _args: &Value) -> Result<String, SurfaceError> {
   Err(unhooked(AREA, "set-upload-button"))
}

/// The files waiting to be sent, in the order their cards show.
#[cfg(x86_desktop)]
fn waiting_uploads() -> Result<String, SurfaceError> {
   if !super::uploads::hooked() {
      return Err(unhooked(AREA, "uploads"));
   }
   let cards = super::uploads::waiting()
      .into_iter()
      .map(|(upload, clip)| json!({"upload": upload.to_string(), "clip": clip}))
      .collect::<Vec<_>>();
   Ok(Value::Array(cards).to_string())
}

#[cfg(not(x86_desktop))]
fn waiting_uploads() -> Result<String, SurfaceError> {
   Err(unhooked(AREA, "uploads"))
}

/// Tells `plugin` its button `id` on the card of `upload` was pressed.
#[cfg(x86_desktop)]
pub(super) fn upload_pressed(plugin: String, id: &str, upload: u64, clip: bool) {
   let payload = json!({"id": id, "upload": upload.to_string(), "clip": clip}).to_string();
   send("upload-button", Some(plugin), payload);
}

/// Whether a plugin wants to know when the GIF picker opens.
#[cfg(any(x86_desktop, target_os = "macos"))]
pub fn picker_heard() -> bool {
   surfaces::any(AREA, "gif-picker")
}

/// Tells plugins the GIF picker opened or closed.
#[cfg(any(x86_desktop, target_os = "macos"))]
pub fn picker_shown(open: bool) {
   send("gif-picker", None, json!({"open": open}).to_string());
}

/// Starts `listener`'s events, refusing kinds this build does not hook.
pub fn listened(listener: &SurfaceListener) -> Result<(), SurfaceError> {
   let hooked = match listener.kind.as_str() {
      "draft-changed" => draft_located(),
      "key" | "hold" | "popup" => keys_hooked(),
      "paste" => keys_hooked() && cfg!(windows),
      "autocomplete" => crate::completions::hooked(),
      "time-mention" => crate::completions::times_hooked(),
      "reply" => cfg!(x86_desktop) && crate::reply_commands::asks(),
      "upload-button" => uploads_hooked(),
      #[cfg(x86_desktop)]
      crate::status_form::KIND => {
         if !crate::status_form::valid(&listener.options) {
            return Err(SurfaceError::Invalid);
         }
         crate::status_form::hooked()
      },
      "gif-picker" => crate::gif_picker::tells_open(),
      "spell-changed" => spelling_hooked(),
      "button-context" => {
         match place_named(&listener.options) {
            None => super::buttons::hooked(),
            Some(place) => place?.hooked(),
         }
      },
      _ => false,
   };
   #[cfg(x86_desktop)]
   if hooked && matches!(listener.kind.as_str(), "draft-changed" | "key") {
      let (asks, only) = super::fields::asked(listener);
      if only && !super::fields::supported() {
         return Err(unhooked(AREA, "fields"));
      }
      if asks {
         super::fields::listeners_changed(Some(listener));
      }
   }
   if hooked {
      Ok(())
   } else {
      Err(unhooked(AREA, &listener.kind))
   }
}

/// Stops what [`listened`] started. A plugin's last listener going drops
/// what it floats and the shortcuts it holds.
pub fn unlistened(listener: &SurfaceListener) {
   #[cfg(x86_desktop)]
   if listener.kind == "upload-button" {
      super::uploads::forget(&listener.plugin, listener.id);
   }
   #[cfg(x86_desktop)]
   if super::fields::asked(listener).0 {
      super::fields::listeners_changed(None);
   }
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

/// The rows the first `time-mention` listener with any has for an `@time`
/// query Discord reads nothing in.
pub fn time_rows(query: &str) -> Vec<TimeRow> {
   #[derive(serde::Deserialize)]
   struct Answer {
      rows: Vec<TimeRow>,
   }
   let payload = json!({ "query": query }).to_string();
   surfaces::of(AREA, "time-mention")
      .iter()
      .filter_map(|listener| surfaces::fire_filter(listener, &payload))
      .filter_map(|answer| serde_json::from_str::<Answer>(&answer).ok())
      .map(|answer| answer.rows)
      .find(|rows| !rows.is_empty())
      .unwrap_or_default()
}

/// What the `reply` listeners make of a reply opening in `channel`: whether it
/// pings and whether the switch for that shows, which `flags` hold as Discord
/// has them.
pub fn reply_opens(channel: u64, reply: Reply, mut flags: [bool; 2]) -> [bool; 2] {
   let listeners = surfaces::of(AREA, "reply");
   if listeners.is_empty() {
      return flags;
   }
   let shift = {
      use crate::os::DesktopOs as _;
      crate::os::Os::keys_held().is_some_and(|keys| keys.shift)
   };
   for listener in listeners {
      let payload = json!({
         "channel": channel.to_string(),
         "message": reply.message.to_string(),
         "author": reply.author.to_string(),
         "shift": shift,
         "mention": flags[0],
         "toggle": flags[1],
      })
      .to_string();
      if let Some(answer) = surfaces::fire_filter(&listener, &payload) {
         flags = reply_answer(&answer, flags);
      }
   }
   flags
}

/// `flags` with what a `reply` listener's `answer` sets.
fn reply_answer(answer: &str, flags: [bool; 2]) -> [bool; 2] {
   let answer = serde_json::from_str::<Value>(answer).unwrap_or_default();
   let flag = |name: &str, now| answer.get(name).and_then(Value::as_bool).unwrap_or(now);
   [flag("mention", flags[0]), flag("toggle", flags[1])]
}

/// The mouse button of a plugin button's context press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextButton {
   Right,
   Middle,
}

impl ContextButton {
   /// The button in the `MouseDownEvent` at `event`, `None` for the left one.
   ///
   /// # Safety
   ///
   /// `event` is null or the live event GPUI hands a mouse listener.
   pub const unsafe fn of(event: *const u8) -> Option<Self> {
      /// `MouseDownEvent::button`'s byte, past the two `Navigate` niches
      /// (see `double_click.rs`): `Left` 2, `Right` 3, then `Middle` 4 in
      /// GPUI's declaration order.
      const BUTTON: usize = 0x10;
      const RIGHT: u8 = 3;
      const MIDDLE: u8 = 4;
      if event.is_null() {
         return None;
      }
      // SAFETY: forwarded from the caller.
      match unsafe { event.add(BUTTON).read() } {
         RIGHT => Some(Self::Right),
         MIDDLE => Some(Self::Middle),
         _ => None,
      }
   }

   const fn name(self) -> &'static str {
      match self {
         Self::Right => "right",
         Self::Middle => "middle",
      }
   }
}

/// Where a plugin's button sits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonPlace {
   /// The chat bar.
   Composer,
   /// The account row at the foot of the channel list.
   Account,
   /// The toolbar over a chat.
   Header,
   /// The toolbar over a hovered message.
   Message,
}

impl ButtonPlace {
   const ALL: [Self; 4] = [Self::Composer, Self::Account, Self::Header, Self::Message];

   const fn name(self) -> &'static str {
      match self {
         Self::Composer => "composer",
         Self::Account => "account",
         Self::Header => "header",
         Self::Message => "message",
      }
   }

   /// Whether this build tells of context presses there.
   fn hooked(self) -> bool {
      match self {
         Self::Composer => super::buttons::hooked(),
         Self::Account => super::buttons::account_hooked(),
         Self::Header => crate::toolbar::ready(),
         Self::Message => message_hooked(),
      }
   }

   /// Whether a listener with `options` hears of presses here. One that names
   /// no place hears of the two it did before places had names.
   fn heard(self, options: &str) -> bool {
      place_named(options)
         .map_or(matches!(self, Self::Composer | Self::Account), |place| place.is_ok_and(|place| place == self))
   }
}

/// The `place` in a `button-context` listener's options: `None` when it names
/// none, and an error for one there isn't.
fn place_named(options: &str) -> Option<Result<ButtonPlace, SurfaceError>> {
   let options = serde_json::from_str::<Value>(options).ok()?;
   let name = options.get("place")?;
   Some(
      ButtonPlace::ALL
         .into_iter()
         .find(|place| name == place.name())
         .ok_or(SurfaceError::Invalid),
   )
}

#[cfg(x86_desktop)]
fn message_hooked() -> bool {
   crate::message_toolbar::tells_context()
}

#[cfg(not(x86_desktop))]
const fn message_hooked() -> bool {
   false
}

/// A right or middle click on a plugin's button.
#[derive(Clone, Copy, Debug)]
pub struct ContextPress {
   pub place:   ButtonPlace,
   pub mouse:   ContextButton,
   /// The channel of the bar the button sat in, when known.
   pub channel: Option<u64>,
   /// The message the button's toolbar is over.
   pub message: Option<u64>,
}

/// Whether anything listens for context presses in `place`.
#[cfg_attr(not(x86_desktop), allow(dead_code, reason = "asked by the x86 message toolbar"))]
pub fn hears_context(place: ButtonPlace) -> bool {
   surfaces::of(AREA, "button-context")
      .iter()
      .any(|listener| place.heard(&listener.options))
}

/// Tells the `button-context` listeners of the plugin owning mounted button
/// `button` of `press`, answering whether any listens. A wasm plugin's button
/// goes only to that plugin, with its node's `tag`; a JS plugin's button goes
/// to every JS listener, as JS buttons have no owner on this side.
pub fn button_context(button: u64, press: &ContextPress) -> bool {
   if !surfaces::any(AREA, "button-context") {
      return false;
   }
   if button & phoenix_runtime::wasm::OWNED == 0 {
      return context_pressed(button, None, press);
   }
   phoenix_runtime::wasm::imports::mounted_by(button)
      .is_some_and(|owner| context_pressed(button, Some(owner), press))
}

/// [`button_context`] for a button whose `owner` is known, the plugin and the
/// tag it gave the button.
pub fn context_pressed(button: u64, owner: Option<(String, u32)>, press: &ContextPress) -> bool {
   let mut plugins: Vec<String> = surfaces::of(AREA, "button-context")
      .into_iter()
      .filter(|listener| press.place.heard(&listener.options))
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
   let channel = press
      .channel
      .or_else(|| drawn().ok())
      .map(|channel| channel.to_string());
   let payload = json!({
      "button": button,
      "tag": owner.map(|(_, tag)| tag),
      "mouse": press.mouse.name(),
      "channel": channel,
      "place": press.place.name(),
      "message": press.message.map(|message| message.to_string()),
   })
   .to_string();
   for plugin in plugins {
      let _ = worker().send(Event {
         kind:    "button-context",
         plugin:  Some(plugin),
         place:   Some(press.place),
         fields:  None,
         payload: payload.clone(),
      });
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

/// Whether a `key` listener took the key.
#[cfg(x86_desktop)]
fn handled(answer: &str) -> bool {
   serde_json::from_str::<Value>(answer)
      .is_ok_and(|answer| answer.get("handled").and_then(Value::as_bool) == Some(true))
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
      let open = super::draft::focused_channel(focus);
      let field = if open.is_none() {
         // SAFETY: on GPUI's thread before any handler of the key leases.
         unsafe { super::fields::focused(focus) }
      } else {
         None
      };
      let Some(channel) = open.or(field) else {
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
      if field.is_none() && is_paste(key) && surfaces::any(AREA, "paste") && let Some(taken) = paste(channel) {
         return taken;
      }
      if surfaces::any(AREA, "key") {
         let mut payload = json!({
            "key": key.key,
            "ctrl": key.ctrl,
            "shift": key.shift,
            "alt": key.alt,
            "meta": key.meta,
            "text": key.text,
            "repeat": key.repeat,
            "channel": channel.to_string(),
         });
         if let Some(field) = field {
            payload["channel"] = Value::Null;
            payload["field"] = super::fields::named(field);
            let payload = payload.to_string();
            let answer = surfaces::of(AREA, "key")
               .iter()
               .filter(|listener| super::fields::hears_keys(&listener.options))
               .find_map(|listener| surfaces::fire_filter(listener, &payload));
            // What the listener had changed goes in before the key does more.
            let app = crate::gpui::known_app();
            if !app.is_null() {
               // SAFETY: Discord's live app on its own thread, as above.
               unsafe { super::fields::put_in(app.cast(), field) };
            }
            return answer.is_some_and(|answer| handled(&answer));
         }
         let payload = payload.to_string();
         if let Some(answer) = surfaces::filter(AREA, "key", &payload) {
            return handled(&answer);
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

/// Masks the text picked in a page's text box with the link on the clipboard.
/// Whether it did, so nothing else pastes it.
///
/// # Safety
///
/// `window` and `app` are the live ones a key is being dispatched with, on
/// GPUI's thread.
#[cfg(all(x86_desktop, windows))]
pub unsafe fn paste_link(window: *const std::ffi::c_void, app: *mut std::ffi::c_void) -> bool {
   use crate::modal::field_keys;
   // SAFETY: forwarded from the caller.
   let (focus, picked) = unsafe {
      let focus = super::draft::window_focus(window);
      (focus, field_keys::picked(focus, app))
   };
   picked.is_some_and(|picked| mask_link(focus, &picked))
}

/// Masks `picked`, what the page text box with the focus `focus` has picked,
/// with the link on the clipboard, if it holds one.
#[cfg(all(x86_desktop, windows))]
pub fn mask_link(focus: u64, picked: &crate::modal::field_keys::Picked) -> bool {
   clipboard::text().is_some_and(|text| crate::modal::field_keys::paste(focus, picked, &text))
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
   fn a_press_reaches_only_listeners_of_its_place() {
      let listener = |plugin: &str, options: &str| {
         SurfaceListener {
            id:      1,
            plugin:  plugin.to_owned(),
            area:    AREA,
            kind:    "button-context".to_owned(),
            options: options.to_owned(),
            owner:   SurfaceOwner::Wasm,
         }
      };
      let mut press = Event {
         kind:    "button-context",
         plugin:  Some("a".to_owned()),
         place:   Some(ButtonPlace::Message),
         fields:  None,
         payload: String::new(),
      };
      let (message, header) = (r#"{"place":"message"}"#, r#"{"place":"header"}"#);
      assert!(press.reaches(&listener("a", message)));
      assert!(!press.reaches(&listener("a", header)));
      assert!(!press.reaches(&listener("a", "null")));
      assert!(!press.reaches(&listener("b", message)));
      press.place = Some(ButtonPlace::Composer);
      assert!(press.reaches(&listener("a", "null")));
      press.place = None;
      assert!(press.reaches(&listener("a", header)));
   }

   #[test]
   fn a_reply_answer_sets_only_what_it_names() {
      assert_eq!(reply_answer(r#"{"mention":false}"#, [true, false]), [false, false]);
      assert_eq!(reply_answer(r#"{"toggle":true}"#, [true, false]), [true, true]);
      assert_eq!(reply_answer("null", [true, false]), [true, false]);
      assert_eq!(reply_answer(r#"{"mention":1}"#, [true, false]), [true, false]);
   }

   #[test]
   fn an_overlay_is_a_line_or_parts() {
      let parse = |json: &str| parse_line(&serde_json::from_str(json).unwrap());
      let part = |text: &str, tone| Part {
         text: text.to_owned(),
         tone,
      };
      assert_eq!(parse(r#"{"text":null}"#).unwrap(), (vec![], false));
      assert_eq!(
         parse(r#"{"text":"1/2","tone":"caution"}"#).unwrap(),
         (vec![part("1/2", Tone::Caution)], false)
      );
      assert_eq!(
         parse(r#"{"text":"1/2","parts":[{"text":"1","tone":"brand"},{"text":"/2","color":255}],"place":"inside"}"#)
            .unwrap(),
         (vec![part("1", Tone::Brand), part("/2", Tone::Color(255))], true)
      );
      assert!(parse(r#"{"parts":[{"tone":"brand"}]}"#).is_err());
      assert!(parse(r#"{"text":"1","color":16777216}"#).is_err());
      assert!(parse(r#"{"text":"1","place":"under"}"#).is_err());
   }

   #[test]
   fn a_button_context_listener_picks_a_place() {
      assert!(ButtonPlace::Account.heard("null"));
      assert!(!ButtonPlace::Message.heard("null"));
      assert!(ButtonPlace::Message.heard(r#"{"place":"message"}"#));
      assert!(!ButtonPlace::Composer.heard(r#"{"place":"message"}"#));
      assert!(place_named(r#"{"place":"moon"}"#).is_some_and(|place| place.is_err()));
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
