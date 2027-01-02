//! Xbox and Epic Games accounts on a profile open their page, for the
//! `connection-links` tweak.
//!
//! Discord builds an account's link from its service, and has none for these
//! two. They go to its builder as a website instead, whose link is `https://`,
//! the id as it is and a slash, so the text it answers is Discord's own and
//! only loses the slash.

use std::sync::{
   OnceLock,
   atomic::{
      AtomicUsize,
      Ordering,
   },
};

use phoenix_hook::image::Image;
use phoenix_sigs::locate::connection_links::{
   ID,
   KIND,
   NAME,
   connection_links,
};

/// `(out: *mut Option<String>, &account)`.
type LinkFn = unsafe extern "C" fn(*mut u8, *const usize) -> *mut u8;

/// Words of an account up to the end of its name.
const WORDS: usize = NAME / size_of::<usize>() + 3;
const WEBSITE: &str = "domain";

static LINK: OnceLock<LinkFn> = OnceLock::new();
/// Plugins that want the links.
static HOLDERS: AtomicUsize = AtomicUsize::new(0);

pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = match crate::located::get("connection_links", || connection_links(ix)) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("connection links: {err}, Xbox and Epic Games accounts stay plain");
         return;
      },
   };
   // SAFETY: runs from `prepare` before Discord's threads, and `link` takes
   // the builder's return slot and account.
   if let Some(orig) = unsafe {
      crate::hook_sret::<LinkFn>(
         image,
         found.func,
         link as *const () as usize,
         "connection links: hook failed",
      )
   } {
      let _ = LINK.set(orig);
      log::info!("connection links: hooked the builder @ {:#x}", found.func);
   }
}

pub fn acquire() -> bool {
   if LINK.get().is_none() {
      return false;
   }
   HOLDERS.fetch_add(1, Ordering::Relaxed);
   true
}

pub fn release() {
   HOLDERS.fetch_sub(1, Ordering::Relaxed);
}

unsafe extern "C" fn link(out: *mut u8, account: *const usize) -> *mut u8 {
   let orig = *LINK.get().expect("the detour only runs once LINK is set");
   if HOLDERS.load(Ordering::Relaxed) > 0 && !account.is_null() {
      // SAFETY: the builder's live account, with its texts where the locator
      // saw them read.
      let page = unsafe {
         page(
            text(account, KIND).unwrap_or_default(),
            text(account, ID).unwrap_or_default(),
            text(account, NAME).unwrap_or_default(),
         )
      };
      if let Some(page) = page {
         let website = website(&page);
         // SAFETY: the builder only reads the three texts of the account it
         // is lent, all alive until it returns with a text of its own in
         // `out`, which is the caller's to read from here on.
         return unsafe {
            let returned = orig(out, website.as_ptr());
            unslash(out.cast(), &page);
            returned
         };
      }
   }
   // SAFETY: the call's own arguments.
   unsafe { orig(out, account) }
}

/// Takes the slash off the link of a website at `page` in `out`.
///
/// # Safety
///
/// `out` holds an `Option<String>`, laid out as an account's texts are.
unsafe fn unslash(out: *mut usize, page: &str) {
   // SAFETY: the caller's option, whose text is only read once its capacity
   // says it has one, and stays the owner of what it had.
   unsafe {
      if out.read().cast_signed() <= 0 {
         return;
      }
      let ends = text(out.cast_const(), 0)
         .and_then(|link| link.strip_prefix("https://")?.strip_suffix('/'))
         .is_some_and(|link| link == page);
      if ends {
         let len = out.add(2);
         len.write(len.read() - 1);
      }
   }
}

/// An account of a website at `page`, which only borrows its texts.
fn website(page: &str) -> [usize; WORDS] {
   let mut words = [0; WORDS];
   for (at, text) in [(KIND, WEBSITE), (ID, page), (NAME, page)] {
      let at = at / size_of::<usize>();
      words[at] = text.len();
      words[at + 1] = text.as_ptr().addr();
      words[at + 2] = text.len();
   }
   words
}

/// The text of the `String` at `at` in `account`, `None` where there is none.
///
/// # Safety
///
/// `account` is live and has a `String` there, which outlives the text.
unsafe fn text<'a>(account: *const usize, at: usize) -> Option<&'a str> {
   // SAFETY: the caller's `String`, its capacity first.
   let bytes = unsafe {
      let words = account.byte_add(at);
      if !words.is_aligned() {
         return None;
      }
      let (cap, len) = (words.read(), words.add(2).read());
      let start = words.add(1).cast::<*const u8>().read();
      if start.is_null() || len > cap || cap.cast_signed() < 0 {
         return None;
      }
      std::slice::from_raw_parts(start, len)
   };
   std::str::from_utf8(bytes).ok()
}

/// The page of an account Discord has none for, without its `https://`.
fn page(kind: &str, id: &str, name: &str) -> Option<String> {
   match kind {
      "xbox" => Some(format!("www.xbox.com/play/user/{}", escaped(name))),
      "epicgames" => Some(format!("store.epicgames.com/u/{}", escaped(id))),
      _ => None,
   }
}

/// `text` as `encodeURIComponent` writes it.
fn escaped(text: &str) -> String {
   use std::fmt::Write as _;
   let mut out = String::with_capacity(text.len());
   for byte in text.bytes() {
      if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
         out.push(char::from(byte));
      } else {
         let _ = write!(out, "%{byte:02X}");
      }
   }
   out
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn only_the_two_get_a_page() {
      assert_eq!(
         page("xbox", "2535", "Major Nelson#1").as_deref(),
         Some("www.xbox.com/play/user/Major%20Nelson%231")
      );
      assert_eq!(
         page("epicgames", "ab/12", "x").as_deref(),
         Some("store.epicgames.com/u/ab%2F12")
      );
      assert_eq!(page("steam", "1", "x"), None);
   }

   #[test]
   fn a_website_reads_back() {
      let page = "store.epicgames.com/u/1".to_owned();
      let words = website(&page);
      let account = words.as_ptr();
      // SAFETY: `words` borrows texts alive here.
      let read = |at| unsafe { text(account, at) };
      assert_eq!(read(KIND), Some("domain"));
      assert_eq!(read(ID), Some(page.as_str()));
      assert_eq!(read(NAME), Some(page.as_str()));
   }

   #[test]
   fn a_text_longer_than_its_room_is_none() {
      let words = |cap: usize, len: usize| [cap, "text".as_ptr().addr(), len];
      // SAFETY: the words borrow a static text of four bytes.
      let read = |words: [usize; 3]| unsafe { text(words.as_ptr(), 0) };
      assert_eq!(read(words(4, 4)), Some("text"));
      assert_eq!(read(words(0, 0)), Some(""));
      assert_eq!(read(words(1, 4096)), None);
      assert_eq!(read(words(usize::MAX, 4)), None);
   }

   #[test]
   fn a_link_loses_only_its_slash() {
      let after = |link: &str, cap: usize| {
         let mut out = [cap, link.as_ptr().addr(), link.len()];
         // SAFETY: `out` borrows `link`, alive here.
         unsafe { unslash(out.as_mut_ptr(), "a.com/u/1") };
         out[2]
      };
      let link = "https://a.com/u/1/";
      assert_eq!(after(link, link.len()), link.len() - 1);
      assert_eq!(after(link, usize::MAX), link.len());
      assert_eq!(after("https://b.com/u/1/", 18), 18);
   }
}
