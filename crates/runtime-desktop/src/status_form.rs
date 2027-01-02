//! Plugins' buttons beside Save in Discord's own custom status dialog, for the
//! `composer` surface's `custom-status` listeners. What the dialog holds is read
//! as it is drawn, which it is again on every change, and goes along with a
//! press.

use std::{
   ffi::c_void,
   panic::{
      self,
      AssertUnwindSafe,
   },
   ptr,
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
   },
};

use phoenix_hook::image::Image;
use phoenix_runtime::{
   Surface,
   SurfaceListener,
};
use phoenix_sigs::locate::gpui::custom_status::StatusForm;
use serde_json::{
   Value,
   json,
};

use crate::{
   gpui::{
      self,
      BtnSize,
      BtnVariant,
      RcFnVtbl,
   },
   modal,
   surfaces,
};

pub const KIND: &str = "custom-status";
/// `Option`'s tag for no emoji, and for one with an id.
const NO_EMOJI: u64 = 2;
const WITH_ID: u64 = 1;
/// The longest an emoji's name is, with room to spare.
const MAX_NAME: usize = 256;
/// What an `Arc<str>` keeps before its text.
const COUNTS: usize = 16;
/// The choices of when a status is cleared, in the order of Discord's own.
const CLEAR_AFTER: [Clear; 5] = [
   Clear::Today,
   Clear::After(4 * HOUR),
   Clear::After(HOUR),
   Clear::After(HOUR / 2),
   Clear::Never,
];
const HOUR: u64 = 3_600_000;
const MAX_LABEL: usize = 32;
const MAX_MARGIN: f32 = 64.0;

#[derive(Clone, Copy)]
enum Clear {
   Today,
   After(u64),
   Never,
}

/// A press's payload.
static HOLDS: Mutex<Option<String>> = Mutex::new(None);
static FOUND: OnceLock<StatusForm> = OnceLock::new();
static ORIGINAL: OnceLock<Render> = OnceLock::new();

type Render =
   unsafe extern "C" fn(*mut u8, *mut u8, *mut c_void, *mut c_void) -> *mut u8;

pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = match crate::located::STATUS_FORM.get(ix) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("custom status dialog: {err}, plugins put nothing in it");
         return;
      },
   };
   let _ = FOUND.set(found);
   // SAFETY: runs from `prepare` before Discord's threads, and the locator
   // checked that the render takes a return slot and three pointers.
   if let Some(original) = unsafe {
      crate::hook_sret::<Render>(
         image,
         found.render,
         render as *const () as usize,
         "custom status dialog",
      )
   } {
      let _ = ORIGINAL.set(original);
   }
}

pub fn hooked() -> bool {
   ORIGINAL.get().is_some()
}

/// A listener's button: its text and the room before it, in pixels.
fn button(options: &str) -> Option<(String, f32)> {
   let options = serde_json::from_str::<Value>(options).ok()?;
   let label = options
      .get("label")?
      .as_str()
      .filter(|label| !label.is_empty() && label.chars().count() <= MAX_LABEL)?;
   #[expect(clippy::cast_possible_truncation, reason = "a length in pixels")]
   let margin = options
      .get("margin")
      .and_then(Value::as_f64)
      .map_or(0.0, |margin| margin as f32);
   (0.0..=MAX_MARGIN)
      .contains(&margin)
      .then(|| (label.to_owned(), margin))
}

/// Whether `options` say what the button is.
pub fn valid(options: &str) -> bool {
   button(options).is_some()
}

unsafe extern "C" fn render(
   out: *mut u8,
   form: *mut u8,
   window: *mut c_void,
   cx: *mut c_void,
) -> *mut u8 {
   let listeners = surfaces::of(Surface::Composer, KIND);
   if !listeners.is_empty() {
      let _ = panic::catch_unwind(|| {
         // SAFETY: the render's own live form, which Discord leases to it.
         let holds = unsafe { read(form) };
         *HOLDS.lock().unwrap_or_else(PoisonError::into_inner) = holds;
      });
   }
   // SAFETY: forwards the render's own arguments.
   let out = unsafe { (ORIGINAL.wait())(out, form, window, cx) };
   if !out.is_null() {
      let _ = panic::catch_unwind(AssertUnwindSafe(|| {
         // Each goes first in turn, so the last listener's is drawn first.
         for listener in listeners.iter().rev() {
            // SAFETY: the `Modal` the render just wrote.
            unsafe { add(out, listener) };
         }
      }));
   }
   out
}

/// Puts `listener`'s button before those in the footer of the `Modal` at `out`.
///
/// # Safety
/// `out` holds a live `Modal` no one else touches, on GPUI's thread.
unsafe fn add(out: *mut u8, listener: &SurfaceListener) -> Option<()> {
   let (label, margin) = button(&listener.options)?;
   let id = format!("phoenix-status-{}", listener.id);
   let pressed = gpui::build_raw_button(
      &id,
      &label,
      BtnVariant::Secondary,
      BtnSize::Medium,
      &raw const PRESS,
      listener.id,
   )?;
   let mut around = gpui::raw_div()?;
   gpui::style_div(&mut around, |s| {
      s.length(s.at.margin[3], gpui::zoomed(margin));
      s.float(s.at.flex_shrink, 0.0);
   });
   let around = gpui::push_raw_button(around, pressed);
   // SAFETY: forwarded from the caller.
   unsafe { modal::first_in_footer(out, gpui::div_any(around)?) }
}

static PRESS: RcFnVtbl = RcFnVtbl::for_u64(press as *const c_void);

/// Mana's `Button::on_click`, over a listener's id.
unsafe extern "C" fn press(
   listener: *const u64,
   _event: *const c_void,
   _window: *mut c_void,
   _app: *mut c_void,
) {
   if listener.is_null() {
      return;
   }
   let _ = panic::catch_unwind(|| {
      // SAFETY: the id the button was built over.
      let id = unsafe { listener.read() };
      let holds = HOLDS.lock().unwrap_or_else(PoisonError::into_inner).clone();
      let pressed = surfaces::of(Surface::Composer, KIND)
         .into_iter()
         .find(|listener| listener.id == id);
      if let (Some(pressed), Some(holds)) = (pressed, holds) {
         surfaces::tell_one(pressed, holds);
      }
   });
}

/// What the form at `form` holds, `None` when any of it doesn't read as it
/// should.
///
/// # Safety
/// `form` is a live `StatusForm`, on GPUI's thread.
unsafe fn read(form: *const u8) -> Option<String> {
   let found = FOUND.get()?;
   let app = gpui::known_app();
   if form.is_null() || app.is_null() {
      return None;
   }
   // SAFETY: the located fields of the caller's form, whose text is in a field
   // of its own that nothing leases during a render.
   let (text, emoji, clear) = unsafe {
      (
         modal::field_text_at(app, form.add(found.field).cast())?,
         emoji(form.add(found.emoji).cast()).ok()?,
         form.add(found.clear_after).read(),
      )
   };
   let clear = *CLEAR_AFTER.get(usize::from(clear))?;
   Some(payload(&text, emoji, clear))
}

/// The id and name of an emoji, a Unicode one without an id.
type Emoji = (Option<u64>, String);

/// The emoji at `at`, or none, an error for one that can't be read.
///
/// # Safety
/// `at` is the live form's `Option<{id: Option<u64>, name: Arc<str>}>`.
unsafe fn emoji(at: *const u64) -> Result<Option<Emoji>, ()> {
   // SAFETY: the option's tag, and past it what the tag says is there.
   unsafe {
      let tag = at.read_unaligned();
      if tag == NO_EMOJI {
         return Ok(None);
      }
      if tag > NO_EMOJI {
         return Err(());
      }
      let id = (tag == WITH_ID).then(|| at.add(1).read_unaligned());
      let name = ptr::with_exposed_provenance::<u8>(usize::try_from(at.add(2).read_unaligned()).map_err(drop)?);
      let len = usize::try_from(at.add(3).read_unaligned()).map_err(drop)?;
      if name.is_null() || len > MAX_NAME {
         return Err(());
      }
      let name = std::slice::from_raw_parts(name.add(COUNTS), len);
      Ok(Some((id, std::str::from_utf8(name).map_err(drop)?.to_owned())))
   }
}

fn payload(text: &str, emoji: Option<Emoji>, clear: Clear) -> String {
   json!({
      "text": text,
      "emoji": emoji.map(|(id, name)| json!({ "id": id.map(|id| id.to_string()), "name": name })),
      "clearAfter": match clear {
         Clear::Today => json!("TODAY"),
         Clear::After(ms) => json!(ms),
         Clear::Never => Value::Null,
      },
   })
   .to_string()
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn a_button_needs_a_short_label() {
      assert_eq!(button(r#"{"label":"Keep","margin":20}"#), Some(("Keep".to_owned(), 20.0)));
      assert_eq!(button(r#"{"label":"Keep"}"#), Some(("Keep".to_owned(), 0.0)));
      assert!(!valid(r#"{"label":""}"#));
      assert!(!valid(r#"{"label":"Keep","margin":-4}"#));
      assert!(!valid(r#"{"label":"Keep","margin":900}"#));
      assert!(!valid("null"));
   }

   #[test]
   fn an_emoji_reads_with_and_without_an_id() {
      let mut arc = vec![0u8; COUNTS];
      arc.extend_from_slice(b"blob");
      let name = arc.as_ptr().expose_provenance() as u64;
      let read = |words: [u64; 4]| {
         // SAFETY: words laid out as the form's, over a live allocation.
         unsafe { emoji(words.as_ptr()) }
      };
      assert_eq!(read([2, 0, 0, 0]), Ok(None));
      assert_eq!(read([1, 77, name, 4]), Ok(Some((Some(77), "blob".to_owned()))));
      assert_eq!(read([0, 0, name, 4]), Ok(Some((None, "blob".to_owned()))));
      assert_eq!(read([7, 0, name, 4]), Err(()));
      assert_eq!(read([0, 0, name, 1 << 40]), Err(()));
   }

   #[test]
   fn a_press_tells_what_the_dialog_holds() {
      let payload = |emoji, clear| {
         serde_json::from_str::<Value>(&payload("hi", emoji, clear)).expect("JSON")
      };
      assert_eq!(
         payload(Some((Some(77), "blob".to_owned())), CLEAR_AFTER[1]),
         json!({ "text": "hi", "emoji": { "id": "77", "name": "blob" }, "clearAfter": 14_400_000 })
      );
      assert_eq!(payload(None, CLEAR_AFTER[0])["clearAfter"], "TODAY");
      assert_eq!(payload(None, CLEAR_AFTER[4])["clearAfter"], Value::Null);
   }
}
