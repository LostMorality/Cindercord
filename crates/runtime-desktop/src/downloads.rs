//! The `menus` surface's `download` filter: a press on the Download button
//! over a message's media goes to the listeners first with the file's link,
//! and one that answers `{"taken":true}` saves it itself.
//!
//! The button only holds a closure, so the link is looked for in what the
//! closure captured, a string there or in something it points at. Without one
//! the press goes on as Discord has it.

use std::{
   ffi::c_void,
   sync::{
      OnceLock,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
};

use phoenix_hook::image::Image;
use phoenix_runtime::Surface;
use phoenix_sigs::locate::downloads::Press;

use crate::os::{
   DesktopOs,
   Os,
};

pub const KIND: &str = "download";

type StartFn = unsafe extern "C" fn(*const u8, *mut c_void, *mut c_void, *mut c_void) -> usize;

static ORIGINAL: OnceLock<StartFn> = OnceLock::new();
static FOUND: OnceLock<Press> = OnceLock::new();
static LOGGED: AtomicBool = AtomicBool::new(false);

/// What a closure of the button captures at most.
const MOST: usize = 0x400;
/// How much of what a captured pointer leads to is looked through.
const BEHIND: usize = 0x200;
/// The words before the text of an `Arc<str>`.
const COUNTS: usize = 0x10;
const LONGEST: usize = 4096;

/// `len` bytes at `from`, `None` where not all of them can be read.
fn copy(from: usize, len: usize) -> Option<Vec<u8>> {
   Os::read_memory(from, len).filter(|bytes| bytes.len() == len)
}

fn words(bytes: &[u8]) -> Vec<usize> {
   bytes
      .as_chunks()
      .0
      .iter()
      .map(|&word| usize::from_ne_bytes(word))
      .collect()
}

fn pointer(word: usize) -> bool {
   (0x1_0000..0x7FFF_FFFF_0000).contains(&word)
}

/// A web link in `bytes`, as the text of a string.
fn link(bytes: Vec<u8>) -> Option<String> {
   String::from_utf8(bytes)
      .ok()
      .filter(|text| text.starts_with("https://") && !text.contains(char::is_whitespace))
}

/// The web links among the strings `words` holds: a pointer and, next to it,
/// how long the text there is.
fn links(words: &[usize], copy: impl Fn(usize, usize) -> Option<Vec<u8>>) -> Vec<String> {
   words
      .windows(2)
      .filter(|pair| pointer(pair[0]) && (12..=LONGEST).contains(&pair[1]))
      .filter_map(|pair| {
         [0, COUNTS]
            .into_iter()
            .find_map(|skip| link(copy(pair[0] + skip, pair[1])?))
      })
      .collect()
}

/// The one file `links` are about, `None` when they are about several. An
/// attachment's counts before any other, the file's own link before the one its
/// preview is drawn from.
fn one(links: &[String]) -> Option<String> {
   let attached = |link: &&String| link.contains("/attachments/");
   let of = links.iter().filter(attached).collect::<Vec<_>>();
   if of.is_empty() {
      return links.first().cloned();
   }
   let path = |link: &str| {
      let (_, path) = link.split_once("/attachments/")?;
      path.split(['?', '#']).next().map(str::to_owned)
   };
   let first = path(of[0]);
   if of.iter().any(|link| path(link) != first) {
      return None;
   }
   of.iter()
      .find(|link| link.starts_with("https://cdn.discordapp.com/"))
      .or_else(|| of.first())
      .map(|link| (*link).clone())
}

/// The link of the file a closure with these captured words is about, in them
/// or else behind the first pointer among them that leads to one.
fn file(captured: &[usize], copy: impl Fn(usize, usize) -> Option<Vec<u8>> + Copy) -> Option<String> {
   let own = links(captured, copy);
   if !own.is_empty() {
      return one(&own);
   }
   captured
      .iter()
      .filter(|&&word| pointer(word) && word.is_multiple_of(8))
      .find_map(|&word| {
         Some(links(&words(&copy(word, BEHIND)?), copy)).filter(|links| !links.is_empty())
      })
      .and_then(|links| one(&links))
}

/// Hooks this build's button, from [`crate::prepare`].
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let press = match crate::located::get("downloads::press", || {
      phoenix_sigs::locate::downloads::press(ix)
   }) {
      Ok(press) => press,
      Err(err) => {
         log::warn!("downloads: {err}, plugins do not hear of a press on Download");
         return;
      },
   };
   let _ = FOUND.set(press);
   // SAFETY: runs from `prepare` before Discord's threads draw a button; the
   // locator found it as `fn(&button, _, _, &mut App)`, whose answer the
   // detour hands on.
   let original = unsafe {
      crate::hook::<StartFn>(
         image,
         press.start,
         start as *const () as usize,
         "downloads: press hook failed",
      )
   };
   if let Some(original) = original {
      let _ = ORIGINAL.set(original);
   }
}

pub fn ready() -> bool {
   ORIGINAL.get().is_some()
}

/// The link of the file the button `this` downloads.
fn pressed(this: usize) -> Option<String> {
   let press = FOUND.get()?;
   let closure = words(&copy(this + press.closure, 16)?);
   let [data, vtable] = closure[..] else {
      return None;
   };
   // The destructor, the size and the alignment lead a vtable.
   let shape = words(&copy(vtable, 24)?);
   let (size, align) = (shape[1], shape[2]);
   if size == 0 || size > MOST || !align.is_power_of_two() || align > 64 {
      return None;
   }
   // An `Rc`'s value comes after its two counts.
   let value = data + COUNTS.next_multiple_of(align);
   file(&words(&copy(value, size)?), copy)
}

/// Whether a plugin takes the download of `url`.
fn taken(url: &str) -> bool {
   #[derive(serde::Deserialize)]
   struct Answer {
      #[serde(default)]
      taken: bool,
   }
   let payload = serde_json::json!({ "url": url }).to_string();
   crate::surfaces::of(Surface::Menus, KIND)
      .iter()
      .filter_map(|listener| crate::surfaces::fire_filter(listener, &payload))
      .filter_map(|answer| serde_json::from_str::<Answer>(&answer).ok())
      .any(|answer| answer.taken)
}

unsafe extern "C" fn start(
   this: *const u8,
   second: *mut c_void,
   third: *mut c_void,
   app: *mut c_void,
) -> usize {
   let took = std::panic::catch_unwind(|| {
      if !crate::surfaces::any(Surface::Menus, KIND) {
         return false;
      }
      let url = pressed(this.expose_provenance());
      if !LOGGED.swap(true, Ordering::Relaxed) {
         log::info!("downloads: first press, link found: {}", url.is_some());
      }
      url.is_some_and(|url| taken(&url))
   })
   .unwrap_or(false);
   if took {
      return 0;
   }
   ORIGINAL.get().map_or(0, |original| {
      // SAFETY: the arguments Discord gave.
      unsafe { original(this, second, third, app) }
   })
}

#[cfg(test)]
mod tests {
   use super::*;

   const FILE: &str = "https://cdn.discordapp.com/attachments/1/2/a.zip?ex=1";
   const PAGE: &str = "https://example.com/page";

   fn string(text: &str) -> [usize; 2] {
      [text.as_ptr().expose_provenance(), text.len()]
   }

   #[test]
   fn finds_the_link_among_what_was_captured() {
      let [page, page_len] = string(PAGE);
      let [at, len] = string(FILE);
      let captured = [7, page, page_len, 0, at, len, usize::MAX];
      assert_eq!(file(&captured, copy).as_deref(), Some(FILE));
      assert_eq!(file(&captured[..3], copy).as_deref(), Some(PAGE));
      assert_eq!(file(&[7, 0, 3], copy), None);
   }

   #[test]
   fn takes_no_link_when_there_are_several_files() {
      const PREVIEW: &str = "https://media.discordapp.net/attachments/1/2/a.zip?width=9";
      const OTHER: &str = "https://cdn.discordapp.com/attachments/1/3/b.zip";
      let captured = [string(PREVIEW), string(FILE)].concat();
      assert_eq!(file(&captured, copy).as_deref(), Some(FILE));
      let captured = [string(FILE), string(OTHER)].concat();
      assert_eq!(file(&captured, copy), None);
   }

   #[test]
   fn finds_the_link_behind_a_pointer() {
      let mut behind = vec![0_usize; BEHIND / 8];
      behind[3..5].copy_from_slice(&string(FILE));
      let captured = [behind.as_ptr().expose_provenance()];
      assert_eq!(file(&captured, copy).as_deref(), Some(FILE));
   }

   #[test]
   fn reads_nothing_where_nothing_is() {
      assert_eq!(copy(0x1_0000, 8), None);
   }
}
