//! The message box's draft: read after every change through the chat pane's
//! observer of its editor, and edited by moving the editor's selection
//! before GPUI's own insert replaces it.
//!
//! Discord keeps byte offsets snapped to UTF-8 boundaries. Plugins see and
//! give UTF-16 offsets, as a browser's `selectionStart` does.

use std::{
   ffi::c_void,
   panic,
   ptr,
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
   },
};

use phoenix_hook::image::Image;
use phoenix_sigs::locate::{
   composer::ComposerDraft,
   gpui::composer_input::RichTextFocus,
};

use crate::{
   located,
   reply_commands::Reply,
};

type ChangeFn = unsafe extern "C" fn(usize, usize);
type LookupFn = unsafe extern "C" fn(*mut u8, u32, u32) -> *mut u8;

/// The longest draft read, past Discord's own 4000 (Nitro) characters.
const MAX_TEXT: usize = 64 * 1024;
/// How many message boxes' panes and focus ids are remembered, one per
/// open window in practice.
const KEPT: usize = 8;

static FOUND: OnceLock<ComposerDraft> = OnceLock::new();
static FOCUS: OnceLock<RichTextFocus> = OnceLock::new();
static CHANGE: OnceLock<ChangeFn> = OnceLock::new();
/// The panes drawn lately, newest last, with their channels and their
/// editors' focus ids.
static PANES: Mutex<Vec<Pane>> = Mutex::new(Vec::new());
/// The active window's draft as last read.
static CURRENT: Mutex<Option<Draft>> = Mutex::new(None);

#[derive(Clone, Copy)]
struct Pane {
   addr:    usize,
   channel: u64,
   focus:   u64,
}

/// A message box's draft, its selection in UTF-16 offsets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
   pub channel:   u64,
   pub text:      String,
   pub selection: (usize, usize),
   /// The open reply, where this build tells.
   pub reply:     Option<Reply>,
}

impl Draft {
   /// The contract's `get-draft` answer and `draft-changed` payload. The
   /// edit composer and thread side panes are not told apart yet, so
   /// `editing` and `thread` read false.
   pub fn json(&self) -> String {
      serde_json::json!({
         "channel": self.channel.to_string(),
         "text": self.text,
         "selection": [self.selection.0, self.selection.1],
         "editing": false,
         "thread": false,
         "reply": self.reply.map(|reply| serde_json::json!({
            "message": reply.message.to_string(),
            "author": reply.author.to_string(),
         })),
      })
      .to_string()
   }
}

/// Locates the draft and hooks its observer, from the composer buttons'
/// install once the message box's insertion is found.
pub(super) fn install(image: &Image<'static>, ix: &located::LazyIndex<'_>) {
   let found = match located::COMPOSER_DRAFT.get(ix) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("composer draft: {err}, the draft stays unread");
         return;
      },
   };
   match located::RICH_TEXT_FOCUS.get(ix) {
      Ok(focus) => {
         let _ = FOCUS.set(focus);
      },
      Err(err) => log::warn!("composer draft: {err}, keys go unfiltered"),
   }
   let _ = FOUND.set(found);
   // SAFETY: runs from `prepare` before Discord's threads, and the locator
   // checked the observer takes the pane and its Context in the first two
   // integer registers and returns nothing.
   let Some(orig) = (unsafe {
      crate::hook::<ChangeFn>(
         image,
         found.change,
         changed as *const () as usize,
         "composer draft: hook failed",
      )
   }) else {
      return;
   };
   let _ = CHANGE.set(orig);
   log::info!("composer draft: hooked {:#x}", found.change);
}

/// Whether drafts are read and edited in this build.
pub fn located() -> bool {
   CHANGE.get().is_some()
}

/// The active window's draft, once its message box was drawn.
pub fn current() -> Option<Draft> {
   CURRENT.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// The channel whose message box holds the focus id `focus`.
pub fn focused_channel(focus: u64) -> Option<u64> {
   if focus == 0 {
      return None;
   }
   PANES
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .iter()
      .rev()
      .find(|pane| pane.focus == focus)
      .map(|pane| pane.channel)
}

/// The focus id `window` has focused, 0 for none.
///
/// # Safety
///
/// `window` is the live `&mut Window` a key is being dispatched to.
pub unsafe fn window_focus(window: *const c_void) -> u64 {
   let Some(focus) = FOCUS.get() else { return 0 };
   // SAFETY: the caller's live `Window`, whose `Option<FocusId>` sits at
   // `focused` with a zero first half for `None`.
   unsafe {
      window
         .cast::<u8>()
         .add(focus.focused)
         .cast::<u64>()
         .read_unaligned()
   }
}

/// Focuses `id` in `window` if it has no focus, or whatever it has with
/// `over`. GPUI drops an id whose element is gone.
///
/// # Safety
///
/// `window` is the live `&mut Window` in one of its renders, and `id` one
/// [`window_focus`] read from it.
pub unsafe fn restore_focus(window: *mut c_void, id: u64, over: bool) {
   let Some(focus) = FOCUS.get() else { return };
   // SAFETY: the caller's live `Window`, whose `Option<FocusId>` at
   // `focused` is the bare id when set.
   unsafe {
      if over || window_focus(window) == 0 {
         window
            .cast::<u8>()
            .add(focus.focused)
            .cast::<u64>()
            .write_unaligned(id);
      }
   }
}

/// Gives `window`'s focus back to `channel`'s message box, as a press on
/// something floating over it would otherwise leave it elsewhere. GPUI
/// works out focus and blur events from this field on its next draw, as
/// `Window::focus` relies on.
///
/// # Safety
///
/// `window` is the live `&mut Window` a mouse event is being dispatched to.
pub unsafe fn refocus(window: *const c_void, channel: u64) -> bool {
   let Some(focus) = FOCUS.get() else { return false };
   let Some(id) = PANES
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .iter()
      .rev()
      .find(|pane| pane.channel == channel && pane.focus != 0)
      .map(|pane| pane.focus)
      .or_else(|| super::fields::focus_of(channel))
   else {
      return false;
   };
   if window.is_null() {
      return false;
   }
   // SAFETY: the caller's live `Window`; `Option<FocusId>` at `focused` is
   // the bare id when set, as `window_focus` reads it.
   unsafe {
      window
         .cast::<u8>()
         .cast_mut()
         .add(focus.focused)
         .cast::<u64>()
         .write_unaligned(id);
   }
   true
}

unsafe extern "C" fn changed(pane: usize, cx: usize) {
   let orig = *CHANGE.wait();
   // SAFETY: forwards the pane and Context unchanged.
   unsafe { orig(pane, cx) };
   let _ = panic::catch_unwind(|| {
      let Some(channel) = PANES
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .iter()
         .rev()
         .find(|known| known.addr == pane)
         .map(|known| known.channel)
      else {
         return;
      };
      if super::input::drawn_channel() != Some(channel) {
         return;
      }
      // SAFETY: the observer just read this pane's editor through the App
      // its Context opens with, on GPUI's thread, and has returned its lease.
      if let Some(draft) = unsafe { read(pane, app_of(cx), channel) } {
         publish(draft);
      }
   });
}

/// Notes the pane the active window drew for `channel` and reads its draft.
///
/// # Safety
///
/// Called on GPUI's thread after the message box was drawn, with this
/// render's pane and Context still live and the editor not leased.
pub(super) unsafe fn drawn(pane: usize, channel: u64, cx: usize) {
   let app = app_of(cx);
   // SAFETY: forwarded from the caller.
   let focus = unsafe { focus_of(pane, app) };
   {
      let mut panes = PANES.lock().unwrap_or_else(PoisonError::into_inner);
      panes.retain(|known| known.addr != pane && known.channel != channel);
      if panes.len() >= KEPT {
         panes.remove(0);
      }
      panes.push(Pane {
         addr: pane,
         channel,
         focus,
      });
   }
   // SAFETY: forwarded from the caller.
   if let Some(draft) = unsafe { read(pane, app, channel) } {
      publish(draft);
   }
}

/// Keeps `draft` and tells the listeners when it changed.
fn publish(draft: Draft) {
   let mut current = CURRENT.lock().unwrap_or_else(PoisonError::into_inner);
   if current.as_ref() == Some(&draft) {
      return;
   }
   let payload = draft.json();
   *current = Some(draft);
   drop(current);
   super::surface::changed(payload);
}

const fn app_of(cx: usize) -> *mut u8 {
   // SAFETY: GPUI's `Context` opens with its `&mut App`.
   unsafe { ptr::with_exposed_provenance::<*mut u8>(cx).read() }
}

/// The pane's `RichTextState`, null while it is leased.
///
/// # Safety
///
/// `pane` is a live chat pane and `app` its live `App`, on GPUI's thread.
pub(super) unsafe fn state(pane: usize, app: *mut u8) -> *mut u8 {
   let (Some(found), Some(editor)) = (FOUND.get(), super::input::editor_offset()) else {
      return ptr::null_mut();
   };
   // SAFETY: the caller's live pane, whose editor `Entity` is at `editor`, and
   // App.
   unsafe { editor_state(found, ptr::with_exposed_provenance(pane + editor), app) }
}

/// The `RichTextState` of the `Entity` at `editor`, null while it is leased.
///
/// # Safety
///
/// `editor` is readable for an entity's 8-byte id and `app` the live `App`, on
/// GPUI's thread.
unsafe fn editor_state(found: &ComposerDraft, editor: *const u32, app: *mut u8) -> *mut u8 {
   // SAFETY: `found.lookup` is the entity map's lookup, which answers null
   // for an entity that is leased or gone instead of panicking. The pane's
   // editor `Entity` opens with its slot index and version.
   unsafe {
      let lookup = std::mem::transmute::<usize, LookupFn>(found.lookup);
      lookup(
         app.add(found.entities),
         editor.read_unaligned(),
         editor.add(1).read_unaligned(),
      )
   }
}

/// The editor's focus id, 0 when unknown.
///
/// # Safety
///
/// As for [`state`].
unsafe fn focus_of(pane: usize, app: *mut u8) -> u64 {
   // SAFETY: forwarded from the caller.
   unsafe { state_focus(state(pane, app)) }
}

/// [`editor_state`] for the fields beside the message box.
///
/// # Safety
///
/// As for [`editor_state`].
pub(super) unsafe fn editor_state_of(editor: *const u8, app: *mut u8) -> *mut u8 {
   FOUND.get().map_or(ptr::null_mut(), |found| {
      // SAFETY: forwarded from the caller.
      unsafe { editor_state(found, editor.cast(), app) }
   })
}

/// The focus id of the editor whose `Entity<RichTextState>` is at `editor`, 0
/// when unknown.
///
/// # Safety
///
/// As for [`editor_state`].
pub unsafe fn editor_focus(editor: *const u8, app: *mut u8) -> u64 {
   let Some(found) = FOUND.get() else { return 0 };
   // SAFETY: forwarded from the caller.
   unsafe { state_focus(editor_state(found, editor.cast(), app)) }
}

/// Whether [`window_focus`] and [`editor_focus`] read anything.
pub fn reads_focus() -> bool {
   FOUND.get().is_some() && FOCUS.get().is_some()
}

/// What is picked in the editor whose `Entity<RichTextState>` is at `editor`.
/// `None` without any, and while an IME composes there.
///
/// # Safety
///
/// As for [`editor_state`].
#[cfg(windows)]
pub unsafe fn editor_picked(
   editor: *const u8,
   app: *mut u8,
) -> Option<crate::modal::field_keys::Picked> {
   // SAFETY: forwarded from the caller, and the state is live while not null.
   let (text, start, end) = unsafe {
      let state = editor_state(FOUND.get()?, editor.cast(), app);
      if state.is_null() || composing(state) {
         return None;
      }
      text_of(state)?
   };
   crate::modal::field_keys::Picked::of(&text, start..end)
}

/// The focus id of the `RichTextState` at `state`, 0 for null.
///
/// # Safety
///
/// `state` is null or a live `RichTextState`.
unsafe fn state_focus(state: *const u8) -> u64 {
   let Some(focus) = FOCUS.get() else { return 0 };
   if state.is_null() {
      return 0;
   }
   // SAFETY: the state's `FocusHandle` opens with its 8-byte `FocusId`.
   unsafe { state.add(focus.handle).cast::<u64>().read_unaligned() }
}

/// The draft text and byte selection of the state at `state`.
///
/// # Safety
///
/// `state` is a live `RichTextState` laid out as located, not leased.
pub(super) unsafe fn text_of(state: *mut u8) -> Option<(String, usize, usize)> {
   let found = FOUND.get()?;
   // SAFETY: the located `String` and selection words of the live state.
   let (ptr, len, start, end) = unsafe {
      (
         state.add(found.text).cast::<*const u8>().read_unaligned(),
         state.add(found.text + 8).cast::<usize>().read_unaligned(),
         state.add(found.selection).cast::<usize>().read_unaligned(),
         state.add(found.selection + 8).cast::<usize>().read_unaligned(),
      )
   };
   if len > MAX_TEXT || (len > 0 && ptr.is_null()) {
      return None;
   }
   let bytes = if len == 0 {
      &[][..]
   } else {
      // SAFETY: the state's `String` holds `len` initialized bytes.
      unsafe { std::slice::from_raw_parts(ptr, len) }
   };
   let text = std::str::from_utf8(bytes).ok()?.to_owned();
   Some((text, start, end))
}

/// Whether an IME composition holds a marked range in the state.
///
/// # Safety
///
/// As for [`text_of`].
pub(super) unsafe fn composing(state: *mut u8) -> bool {
   let Some(found) = FOUND.get() else { return true };
   // SAFETY: the marked range's `Option` tag word of the live state.
   unsafe { state.add(found.marked).cast::<usize>().read_unaligned() != 0 }
}

/// Moves the selection of the state at `state` to bytes `start..end`.
///
/// # Safety
///
/// As for [`text_of`], on GPUI's thread with no lease on the editor, and
/// both offsets char boundaries of its text.
pub(super) unsafe fn select(state: *mut u8, start: usize, end: usize) {
   let Some(found) = FOUND.get() else { return };
   // SAFETY: the located selection words of the live state.
   unsafe {
      state.add(found.selection).cast::<usize>().write_unaligned(start);
      state.add(found.selection + 8).cast::<usize>().write_unaligned(end);
   }
}

/// # Safety
///
/// As for [`state`].
unsafe fn read(pane: usize, app: *mut u8, channel: u64) -> Option<Draft> {
   // SAFETY: forwarded from the caller.
   let state = unsafe { state(pane, app) };
   if state.is_null() {
      return None;
   }
   // SAFETY: a live state the lookup just answered.
   let (text, start, end) = unsafe { text_of(state) }?;
   let selection = (utf16_at(&text, start), utf16_at(&text, end));
   Some(Draft {
      channel,
      text,
      selection,
      reply: crate::reply_commands::open(),
   })
}

/// The UTF-16 offset of byte `byte` in `text`, a byte past the end or
/// inside a character counting as the boundary before it.
pub fn utf16_at(text: &str, byte: usize) -> usize {
   let mut at = byte.min(text.len());
   while !text.is_char_boundary(at) {
      at -= 1;
   }
   text[..at].encode_utf16().count()
}

/// The byte offset of UTF-16 offset `unit` in `text`, `None` past its end or
/// between a surrogate pair.
pub fn byte_at(text: &str, unit: usize) -> Option<usize> {
   let mut units = 0;
   for (byte, ch) in text.char_indices() {
      if units == unit {
         return Some(byte);
      }
      if units > unit {
         return None;
      }
      units += ch.len_utf16();
   }
   (units == unit).then_some(text.len())
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn offsets_round_trip() {
      let text = "a\u{e9}\u{1F600}b";
      assert_eq!(utf16_at(text, 0), 0);
      assert_eq!(utf16_at(text, 1), 1);
      assert_eq!(utf16_at(text, 3), 2);
      assert_eq!(utf16_at(text, 7), 4);
      assert_eq!(utf16_at(text, 8), 5);
      assert_eq!(utf16_at(text, 99), 5);
      assert_eq!(utf16_at(text, 2), 1, "inside a character snaps back");
      for (unit, byte) in [(0, 0), (1, 1), (2, 3), (4, 7), (5, 8)] {
         assert_eq!(byte_at(text, unit), Some(byte));
      }
      assert_eq!(byte_at(text, 3), None, "between a surrogate pair");
      assert_eq!(byte_at(text, 6), None, "past the end");
      assert_eq!(byte_at("", 0), Some(0));
   }

   #[test]
   fn draft_json_has_the_contract_fields() {
      let draft = Draft {
         channel:   42,
         text:      "hi".to_owned(),
         selection: (1, 2),
         reply:     Some(Reply {
            message: 7,
            author:  8,
         }),
      };
      let value: serde_json::Value = serde_json::from_str(&draft.json()).unwrap();
      assert_eq!(value["channel"], "42");
      assert_eq!(value["text"], "hi");
      assert_eq!(value["selection"], serde_json::json!([1, 2]));
      assert_eq!(value["editing"], false);
      assert_eq!(value["thread"], false);
      assert_eq!(
         value["reply"],
         serde_json::json!({ "message": "7", "author": "8" })
      );
   }
}
