//! Enter, Escape and pasted links in a page's text box, for the plugins that
//! asked for them. A box is told apart by the focus id its editor had when it
//! was last drawn.

#![cfg_attr(
   not(any(x86_desktop, target_os = "macos")),
   allow(dead_code, reason = "no key-down hook tells of keys there")
)]

use std::{
   ffi::c_void,
   sync::{
      Arc,
      PoisonError,
   },
};

use phoenix_runtime::{
   NodeExtras,
   PageEvent,
};

use super::{
   FIELD_SYM,
   PAGE_FIELDS,
   PageFieldState,
   TextFieldSymbols,
   page_work,
   read_field_text,
};
use crate::composer::draft;

type OnEvent = Arc<dyn Fn(PageEvent) + Send + Sync>;

/// What a text box does with keys, and what it tells of them.
#[derive(Clone)]
pub(super) struct FieldKeys {
   node:   u32,
   enter:  bool,
   escape: bool,
   #[cfg_attr(
      not(all(x86_desktop, windows)),
      allow(dead_code, reason = "only Windows reads the clipboard")
   )]
   links:  bool,
   report: OnEvent,
}

impl FieldKeys {
   /// What `extras` asks of node `node`'s box, `None` for nothing.
   pub(super) fn of(
      extras: &NodeExtras,
      node: u32,
      multiline: bool,
      report: &OnEvent,
   ) -> Option<Self> {
      let enter = extras.submits && !multiline;
      (enter || extras.escapes || extras.masks_links).then(|| {
         Self {
            node,
            enter,
            escape: extras.escapes,
            links: extras.masks_links,
            report: Arc::clone(report),
         }
      })
   }
}

/// Whether the box with the text cursor can be told, which Enter and Escape
/// need.
pub fn ready() -> bool {
   #[cfg(any(x86_desktop, target_os = "macos"))]
   let hooked = crate::gpui_shortcuts::ready();
   #[cfg(not(any(x86_desktop, target_os = "macos")))]
   let hooked = false;
   hooked
      && draft::reads_focus()
      && FIELD_SYM.get().is_some_and(|tf| tf.layout.editor_id.is_some())
}

/// Text picked in a box, and the bytes of the box's text it is at.
#[cfg_attr(
   not(all(x86_desktop, windows)),
   allow(dead_code, reason = "only Windows reads the clipboard")
)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picked {
   pub text: String,
   pub at:   std::ops::Range<usize>,
}

#[cfg_attr(
   not(all(x86_desktop, windows)),
   allow(dead_code, reason = "only Windows reads the clipboard")
)]
impl Picked {
   pub fn of(text: &str, at: std::ops::Range<usize>) -> Option<Self> {
      let picked = text.get(at.clone()).filter(|picked| !picked.is_empty())?;
      Some(Self {
         text: picked.to_owned(),
         at,
      })
   }

   /// Whether `text` still has it where it was picked.
   pub fn is_in(&self, text: &str) -> bool {
      text.get(self.at.clone()) == Some(self.text.as_str())
   }
}

/// Whether a link pasted over picked text can be masked.
pub fn masks_links() -> bool {
   ready() && cfg!(all(x86_desktop, windows)) && crate::composer::input::located()
}

/// Keeps what the box at `state` does with keys and who has its focus, once
/// per frame.
///
/// # Safety
///
/// `state` is a live `FieldState`, null or the lookup's sentinel, and `app`
/// this render's.
pub(super) unsafe fn drawn(
   tf: &TextFieldSymbols,
   id: &str,
   state: *const c_void,
   app: *mut c_void,
   keys: Option<&FieldKeys>,
) {
   let focused = match tf.layout.editor_id {
      Some(at) if keys.is_some() && state as usize > 1 => {
         // SAFETY: the locator found the id of the field's editor at `at`, and
         // the caller lends its live App.
         unsafe { draft::editor_focus(state.cast::<u8>().add(at), app.cast()) }
      },
      _ => 0,
   };
   if let Some(field) = PAGE_FIELDS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .get_mut(id)
   {
      field.keys = keys.cloned();
      field.focused = focused;
   }
}

/// Puts the masked link waiting for the box `id` in place of the text it masks.
///
/// # Safety
///
/// As for [`drawn`], with nothing leasing the field's editor.
#[cfg(all(x86_desktop, windows))]
pub(super) unsafe fn put_link(
   tf: &TextFieldSymbols,
   id: &str,
   state: *const c_void,
   app: *mut c_void,
) {
   let link = PAGE_FIELDS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .get_mut(id)
      .and_then(|field| field.link.take());
   if let (Some((link, picked)), Some(at)) = (link, tf.layout.editor_id)
      && state as usize > 1
   {
      // SAFETY: the field's editor `Entity` is at `at`, and the caller lends
      // its live App with no lease on it.
      unsafe { crate::composer::input::insert_over(state.cast::<u8>().add(at), app, &link, &picked) };
   }
}

/// The box of a page with the focus `focus`, and what it does with keys.
fn focused(
   fields: &mut std::collections::HashMap<String, PageFieldState>,
   focus: u64,
) -> Option<(&mut PageFieldState, FieldKeys)> {
   if focus == 0 {
      return None;
   }
   let field = fields.values_mut().find(|field| field.focused == focus)?;
   let keys = field.keys.clone()?;
   Some((field, keys))
}

/// Offers Enter or, without `enter`, Escape to the box of a page with the text
/// cursor in `window`. Whether one took it.
///
/// # Safety
///
/// `window` and `app` are the live ones a key is being dispatched with, on
/// GPUI's thread.
pub unsafe fn press(window: *const c_void, app: *mut c_void, enter: bool) -> bool {
   // SAFETY: forwarded from the caller.
   let focus = unsafe { draft::window_focus(window) };
   let (keys, entity) = {
      let mut fields = PAGE_FIELDS.lock().unwrap_or_else(PoisonError::into_inner);
      let Some((field, keys)) = focused(&mut fields, focus) else {
         return false;
      };
      (keys, field.entity)
   };
   if !enter {
      if keys.escape {
         page_work(move || (keys.report)(PageEvent::Escaped(keys.node)));
      }
      return keys.escape;
   }
   if !keys.enter {
      return false;
   }
   // SAFETY: the dispatcher's live App, whose map holds the field's entity, and
   // nothing leases it while a key is being dispatched.
   let text = unsafe { read_field_text(app, &entity) };
   let mut fields = PAGE_FIELDS.lock().unwrap_or_else(PoisonError::into_inner);
   let Some((field, _)) = focused(&mut fields, focus) else {
      return false;
   };
   let text = text.unwrap_or_else(|| field.seen.clone());
   // Seen here, the box doesn't report the same text once more after this.
   let new = field.seen != text;
   field.seen.clone_from(&text);
   drop(fields);
   page_work(move || {
      if new {
         (keys.report)(PageEvent::Typed(keys.node, text.clone()));
      }
      (keys.report)(PageEvent::Submitted(keys.node, text));
   });
   true
}

/// The text picked in the box of a page with the focus `focus`, when a link
/// pasted there masks it.
///
/// # Safety
///
/// `app` is the live App on GPUI's thread.
#[cfg(all(x86_desktop, windows))]
pub unsafe fn picked(focus: u64, app: *mut c_void) -> Option<Picked> {
   let entity = {
      let mut fields = PAGE_FIELDS.lock().unwrap_or_else(PoisonError::into_inner);
      let (field, keys) = focused(&mut fields, focus)?;
      keys.links.then_some(field.entity)?
   };
   let at = FIELD_SYM.get()?.layout.editor_id?;
   // SAFETY: the caller's App maps the field's entity, whose editor is at `at`.
   unsafe {
      let state = super::field_ptr(app, &entity);
      if state as usize <= 1 {
         return None;
      }
      draft::editor_picked(state.cast::<u8>().add(at), app.cast())
   }
}

/// Has the link `text` mask `picked` in the box with the focus `focus` when it
/// next draws. Whether `text` is one.
#[cfg(all(x86_desktop, windows))]
pub fn paste(focus: u64, picked: &Picked, text: &str) -> bool {
   let Some(link) = masked(&picked.text, text) else {
      return false;
   };
   let mut fields = PAGE_FIELDS.lock().unwrap_or_else(PoisonError::into_inner);
   let Some((field, _)) = focused(&mut fields, focus) else {
      return false;
   };
   field.link = Some((link, picked.clone()));
   drop(fields);
   super::force_redraw();
   true
}

/// `picked` as a masked link to the web address `text` is, if it is one.
#[cfg_attr(
   not(all(x86_desktop, windows)),
   allow(dead_code, reason = "only Windows reads the clipboard")
)]
fn masked(picked: &str, text: &str) -> Option<String> {
   let text = text.trim();
   (!picked.is_empty() && is_address(text)).then(|| format!("[{picked}]({text})"))
}

/// Whether `text` is an address as a browser's `new URL` takes one.
fn is_address(text: &str) -> bool {
   let Some((scheme, rest)) = text.split_once(':') else {
      return false;
   };
   let known = ["http", "https", "ws", "wss", "ftp"]
      .iter()
      .any(|known| scheme.eq_ignore_ascii_case(known));
   scheme.starts_with(|letter: char| letter.is_ascii_alphabetic())
      && scheme
         .chars()
         .all(|letter| letter.is_ascii_alphanumeric() || "+-.".contains(letter))
      && (!known
         || rest
            .trim_start_matches(['/', '\\'])
            .split(['/', '\\', '?', '#'])
            .next()
            .is_some_and(|host| {
               !host.is_empty() && !host.contains(|letter: char| letter.is_whitespace() || "<>^|".contains(letter))
            }))
}

#[cfg(test)]
mod tests {
   use std::sync::Arc;

   use phoenix_runtime::NodeExtras;

   use super::{
      FieldKeys,
      OnEvent,
      Picked,
      masked,
   };

   #[test]
   fn picked_text_is_known_while_it_stays_where_it_was() {
      let picked = Picked::of("go here now", 3..7).unwrap();
      assert_eq!(picked.text, "here");
      assert!(picked.is_in("go here"));
      assert!(!picked.is_in("so go here now") && !picked.is_in("go"));
      assert_eq!(Picked::of("go here", 3..3), None);
      assert_eq!(Picked::of("go here", 3..99), None);
   }

   #[test]
   fn a_link_masks_the_picked_text() {
      assert_eq!(
         masked("here", " https://example.com/a?b \n").as_deref(),
         Some("[here](https://example.com/a?b)")
      );
      assert_eq!(masked("me", "mailto:a@b.c").as_deref(), Some("[me](mailto:a@b.c)"));
      for text in ["", "words", "https://", "https://a b", "1a:b", "see https://example.com"] {
         assert_eq!(masked("here", text), None, "{text}");
      }
      assert_eq!(masked("", "https://example.com"), None);
   }

   #[test]
   fn a_box_only_takes_the_keys_it_asked_for() {
      let report: OnEvent = Arc::new(|_| {});
      let of = |extras: &NodeExtras, multiline| FieldKeys::of(extras, 1, multiline, &report);
      assert!(of(&NodeExtras::NONE, false).is_none());
      let submits = NodeExtras {
         submits: true,
         ..NodeExtras::NONE
      };
      assert!(of(&submits, false).is_some_and(|keys| keys.enter && !keys.escape && !keys.links));
      // Enter is a new line there.
      assert!(of(&submits, true).is_none());
   }
}
