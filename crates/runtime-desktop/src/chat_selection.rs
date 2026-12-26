//! The text selected in the open chat, asked of Discord itself
//! ([`phoenix_sigs::locate::selectable::chat_selection`]) on its own thread.

use std::{
   ffi::c_void,
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
      mpsc,
   },
   time::Duration,
};

use phoenix_runtime::SurfaceError;

/// `selected(out: *mut Option<ClipboardItem>, workspace, app) -> out`.
type SelectedFn = unsafe extern "C" fn(*mut [usize; 3], *mut c_void, *mut c_void) -> *mut [usize; 3];

static SELECTED: OnceLock<SelectedFn> = OnceLock::new();
/// What was selected when the left button last went down.
static HELD: Mutex<Held> = Mutex::new(Held {
   text:   None,
   picked: false,
});

/// Discord drops the selection on any press, one on a menu row too, which a
/// web page keeps.
struct Held {
   text:   Option<String>,
   /// Whether that press picked a plugin's menu row.
   picked: bool,
}

impl Held {
   /// What to answer when `now` is what is selected.
   fn or(&self, now: Option<String>) -> Option<String> {
      now.or_else(|| self.text.clone().filter(|_| self.picked))
   }
}

pub fn install(ix: &crate::located::LazyIndex<'_>) {
   match crate::located::CHAT_SELECTION.get(ix) {
      Ok(found) => {
         // SAFETY: the locator matched the function's shape on this build.
         let _ = SELECTED.set(unsafe { std::mem::transmute::<usize, SelectedFn>(found) });
      },
      Err(err) => log::warn!("chat selection: {err}, plugins see no selected text"),
   }
}

/// Keeps what is selected as the left button goes down, before Discord knows.
///
/// # Safety
/// `app` is the live App of the input being dispatched on the UI thread, which
/// leases no entity.
#[cfg(any(windows, target_os = "linux"))]
pub unsafe fn pressed(app: *mut c_void) {
   let Some(selected) = SELECTED.get().filter(|_| crate::modal::leases()) else {
      return;
   };
   // SAFETY: the caller's App.
   let text = unsafe { ask(*selected, app) };
   *HELD.lock().unwrap_or_else(PoisonError::into_inner) = Held {
      text,
      picked: false,
   };
}

/// The last press picked a plugin's menu row.
pub fn picked() {
   HELD
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .picked = true;
}

/// Asks Discord what is selected.
///
/// # Safety
/// `app` is the live App inside an update on the UI thread, with no lease on
/// the workspace.
unsafe fn ask(selected: SelectedFn, app: *mut c_void) -> Option<String> {
   let mut text = None;
   // SAFETY: the caller's App, and the workspace is leased to the closure.
   unsafe {
      crate::modal::with_workspace(app, &mut |workspace, _| {
         let mut out = [usize::MAX, 0, 0];
         selected(&raw mut out, workspace, app);
         text = taken(out);
      });
   }
   text
}

/// What is selected, or an error where it can't be asked: on builds without
/// the function, and on Discord's own thread, which the answer needs.
pub fn text() -> Result<Option<String>, SurfaceError> {
   /// Discord's thread is in no longer an update than this.
   const WAIT: Duration = Duration::from_secs(1);
   let selected = *SELECTED
      .get()
      .filter(|_| crate::modal::leases() && crate::redraw::available())
      .ok_or_else(|| crate::surfaces::unhooked(phoenix_runtime::Surface::Window, "selected-text"))?;
   if crate::composer::input::on_ui_thread() {
      return Err(SurfaceError::Failed);
   }
   let (answer, answered) = mpsc::sync_channel(1);
   let asked = crate::redraw::with_app(Box::new(move |app: *mut c_void| {
      // SAFETY: the task's live App at the top of an update on the UI thread.
      let _ = answer.send(unsafe { ask(selected, app) });
   }));
   if !asked {
      return Err(SurfaceError::Failed);
   }
   let now = answered
      .recv_timeout(WAIT)
      .map_err(|_| SurfaceError::Failed)?;
   Ok(HELD.lock().unwrap_or_else(PoisonError::into_inner).or(now))
}

/// Says once that Discord's selections aren't as expected.
fn unknown() {
   static SAID: std::sync::Once = std::sync::Once::new();
   SAID.call_once(|| {
      log::warn!("chat selection: laid out in a way this build doesn't know, plugins see none");
   });
}

/// Where a `ClipboardEntry` keeps its text's `String`: Windows' has a tag
/// before it, Linux' tells its cases by the text's own first word.
const TEXT: usize = if cfg!(windows) { 8 } else { 0 };
/// After the text, the first word of its metadata, all ones for none.
const METADATA: usize = TEXT + 0x18;
/// After those, the `String` of the same as rich text.
const RICH: usize = TEXT + 0x30;
const ENTRY: usize = TEXT + 0x48;

/// The text of the `Option<ClipboardItem>` Discord made of a selection, a
/// `Vec` of one entry, which all goes back to Discord's allocator. An entry
/// laid out otherwise is left alone.
///
/// # Safety
///
/// `out` is one Discord just gave out, taken once.
unsafe fn taken([cap, entries, len]: [usize; 3]) -> Option<String> {
   /// No allocation is larger, so what is stands for none.
   const LARGEST: usize = isize::MAX.unsigned_abs();
   /// Room for a hundred long messages.
   const MOST: usize = 1 << 20;
   let entry = std::ptr::with_exposed_provenance_mut::<u8>(entries);
   if cap == 0 || cap > LARGEST / ENTRY || len != 1 || entry.is_null() || !entries.is_multiple_of(8)
   {
      if cap != usize::MAX && len != 0 {
         unknown();
      }
      return None;
   }
   // SAFETY: the one entry, whose words before its rich text any case has.
   let word = |at: usize| unsafe { entry.add(at).cast::<usize>().read_unaligned() };
   if TEXT != 0 && word(0) != 0 || word(METADATA) != usize::MAX {
      unknown();
      return None;
   }
   let [text, rich] = [TEXT, RICH].map(|at| [word(at), word(at + 8), word(at + 16)]);
   if [text, rich]
      .iter()
      .any(|&[cap, data, len]| cap > LARGEST || len > cap || data == 0)
   {
      unknown();
      return None;
   }
   let [_, data, len] = text;
   let found = (len <= MOST)
      // SAFETY: a `String` of `len` bytes, live until it is freed below.
      .then(|| unsafe { std::slice::from_raw_parts(std::ptr::with_exposed_provenance(data), len) })
      .and_then(|bytes| std::str::from_utf8(bytes).ok())
      .filter(|text| !text.is_empty())
      .map(ToOwned::to_owned);
   if let (_, Some(dealloc)) = crate::discord::host_allocator() {
      for [cap, data, _] in [text, rich] {
         if cap != 0 {
            // SAFETY: the string's own allocation, of `cap` bytes.
            unsafe { dealloc(std::ptr::with_exposed_provenance_mut(data), cap, 1) };
         }
      }
      // SAFETY: the `Vec`'s own allocation, of `cap` entries.
      unsafe { dealloc(entry, cap * ENTRY, 8) };
   }
   found
}

#[test]
fn a_row_press_keeps_the_selection() {
   let mut held = Held {
      text:   Some("before".to_owned()),
      picked: false,
   };
   assert_eq!(held.or(None), None);
   held.picked = true;
   assert_eq!(held.or(None).as_deref(), Some("before"));
   assert_eq!(held.or(Some("now".to_owned())).as_deref(), Some("now"));
}

#[test]
fn an_entry_gives_its_text() {
   let entry = |text: &str, metadata: usize| {
      let mut words = [0_usize; ENTRY / 8];
      for at in [TEXT, RICH] {
         words[at / 8..][..3].copy_from_slice(&[
            text.len(),
            text.as_ptr().expose_provenance(),
            text.len(),
         ]);
      }
      words[METADATA / 8] = metadata;
      words
   };
   let read = |words: &[usize; ENTRY / 8], len| {
      // SAFETY: a whole entry, and no host allocator in a test to free it.
      unsafe { taken([1, words.as_ptr().expose_provenance(), len]) }
   };
   let plain = entry("Windows 11", usize::MAX);
   assert_eq!(read(&plain, 1).as_deref(), Some("Windows 11"));
   assert_eq!(read(&plain, 2), None);
   assert_eq!(read(&entry("", usize::MAX), 1), None);
   assert_eq!(read(&entry("a", 3), 1), None);
}

#[test]
fn nothing_selected_owns_nothing() {
   // SAFETY: none owns an allocation.
   unsafe {
      assert_eq!(taken([usize::MAX, 0, 0]), None);
      assert_eq!(taken([1 << 63, 0, 0]), None);
      assert_eq!(taken([0, 8, 0]), None);
   }
}
