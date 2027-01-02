//! Intercepts GPUI's translated key-down events for plugin shortcuts.

#[cfg(all(windows, x86_desktop))]
use std::cell::Cell;
use std::{
   ffi::c_void,
   mem,
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
   },
};

use phoenix_hook::image::Image;
use phoenix_sigs::locate::gpui::KeyDown;

use crate::shortcuts::{self, Modifiers};

pub type Dispatch = unsafe fn(*mut c_void, *mut u8, *mut c_void) -> (bool, bool);
type DropEvent = unsafe fn(*mut u8);

static ORIGINAL: OnceLock<Dispatch> = OnceLock::new();
static DROP_EVENT: OnceLock<DropEvent> = OnceLock::new();
static KEY_DOWN: OnceLock<KeyDown> = OnceLock::new();
static AFTER: Mutex<&[&[u8; 1]]> = Mutex::new(&[]);

pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = match crate::located::KEYSTROKE_DISPATCH.get(ix) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("gpui shortcuts: {err}");
         return;
      },
   };
   let _ = KEY_DOWN.set(found.key_down);
   // SAFETY: the locator checked the dispatcher and its matching event destructor.
   let _ = DROP_EVENT.set(unsafe { std::mem::transmute::<usize, DropEvent>(found.drop_event) });
   // SAFETY: installed before Discord runs, with its own dispatcher ABI.
   if let Some(original) = unsafe {
      crate::hook::<Dispatch>(
         image,
         found.dispatch,
         detour as *const () as usize,
         "GPUI shortcuts",
      )
   } {
      let _ = ORIGINAL.set(original);
      log::info!("gpui shortcuts: installed translated dispatch");
   }
}

pub fn ready() -> bool {
   ORIGINAL.get().is_some()
}

/// The dispatcher's original, which takes an owned `PlatformInput`.
pub fn original() -> Option<Dispatch> {
   ORIGINAL.get().copied()
}

/// Presses Discord's shortcut for `key` (one ASCII character) with Ctrl, or
/// Command on macOS, as if typed into `window`: what its keymap binds to it
/// runs. Returns whether GPUI took the key-down.
///
/// # Safety
///
/// `window` and `app` are the live `&mut Window` and `&mut App` of a GPUI
/// listener running on the UI thread.
pub unsafe fn press(window: *mut c_void, app: *mut c_void, key: &'static [u8; 1]) -> bool {
   // SAFETY: the caller provides the dispatcher's live window and app.
   unsafe { press_modified(window, app, key, false) }
}

unsafe fn press_modified(
   window: *mut c_void,
   app: *mut c_void,
   key: &'static [u8; 1],
   shift: bool,
) -> bool {
   /// `Option<String>::None`: a capacity past `isize::MAX`.
   const NONE: usize = 1 << 63;
   let (Some(&original), Some(layout)) = (ORIGINAL.get(), KEY_DOWN.get()) else {
      return false;
   };
   let mut event = [0u8; 0x100];
   let mut put = |at: usize, word: usize| {
      event[at..at + 8].copy_from_slice(&word.to_ne_bytes());
   };
   put(0, layout.tag as usize);
   // Capacity 0: dropping the event frees nothing of ours.
   put(layout.key, 0);
   put(layout.key + 8, key.as_ptr().addr());
   put(layout.key + 16, 1);
   put(layout.key_char, NONE);
   event[layout.shift] = u8::from(shift);
   event[if cfg!(target_os = "macos") {
      layout.platform
   } else {
      layout.control
   }] = 1;
   // SAFETY: a key-down laid out as the locator verified, which the
   // dispatcher takes and drops; the caller vouches for `window` and `app`.
   let (_, handled) = unsafe { original(window, event.as_mut_ptr(), app) };
   handled
}

#[cfg_attr(not(windows), expect(clippy::missing_const_for_fn, reason = "Windows checks the live keyboard state"))]
fn alt_gr() -> bool {
   #[cfg(windows)]
   {
      phoenix_ui_desktop::alt_gr_down()
   }
   #[cfg(not(windows))]
   false
}

/// Presses `keys` in turn as [`press`] does once the input GPUI is dispatching
/// now returns. A key-down inside a mouse listener redraws a dirty window while
/// GPUI holds that frame's mouse listeners, and the redraw panics.
pub fn press_after_input(keys: &'static [&'static [u8; 1]]) {
   *AFTER.lock().unwrap_or_else(PoisonError::into_inner) = keys;
}

#[cfg(all(windows, x86_desktop))]
thread_local! {
   static PICKER: Cell<Option<(&'static [u8; 1], bool)>> = const { Cell::new(None) };
}

/// Queues the picker on this UI thread, including Shift for upload.
#[cfg(all(windows, x86_desktop))]
#[expect(
   clippy::trivially_copy_pass_by_ref,
   reason = "GPUI stores the static pointer to the key byte"
)]
pub fn picker_after_input(key: &'static [u8; 1], shift: bool) {
   PICKER.set(Some((key, shift)));
}

/// Offers a key-down to the plugin shortcuts. True when one took the key,
/// so Discord must not see it.
///
/// # Safety
/// `ptr`, when not null, points at `len` live bytes.
unsafe fn take_shortcut(ptr: *const u8, len: usize, mods: Modifiers, extra_modifier: bool, held: bool) -> bool {
   if (mods.ctrl || mods.alt) && !extra_modifier && !alt_gr()
      && (1..=32).contains(&len) && !ptr.is_null()
   {
      // SAFETY: the caller's `len` live bytes.
      let key = unsafe { std::slice::from_raw_parts(ptr, len) };
      std::str::from_utf8(key).is_ok_and(|key| shortcuts::take(key, mods, held))
   } else if !mods.ctrl && !mods.alt && !extra_modifier && (1..=32).contains(&len) && !ptr.is_null() {
      // Shortcuts without Ctrl or Alt only watch, so the key goes on to Discord.
      // SAFETY: the caller's `len` live bytes.
      let key = unsafe { std::slice::from_raw_parts(ptr, len) };
      if let Ok(key) = std::str::from_utf8(key) {
         let _ = shortcuts::take(key, mods, held);
      }
      false
   } else {
      false
   }
}

/// Whether a key event's key string is `name`.
///
/// # Safety
///
/// `ptr` is null or points at `len` live bytes.
unsafe fn is_key(ptr: *const u8, len: usize, name: &[u8]) -> bool {
   // SAFETY: the caller's guarantee.
   len == name.len() && !ptr.is_null() && unsafe { std::slice::from_raw_parts(ptr, len) } == name
}

/// Offers a key to the composer's surfaces, and whether one took it.
///
/// # Safety
///
/// `window` is the dispatcher's live window, and `event` a live key-down whose
/// key string is `key`.
#[cfg(x86_desktop)]
unsafe fn composer_key(
   window: *mut c_void,
   event: *mut u8,
   (ptr, len): (*const u8, usize),
   mods: Modifiers,
   meta: bool,
   repeat: bool,
) -> bool {
   if !(1..=32).contains(&len) || ptr.is_null() {
      return false;
   }
   // SAFETY: the key string owns len live bytes until the event is dropped.
   let Ok(key) = std::str::from_utf8(unsafe { std::slice::from_raw_parts(ptr, len) }) else {
      return false;
   };
   // SAFETY: key-down's `Option<String>` key_char, None as a capacity past
   // `isize::MAX`.
   let text = unsafe { key_char(event.add(KEY_DOWN.wait().key_char)) };
   let key = crate::composer::surface::Key {
      key,
      ctrl: mods.ctrl,
      shift: mods.shift,
      alt: mods.alt,
      meta,
      text,
      repeat,
   };
   // SAFETY: the dispatcher's live window on GPUI's thread.
   unsafe { crate::composer::surface::key_down(window, &key) }
}

/// Whether Shift is held and no other modifier.
#[cfg(all(x86_desktop, windows))]
const fn bare_shift(ctrl: bool, alt: u8, shift: u8, extra_modifier: bool) -> bool {
   shift == 1 && !ctrl && alt == 0 && !extra_modifier
}

#[allow(clippy::too_many_lines)]
unsafe fn detour(window: *mut c_void, event: *mut u8, app: *mut c_void) -> (bool, bool) {
   let original = *ORIGINAL.wait();
   let layout = KEY_DOWN.wait();
   #[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
   // SAFETY: the event this call owns, for the host's live window.
   unsafe {
      crate::window_clicks::see(window.addr(), event, app);
   }
   // SAFETY: forwards the host's live window, owned event, and app.
   if let Some(result) =
      unsafe { crate::autoscroll::input(window, event, app, layout.tag, *DROP_EVENT.wait()) }
   {
      return result;
   }
   let mut copy = false;
   #[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
   // SAFETY: the event this call owns.
   let lens = unsafe { crate::elements::lens::input(event) };
   #[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
   if matches!(lens, crate::elements::lens::Input::Drop) {
      // SAFETY: this call takes ownership of the same input the original would
      // drop.
      unsafe { (DROP_EVENT.wait())(event) };
      return (false, true);
   }
   // SAFETY: the locator validated the live PlatformInput tag and key-down fields.
   let key_down = !event.is_null() && unsafe { event.cast::<u32>().read_unaligned() } == layout.tag;
   if key_down {
      // SAFETY: key-down owns the string and five modifier bytes at these offsets.
      let (ptr, len, control, alt, shift, platform, held) = unsafe {
         (
            event
               .add(layout.key + 8)
               .cast::<*const u8>()
               .read_unaligned(),
            event.add(layout.key + 16).cast::<usize>().read_unaligned(),
            event.add(layout.control).read(),
            event.add(layout.alt).read(),
            event.add(layout.shift).read(),
            event.add(layout.platform).read(),
            event.add(layout.held).read(),
         )
      };
      let (ctrl, extra_modifier) = if cfg!(target_os = "macos") {
         (platform == 1, control != 0)
      } else {
         (control == 1, platform != 0)
      };
      let no_others = alt == 0 && shift == 0 && !extra_modifier;
      // SAFETY: the key string owns `len` live bytes until the event is dropped.
      let named = |name: &[u8]| unsafe { is_key(ptr, len, name) };
      let (bare, enter, escape) = (!ctrl && no_others, named(b"enter"), named(b"escape"));
      #[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
      if bare && escape {
         // Close the lens with the viewer, even while the mouse is down.
         crate::elements::lens::let_go();
      }
      copy = ctrl && no_others && named(b"c");
      // SAFETY: the dispatcher's live window and app.
      let boxed = bare
         && (enter || escape)
         && unsafe { crate::modal::field_keys::press(window, app, enter) };
      if boxed || bare
         && ((enter && crate::modal::submit_on_enter(app))
            || (escape && crate::modal::escape_over_windows()))
      {
         // SAFETY: this call takes the input the original would drop.
         unsafe { (DROP_EVENT.wait())(event) };
         return (false, true);
      }
      let mods = Modifiers {
         ctrl,
         shift: shift == 1,
         alt: alt == 1,
      };
      #[cfg(all(x86_desktop, windows))]
      // SAFETY: the dispatcher's live window and app.
      if (ctrl && no_others && named(b"v") || bare_shift(ctrl, alt, shift, extra_modifier) && named(b"insert"))
         && unsafe { crate::composer::surface::paste_link(window, app) }
      {
         // SAFETY: this call takes the input the original would drop.
         unsafe { (DROP_EVENT.wait())(event) };
         return (false, true);
      }
      #[cfg(x86_desktop)]
      // SAFETY: the dispatcher's live window and the key-down this call owns.
      if unsafe { composer_key(window, event, (ptr, len), mods, extra_modifier, held != 0) } {
         // SAFETY: this call takes ownership of the same input the original would drop.
         unsafe { (DROP_EVENT.wait())(event) };
         return (false, true);
      }
      // SAFETY: the dispatcher's live window.
      if enter
         && no_others
         && unsafe { crate::ctrl_enter::swaps(window) }
      {
         let (at, value) = match (bare, cfg!(target_os = "macos")) {
            (true, _) => (layout.shift, 1),
            (false, true) => (layout.platform, 0),
            (false, false) => (layout.control, 0),
         };
         // SAFETY: a modifier byte of the key-down this call owns.
         unsafe { event.add(at).write(value) };
         // SAFETY: forwards the host's live window, owned event, and app.
         return unsafe { original(window, event, app) };
      }
      // SAFETY: the key string owns len live bytes until the event is dropped.
      if unsafe { take_shortcut(ptr, len, mods, extra_modifier, held != 0) } {
         // SAFETY: this call takes ownership of the same input the original would drop.
         unsafe { (DROP_EVENT.wait())(event) };
         return (false, true);
      }
   }
   // A key-down's paste already went through the composer's own filter.
   #[cfg(all(x86_desktop, windows))]
   // SAFETY: the host's live window, which outlives `original` below.
   let pointer = (!key_down).then(|| unsafe { crate::clipboard_paste::Dispatching::enter(window, app) });
   #[cfg(all(windows, x86_desktop))]
   // SAFETY: the event still belongs to this dispatcher until original takes it.
   let selection = unsafe { crate::selection::input(window, event, layout.tag) };
   // SAFETY: forwards the host's live window, owned event, and app unchanged.
   let mut result = unsafe { original(window, event, app) };
   #[cfg(all(x86_desktop, windows))]
   drop(pointer);
   #[cfg(all(windows, x86_desktop))]
   selection.apply();
   #[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
   if let crate::elements::lens::Input::PutBack(at) = lens {
      // SAFETY: the dispatcher's window stays live until it returns.
      unsafe { crate::elements::lens::put_back(window, at) };
   }
   // SAFETY: this dispatcher's app stays live until it returns.
   if copy && !result.1 && unsafe { crate::selectable::copy(app) } {
      result.1 = true;
   }
   // SAFETY: this dispatcher's window and app stay live until it returns.
   unsafe { press_after(window, app) };
   #[cfg(all(windows, x86_desktop))]
   if let Some((key, shift)) = PICKER.take() {
      // SAFETY: the listener returned and both arguments are live.
      unsafe { press_modified(window, app, key, shift) };
   }
   crate::double_click::pane::run_queued(window, app.cast());
   result
}

/// Presses the keys queued for when the dispatcher is done.
///
/// # Safety
///
/// `window` and `app` must be the running dispatcher's.
unsafe fn press_after(window: *mut c_void, app: *mut c_void) {
   let after = mem::take(&mut *AFTER.lock().unwrap_or_else(PoisonError::into_inner));
   for key in after {
      // SAFETY: the caller's contract.
      unsafe { press(window, app, key) };
   }
}

/// The text of the key-down's `Option<String>` at `field`, borrowed for the
/// event's life.
///
/// # Safety
///
/// `field` is the live key-down's `key_char`.
#[cfg(x86_desktop)]
unsafe fn key_char<'a>(field: *const u8) -> Option<&'a str> {
   // SAFETY: the caller's `Option<String>`, three words.
   let (cap, ptr, len) = unsafe {
      (
         field.cast::<usize>().read_unaligned(),
         field.add(8).cast::<*const u8>().read_unaligned(),
         field.add(16).cast::<usize>().read_unaligned(),
      )
   };
   if cap > isize::MAX as usize || ptr.is_null() || len > cap || len > 64 {
      return None;
   }
   // SAFETY: a `String`'s first `len` bytes are initialized.
   std::str::from_utf8(unsafe { std::slice::from_raw_parts(ptr, len) }).ok()
}
