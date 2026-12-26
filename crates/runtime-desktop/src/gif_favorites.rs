//! A new GIF picker starts in its favorites, for the `gif-picker-favorites`
//! tweak ([`phoenix_sigs::locate::gif_picker::new_gif_picker`]).
//!
//! The picker loads its favorites as it is made, so its mode is all there is
//! to change, to what a click on the Favorites tile leaves. Its back button
//! goes to the categories from there as usual. A picker opened with a search
//! in it keeps the search.

use std::sync::{
   OnceLock,
   atomic::{
      AtomicUsize,
      Ordering,
   },
};

use phoenix_hook::image::Image;
use phoenix_sigs::locate::gif_picker::{
   self,
   FAVORITES,
};

type NewFn = unsafe extern "C" fn(*mut u8, usize, usize, usize, usize, usize) -> *mut u8;

/// The mode of a picker showing its categories.
const CATEGORIES: u8 = 0;
/// What the byte after the mode says of results a tile opened.
const BY_TILE: u8 = 1;

struct Picker {
   new:  NewFn,
   mode: usize,
}

static PICKER: OnceLock<Picker> = OnceLock::new();
/// Plugins that want the favorites first.
static HOLDERS: AtomicUsize = AtomicUsize::new(0);

/// Hooks this build's picker, from [`crate::prepare`], before
/// [`crate::gif_picker`] hooks the handlers its locator reads.
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = match crate::located::get("gif_picker::new_gif_picker", || {
      gif_picker::new_gif_picker(ix)
   }) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("gif favorites: {err}, the picker opens on its categories");
         return;
      },
   };
   // SAFETY: runs from `prepare` before Discord's threads, and `new` hands on
   // as many arguments as the constructor takes at most.
   if let Some(orig) = unsafe {
      crate::hook_sret::<NewFn>(
         image,
         found.new,
         new as *const () as usize,
         "gif favorites: constructor hook failed",
      )
   } {
      let _ = PICKER.set(Picker {
         new:  orig,
         mode: found.mode,
      });
      log::info!("gif favorites: hooked the picker @ {:#x}", found.new);
   }
}

pub fn acquire() -> bool {
   if PICKER.get().is_none() {
      return false;
   }
   HOLDERS.fetch_add(1, Ordering::Relaxed);
   true
}

pub fn release() {
   HOLDERS.fetch_sub(1, Ordering::Relaxed);
}

unsafe extern "C" fn new(
   out: *mut u8,
   one: usize,
   two: usize,
   three: usize,
   four: usize,
   five: usize,
) -> *mut u8 {
   let picker = PICKER
      .get()
      .expect("the detour only runs once PICKER is set");
   // SAFETY: the call's own arguments.
   let returned = unsafe { (picker.new)(out, one, two, three, four, five) };
   // A picker opened again by a new provider stays on the page it had.
   if HOLDERS.load(Ordering::Relaxed) > 0 && !crate::gif_picker::reopening() {
      // SAFETY: `out` holds the picker just made, which nothing draws yet, and
      // the mode's two bytes are inside it.
      start_in_favorites(unsafe { &mut *out.add(picker.mode).cast::<[u8; 2]>() });
   }
   returned
}

/// Turns the mode of a picker on its categories to its favorites.
const fn start_in_favorites(mode: &mut [u8; 2]) {
   if mode[0] == CATEGORIES {
      *mode = [FAVORITES, BY_TILE];
   }
}

#[cfg(test)]
mod tests {
   use super::start_in_favorites;

   #[test]
   fn only_the_categories_turn_to_favorites() {
      let mut fresh = [0, 0];
      start_in_favorites(&mut fresh);
      assert_eq!(fresh, [4, 1]);
      let mut searching = [1, 2];
      start_in_favorites(&mut searching);
      assert_eq!(searching, [1, 2]);
   }
}
