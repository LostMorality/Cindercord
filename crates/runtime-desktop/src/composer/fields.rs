//! Discord's text boxes other than the message box: the custom status, About
//! Me, a channel's topic, a note. Every one of them, plain or rich, holds a
//! `RichTextState` of the kind [`super::draft`] reads, and a box in the element
//! tree follows its editor's focus. The layout hook meets that box each time it
//! is drawn, which is where a field gets its names, where its text is noticed
//! changing, where edits wait to go in and where a strip over it is drawn.
//!
//! A field goes by its editor's entity id, which stands in for the channel
//! wherever [`super::popup`] tells one box from another.

use std::{
   cell::Cell,
   ffi::c_void,
   panic,
   ptr,
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
};

use phoenix_hook::image::Image;
use phoenix_runtime::SurfaceListener;
use phoenix_sigs::locate::gpui::composer_input::FollowedFocus;
use serde_json::{
   Value,
   json,
};

use super::{
   draft,
   input::Change,
};
use crate::gpui;

/// How many fields are remembered. A reused slot gets another version, so what
/// a closed field left behind never matches a live one.
const KEPT: usize = 32;
/// How many editors are, past what a page of one-line inputs draws at once: one
/// that was forgotten would pass for a box people write in.
const EDITORS: usize = 512;
/// Where a field's strip goes from: over Discord's windows, which these fields
/// mostly sit in, and odd as their priorities are even.
const STRIP_PRIORITY: usize = 0x7FF_FFFF;
/// A one-line field the original has a multi-line box for.
const STATUS: &str = "custom-status-input";
/// Parts of the names around boxes nobody writes prose in: the message box,
/// which has events of its own, helpers, secrets and `AutoMod`'s word lists.
const NOT_WRITING: [&str; 17] = [
   "composer-field",
   "phoenix",
   "sunbird",
   "search",
   "filter",
   "password",
   "secret",
   "token",
   "mfa",
   "totp",
   "code",
   "keyword",
   "automod",
   "regex",
   "quick-switcher",
   "autocomplete",
   "hex",
];

/// The boxes around the text of a message being edited.
const EDITING: [&str; 2] = ["edit-field", "edit-scrollbar"];

/// What a field was built as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
   /// Mana's one-line input, which Discord asks for names, links and searches
   /// with.
   Line,
   /// Mana's text area.
   Area,
   /// A rich text box, drawn without either.
   Rich,
   /// One of a plugin's own.
   Ours,
}

#[derive(Clone, Debug)]
struct Known {
   /// The editor's `FocusId`.
   focus:  u64,
   entity: u64,
   kind:   Kind,
}

/// A field as it was last drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Field {
   id:        u64,
   window:    usize,
   focus:     u64,
   /// The names of the boxes it is in, outermost first.
   names:     Vec<String>,
   text:      String,
   selection: (usize, usize),
}

impl Field {
   /// A `draft-changed` payload, with `field` beside what a message box has.
   fn json(&self, focused: bool) -> Value {
      json!({
         "channel": null,
         "text": self.text,
         "selection": [self.selection.0, self.selection.1],
         "editing": self.names.iter().any(|name| EDITING.iter().any(|part| name.starts_with(part))),
         "thread": false,
         "reply": null,
         "field": {
            "id": self.id.to_string(),
            "name": self.names.last(),
            "names": self.names,
            "focused": focused,
         },
      })
   }

   /// Whether it is `name`'s, or in a box of that name.
   fn is(&self, name: &str) -> bool {
      self.names.iter().any(|own| own == name)
   }
}

type FieldNew = unsafe extern "C" fn(*mut c_void, *const u32) -> *mut c_void;

static FOLLOWED: OnceLock<FollowedFocus> = OnceLock::new();
static LINE_NEW: OnceLock<FieldNew> = OnceLock::new();
static AREA_NEW: OnceLock<FieldNew> = OnceLock::new();
static KNOWN: Mutex<Vec<Known>> = Mutex::new(Vec::new());
/// The field that has the focus, while someone writes there.
static WRITING: Mutex<Option<Field>> = Mutex::new(None);
/// Fields plugins asked for by name, as last drawn.
static NAMED: Mutex<Vec<Field>> = Mutex::new(Vec::new());
static EDITS: Mutex<Vec<(u64, Change)>> = Mutex::new(Vec::new());
/// Whether a plugin hears of any field.
static WANTED: AtomicBool = AtomicBool::new(false);

thread_local! {
   /// While a plugin's own field is built.
   static OURS: Cell<bool> = const { Cell::new(false) };
}

/// Which fields a listener hears of beside the message box.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Hears {
   Nothing,
   /// The one being written in.
   Writing,
   /// Those of these names, focused or not.
   Named(Vec<String>),
}

fn hears(options: &str) -> Hears {
   let fields = serde_json::from_str::<Value>(options)
      .ok()
      .and_then(|mut options| Some(options.get_mut("fields")?.take()));
   match fields {
      Some(Value::String(which)) if which == "all" => Hears::Writing,
      Some(Value::Array(names)) => {
         let names = names
            .iter()
            .filter_map(|name| name.as_str().map(str::to_owned))
            .collect::<Vec<_>>();
         if names.is_empty() { Hears::Nothing } else { Hears::Named(names) }
      },
      _ => Hears::Nothing,
   }
}

/// Whether `listener` asked for fields, and whether for those only.
pub fn asked(listener: &SurfaceListener) -> (bool, bool) {
   let hears = hears(&listener.options);
   (hears != Hears::Nothing, matches!(hears, Hears::Named(_)))
}

/// Settles who hears of fields anew, `added` among them before it is kept.
pub fn listeners_changed(added: Option<&SurfaceListener>) {
   let wanted = supported()
      && (added.is_some_and(|added| asked(added).0)
         || ["draft-changed", "key"].iter().any(|kind| {
            crate::surfaces::of(phoenix_runtime::Surface::Composer, kind)
               .iter()
               .any(|listener| asked(listener).0)
         }));
   if WANTED.swap(wanted, Ordering::AcqRel) != wanted {
      if !wanted {
         *WRITING.lock().unwrap_or_else(PoisonError::into_inner) = None;
         NAMED.lock().unwrap_or_else(PoisonError::into_inner).clear();
         EDITS.lock().unwrap_or_else(PoisonError::into_inner).clear();
      }
      // The layout hook goes in, and out, at the next flush.
      crate::mana_theme::request_apply();
      crate::accessories::invalidate_discord_windows();
   }
}

/// Whether the layout hook is needed for fields.
pub fn wanted() -> bool {
   WANTED.load(Ordering::Acquire)
}

pub fn supported() -> bool {
   FOLLOWED.get().is_some()
      && LINE_NEW.get().is_some()
      && draft::located()
      && draft::reads_focus()
      && crate::elements::supported()
}

/// Locates the focus an element follows and notes Discord's fields as they are
/// built.
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = crate::located::FOLLOWED_FOCUS
      .get(ix)
      .and_then(|followed| Ok((followed, crate::located::TEXT_FIELDS.get(ix)?)));
   let (followed, fields) = match found {
      Ok(found) => found,
      Err(err) => {
         log::warn!("text fields: {err}, plugins only read the message box");
         return;
      },
   };
   let hook = |target: usize, detour: FieldNew, into: &OnceLock<FieldNew>, what| {
      // SAFETY: runs from `prepare` before Discord's threads, and the locator
      // checked that the constructor writes its return slot, the first
      // argument, from the `&Entity<FieldState>` in the second.
      if let Some(original) =
         unsafe { crate::hook_sret::<FieldNew>(image, target, detour as *const () as usize, what) }
      {
         let _ = into.set(original);
      }
   };
   hook(fields.text_input_new, line_built, &LINE_NEW, "text fields: one-line inputs");
   hook(fields.text_area_new, area_built, &AREA_NEW, "text fields: text areas");
   if LINE_NEW.get().is_none() {
      log::warn!("text fields: one-line inputs can't be told apart, plugins only read the message box");
      return;
   }
   let _ = FOLLOWED.set(followed);
}

unsafe extern "C" fn line_built(out: *mut c_void, entity: *const u32) -> *mut c_void {
   // SAFETY: the constructor's own live `&Entity<FieldState>`.
   unsafe { built(entity, Kind::Line) };
   // SAFETY: forwards the constructor's own arguments.
   unsafe { (LINE_NEW.wait())(out, entity) }
}

unsafe extern "C" fn area_built(out: *mut c_void, entity: *const u32) -> *mut c_void {
   // SAFETY: the constructor's own live `&Entity<FieldState>`.
   unsafe { built(entity, Kind::Area) };
   // SAFETY: forwards the constructor's own arguments.
   unsafe { (AREA_NEW.wait())(out, entity) }
}

/// Notes the editor of the field at `entity`.
///
/// # Safety
/// `entity` is null or a live `Entity<FieldState>`, on GPUI's thread.
unsafe fn built(entity: *const u32, kind: Kind) {
   if !wanted() || entity.is_null() {
      return;
   }
   let _ = panic::catch_unwind(|| {
      let app = gpui::known_app();
      if app.is_null() {
         return;
      }
      let kind = if OURS.get() { Kind::Ours } else { kind };
      // SAFETY: forwarded from the caller, with the app its entities are in.
      let Some(editor) = (unsafe { crate::modal::field_editor(app, entity) }) else {
         return;
      };
      super::input::met_editor(editor);
      let editor = editor[0];
      // SAFETY: an entity id read from a live field, which the lookup checks.
      let focus = unsafe { draft::editor_focus((&raw const editor).cast(), app.cast()) };
      if focus != 0 {
         let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
         remember(&mut known, Known {
            focus,
            entity: editor,
            kind,
         });
      }
   });
}

fn remember(known: &mut Vec<Known>, field: Known) {
   known.retain(|known| known.focus != field.focus);
   if known.len() == EDITORS {
      known.remove(0);
   }
   known.push(field);
}

/// Builds one of our own fields, which plugins aren't told of.
pub fn ours<T>(build: impl FnOnce() -> T) -> T {
   let before = OURS.replace(true);
   let field = build();
   OURS.set(before);
   field
}

/// Whether people write prose in a field of `kind` inside the boxes `names`.
fn writes(kind: Kind, names: &[String]) -> bool {
   let meant = match kind {
      Kind::Ours => return false,
      Kind::Line => names.iter().any(|name| name == STATUS),
      Kind::Area | Kind::Rich => true,
   };
   meant
      && !names
         .iter()
         .any(|name| NOT_WRITING.iter().any(|part| name.contains(part)))
}

/// The field with the focus id `focus`, `None` for a message box and what no
/// editor has.
fn known(focus: u64) -> Option<Known> {
   if focus == 0 || draft::focused_channel(focus).is_some() {
      return None;
   }
   KNOWN
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .iter()
      .rev()
      .find(|known| known.focus == focus)
      .cloned()
      .or_else(|| {
         Some(Known {
            focus,
            entity: crate::ctrl_enter::editor_of(focus)?,
            kind: Kind::Rich,
         })
      })
}

/// Reads the text and selection of the editor `entity`, `None` while it is
/// leased, gone, or composes with an IME.
///
/// # Safety
/// `app` is the live `App`, on GPUI's thread.
unsafe fn read(entity: u64, focus: u64, app: *mut u8) -> Option<(String, (usize, usize))> {
   // SAFETY: the lookup answers null for an entity that is leased or gone.
   unsafe {
      let state = draft::editor_state_of((&raw const entity).cast(), app);
      if state.is_null()
         || draft::editor_focus((&raw const entity).cast(), app) != focus
         || draft::composing(state)
      {
         return None;
      }
      let (text, start, end) = draft::text_of(state)?;
      let selection = (draft::utf16_at(&text, start), draft::utf16_at(&text, end));
      Some((text, selection))
   }
}

/// Meets a box as it is laid out: notes the field whose focus it follows, puts
/// waiting edits in and answers what to draw over it.
///
/// # Safety
/// `interactivity` is what the live `Div` being laid out in `window` boxes, on
/// GPUI's thread, and `above` answers the names of the boxes it is in.
pub unsafe fn lay_out<'a>(
   interactivity: *const u8,
   window: usize,
   above: impl Fn() -> Vec<&'a [u8]>,
) -> Option<gpui::RawAnyElement> {
   let followed = FOLLOWED.get()?;
   let focused = {
      let window = ptr::with_exposed_provenance::<c_void>(window);
      // SAFETY: the caller's live window.
      unsafe { draft::window_focus(window) }
   };
   left(window, focused);
   // SAFETY: the live `Interactivity`, whose handle is there unless its tag
   // says it isn't.
   let focus = unsafe {
      if interactivity.add(followed.tag).read() == FollowedFocus::NONE {
         return None;
      }
      interactivity.add(followed.handle).cast::<u64>().read_unaligned()
   };
   let known = known(focus)?;
   let app = gpui::known_app().cast::<u8>();
   if app.is_null() {
      return None;
   }
   // SAFETY: Discord's live app on its own thread.
   unsafe { put_in(app, known.entity) };
   // SAFETY: as above.
   let (text, selection) = unsafe { read(known.entity, focus, app) }?;
   let names = above()
      .iter()
      .filter_map(|name| std::str::from_utf8(name).ok().map(str::to_owned))
      .collect::<Vec<_>>();
   let field = Field {
      id: known.entity,
      window,
      focus,
      names,
      text,
      selection,
   };
   if known.kind != Kind::Ours {
      tell_named(&field, focus == focused);
   }
   if focus != focused || !writes(known.kind, &field.names) {
      return None;
   }
   let id = field.id;
   write(field);
   super::popup::over_field(id).map(|strip| crate::deferred::overlay(strip, Some(STRIP_PRIORITY)))
}

/// Forgets the field being written in once its `window` has another `focused`.
fn left(window: usize, focused: u64) {
   let mut writing = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
   let Some(field) = writing.take_if(|field| field.window == window && field.focus != focused) else {
      return;
   };
   drop(writing);
   let payload = field.json(false);
   send(&payload, |hears| *hears == Hears::Writing);
}

/// Keeps `field` as the one written in, and tells of it when it changed.
fn write(field: Field) {
   let mut writing = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
   if writing.as_ref() == Some(&field) {
      return;
   }
   let payload = field.json(true);
   *writing = Some(field);
   drop(writing);
   send(&payload, |hears| *hears == Hears::Writing);
}

/// Tells who asked for `field` by name of its text.
fn tell_named(field: &Field, focused: bool) {
   let asked = |hears: &Hears| {
      matches!(hears, Hears::Named(names) if names.iter().any(|name| field.is(name)))
   };
   let any = crate::surfaces::of(phoenix_runtime::Surface::Composer, "draft-changed")
      .iter()
      .any(|listener| asked(&hears(&listener.options)));
   if !any {
      return;
   }
   let mut named = NAMED.lock().unwrap_or_else(PoisonError::into_inner);
   if named.contains(field) {
      return;
   }
   named.retain(|known| known.id != field.id);
   if named.len() == KEPT {
      named.remove(0);
   }
   named.push(field.clone());
   drop(named);
   send(&field.json(focused), asked);
}

fn send(payload: &Value, to: impl Fn(&Hears) -> bool) {
   super::surface::field_changed(payload.to_string(), |options| to(&hears(options)));
}

/// The field with the focus id `focus` while someone writes there, read again.
///
/// # Safety
/// Called on GPUI's thread while a key is dispatched, with nothing leased.
pub unsafe fn focused(focus: u64) -> Option<u64> {
   if !wanted() || focus == 0 {
      return None;
   }
   let app = gpui::known_app().cast::<u8>();
   let id = WRITING
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .filter(|field| field.focus == focus)?
      .id;
   if app.is_null() {
      return None;
   }
   // SAFETY: Discord's live app on its own thread.
   let (text, selection) = unsafe { read(id, focus, app) }?;
   let field = WRITING
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .clone()
      .filter(|field| field.id == id)?;
   write(Field {
      text,
      selection,
      ..field
   });
   Some(id)
}

/// What a listener for `key` is answered `get-draft` with for `id`.
pub fn json(id: u64) -> Option<Value> {
   WRITING
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .filter(|field| field.id == id)
      .map(|field| field.json(true))
      .or_else(|| {
         NAMED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|field| field.id == id)
            .map(|field| field.json(false))
      })
}

/// The `field` of `key`'s payload for `id`.
pub fn named(id: u64) -> Value {
   json(id).map_or(Value::Null, |mut draft| draft["field"].take())
}

/// Whether `id` is the field being written in.
pub fn writing_in(id: u64) -> bool {
   WRITING
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .is_some_and(|field| field.id == id)
}

/// The focus id of the field `id`, for giving it back after a press.
pub fn focus_of(id: u64) -> Option<u64> {
   WRITING
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .filter(|field| field.id == id)
      .map(|field| field.focus)
}

/// Whether a listener with `options` hears of keys in fields.
pub fn hears_keys(options: &str) -> bool {
   hears(options) == Hears::Writing
}

/// Whether a listener with `options` hears of the message box.
pub fn hears_message_box(options: &str) -> bool {
   !matches!(hears(options), Hears::Named(_))
}

/// Has `change` go into the field `id`: with the key being dispatched, or as it
/// is next drawn.
pub fn edit(id: u64, change: Change) -> bool {
   if !writing_in(id) {
      return false;
   }
   EDITS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .push((id, change));
   crate::accessories::invalidate_discord_windows();
   true
}

/// Takes the edits waiting for the field `id`, and drops those of fields that
/// are not `live` any more, which nothing would take.
fn take_edits(
   waiting: &mut Vec<(u64, Change)>,
   id: u64,
   live: impl Fn(u64) -> bool,
) -> Vec<Change> {
   let edits = waiting
      .extract_if(.., |(field, _)| *field == id)
      .map(|(_, change)| change)
      .collect();
   waiting.retain(|(field, _)| live(*field));
   edits
}

/// Puts the edits waiting for the field `id` in.
///
/// # Safety
/// `app` is the live `App`, on GPUI's thread, and nothing leases the field.
pub unsafe fn put_in(app: *mut u8, id: u64) {
   let edits = {
      let mut waiting = EDITS.lock().unwrap_or_else(PoisonError::into_inner);
      take_edits(&mut waiting, id, |field| {
         // SAFETY: the caller's app, and an entity id, which is two halves.
         unsafe { crate::redraw::is_entity_live(app.cast(), (&raw const field).cast()) }
      })
   };
   for change in edits {
      // SAFETY: an entity id the lookup checks, and the caller's app.
      if !unsafe { super::input::change_editor(&change, id, app.cast()) } {
         log::info!("text fields: an edit found no text to go in");
      }
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   fn names(names: &[&str]) -> Vec<String> {
      names.iter().map(|&name| name.to_owned()).collect()
   }

   #[test]
   fn only_boxes_people_write_in_count() {
      assert!(writes(Kind::Rich, &names(&["user-settings", "about-me"])));
      assert!(writes(Kind::Area, &names(&["note-input"])));
      assert!(writes(Kind::Line, &names(&["custom-status-form", STATUS])));
      assert!(!writes(Kind::Line, &names(&["server-name"])));
      assert!(!writes(Kind::Rich, &names(&["message-search"])));
      assert!(!writes(Kind::Rich, &names(&["composer-field"])));
      assert!(!writes(Kind::Area, &names(&["automod-keywords"])));
      assert!(!writes(Kind::Ours, &names(&["about-me"])));
   }

   #[test]
   fn edits_of_a_field_that_closed_are_dropped() {
      let edit = |text: &str| Change::Insert(text.to_owned());
      let mut waiting = vec![
         (1, edit("a")),
         (2, edit("b")),
         (3, edit("c")),
         (1, edit("d")),
      ];
      assert_eq!(take_edits(&mut waiting, 1, |field| field == 3), [
         edit("a"),
         edit("d")
      ]);
      assert_eq!(waiting, [(3, edit("c"))]);
   }

   #[test]
   fn a_listener_asks_for_all_or_some_fields() {
      assert_eq!(hears("null"), Hears::Nothing);
      assert_eq!(hears(r#"{"fields":"all"}"#), Hears::Writing);
      assert_eq!(hears(r#"{"fields":[]}"#), Hears::Nothing);
      assert_eq!(
         hears(r#"{"fields":["custom-status-input"]}"#),
         Hears::Named(names(&["custom-status-input"]))
      );
      assert!(hears_message_box("null"));
      assert!(hears_message_box(r#"{"fields":"all"}"#));
      assert!(!hears_message_box(r#"{"fields":["about-me"]}"#));
      assert!(!hears_keys("null"));
   }

   #[test]
   fn a_field_built_again_is_known_once() {
      let mut known = Vec::new();
      for turn in 0..600 {
         remember(&mut known, Known {
            focus:  turn,
            entity: turn + 100,
            kind:   Kind::Area,
         });
      }
      assert_eq!(known.len(), EDITORS);
      remember(&mut known, Known {
         focus:  599,
         entity: 7,
         kind:   Kind::Line,
      });
      assert_eq!(known.len(), EDITORS);
      assert_eq!(known.last().map(|known| known.entity), Some(7));
   }

   #[test]
   fn a_field_reads_like_a_message_box_with_its_names() {
      let field = Field {
         id:        5,
         window:    1,
         focus:     9,
         names:     names(&["custom-status-form", STATUS]),
         text:      "hi".to_owned(),
         selection: (2, 2),
      };
      let payload = field.json(true);
      assert_eq!(payload["selection"], json!([2, 2]));
      assert_eq!(payload["field"]["id"], "5");
      assert_eq!(payload["field"]["name"], STATUS);
      assert!(field.is("custom-status-form"));
      assert_eq!(payload["editing"], false);
      let edit = Field {
         names: names(&["msg", "edit-scrollbar"]),
         ..field
      };
      assert_eq!(edit.json(true)["editing"], true);
   }
}
