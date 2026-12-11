//! Renames the GIF picker's "Search Klipy" line after the provider a plugin
//! serves GIFs from, for the `gif-search-tenor` and `gif-search-giphy` tweaks
//! ([`phoenix_sigs::locate::gif_search_label`]).
//!
//! The line's own message function is hooked. It runs the original, and
//! when a tweak is held and Discord's translation came back as plain text
//! naming Klipy, it points the message at a copy naming the provider, so the
//! line keeps the user's language like Equicord's `replace("Klipy", ..)`.
//! A translation in any other shape is left alone.

use std::{
   collections::HashMap,
   panic::{
      self,
      AssertUnwindSafe,
   },
   sync::{
      LazyLock,
      Mutex,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicBool,
         AtomicU8,
         Ordering,
      },
   },
};

use phoenix_hook::image::Image;
use phoenix_sigs::locate::gif_search_label;

/// `fn(out: &mut Message) -> out`.
type MessageFn = unsafe extern "C" fn(*mut u8) -> *mut u8;

/// The word Discord's line names.
const KLIPY: &str = "Klipy";
/// Longer translations are not a search box's placeholder.
const MAX_LINE: usize = 256;
/// Distinct translations kept, a few per language switch.
const MAX_LINES: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Label {
   Tenor,
   Giphy,
}

impl Label {
   const fn name(self) -> &'static str {
      match self {
         Self::Tenor => "Tenor",
         Self::Giphy => "Giphy",
      }
   }

   const fn code(self) -> u8 {
      match self {
         Self::Tenor => 1,
         Self::Giphy => 2,
      }
   }

   const fn of(code: u8) -> Option<Self> {
      match code {
         1 => Some(Self::Tenor),
         2 => Some(Self::Giphy),
         _ => None,
      }
   }
}

static ORIGINAL: OnceLock<(MessageFn, u8)> = OnceLock::new();
/// The held label's code, 0 for none.
static LABEL: AtomicU8 = AtomicU8::new(0);
static WARNED: AtomicBool = AtomicBool::new(false);
/// Each renamed line by the translation's address and length and the label,
/// with the translation it was made from: a language switch can free the old
/// text and hand its address to a different line of the same length. The
/// renamed copies are leaked so the `&'static str` the message holds stays
/// valid.
static LINES: LazyLock<Mutex<Lines>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// The translation's address, length and the label's code, to the
/// translation and its renamed copy.
type Lines = HashMap<(usize, usize, u8), (Box<str>, &'static str)>;

pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   if !crate::X86_CODE {
      return;
   }
   let found = match crate::located::get("gif_search_label::gif_search_label", || {
      gif_search_label::gif_search_label(ix)
   }) {
      Ok(found) => found,
      Err(err) => return log::warn!("gif search label: {err}"),
   };
   // SAFETY: runs before Discord's threads, and the detour has the message
   // function's one-argument sret ABI.
   let hooked = unsafe {
      crate::hook::<MessageFn>(
         image,
         found.message,
         message as *const () as usize,
         "gif search label",
      )
   };
   if let Some(original) = hooked {
      let _ = ORIGINAL.set((original, found.plain));
      log::info!(
         "gif search label: hooked {:#x}, plain tag {:#x}",
         found.message,
         found.plain
      );
   }
}

pub fn ready() -> bool {
   ORIGINAL.get().is_some()
}

/// Names `label` in the line, or Klipy again for `None`.
pub fn set(label: Option<Label>) {
   let code = label.map_or(0, Label::code);
   if LABEL.swap(code, Ordering::AcqRel) != code {
      crate::accessories::invalidate_discord_windows();
   }
}

unsafe extern "C" fn message(out: *mut u8) -> *mut u8 {
   let &(original, plain) = ORIGINAL.wait();
   // SAFETY: the trampoline runs the original with Discord's return slot.
   let returned = unsafe { original(out) };
   if let Some(label) = Label::of(LABEL.load(Ordering::Acquire))
      && !out.is_null()
   {
      let _ = panic::catch_unwind(AssertUnwindSafe(|| rename(out, plain, label)));
   }
   returned
}

/// Points the plain message in `out` at its text with Klipy replaced.
fn rename(out: *mut u8, plain: u8, label: Label) {
   // SAFETY: the original filled `out` with a message, its tag byte first.
   let tag = unsafe { out.read() };
   if tag != plain {
      if !WARNED.swap(true, Ordering::Relaxed) {
         log::info!("gif search label: the translation is a formatted message, left as is");
      }
      return;
   }
   // SAFETY: a plain message keeps a `&'static str` at `+8`, its pointer
   // then its length.
   let (ptr, len) = unsafe {
      (
         out.add(8).cast::<*const u8>().read_unaligned(),
         out.add(16).cast::<usize>().read_unaligned(),
      )
   };
   if ptr.is_null() || len == 0 || len > MAX_LINE {
      return;
   }
   // SAFETY: the plain message's text is `len` bytes the lookup just handed
   // back, alive for as long as the message.
   let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
   let key = (ptr as usize, len, label.code());
   let mut lines = LINES.lock().unwrap_or_else(PoisonError::into_inner);
   let renamed = match lines.get(&key) {
      Some((source, line)) if source.as_bytes() == bytes => *line,
      cached => {
         let Ok(text) = std::str::from_utf8(bytes) else {
            return;
         };
         if !text.contains(KLIPY) || cached.is_none() && lines.len() >= MAX_LINES {
            return;
         }
         let line: &'static str = Box::leak(text.replace(KLIPY, label.name()).into_boxed_str());
         lines.insert(key, (text.into(), line));
         line
      },
   };
   drop(lines);
   // SAFETY: the plain message's text slot, now naming a leaked copy that
   // lives as long as the program. The text it held was static, so nothing
   // is dropped.
   unsafe {
      out.add(8)
         .cast::<*const u8>()
         .write_unaligned(renamed.as_ptr());
      out.add(16).cast::<usize>().write_unaligned(renamed.len());
   }
}
