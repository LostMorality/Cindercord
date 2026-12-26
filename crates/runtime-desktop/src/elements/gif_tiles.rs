//! Which GIF each tile of the GIF picker shows, for pins that go by its link.
//!
//! A tile's element only has its place among the GIFs in its name, so the
//! function that draws one is watched for the GIF it is given with a place.
//! It is hooked while a pin asks for links, and only then.

use std::{
   cell::RefCell,
   collections::HashMap,
   sync::OnceLock,
};

use crate::elements::{
   Call,
   Hook,
   guard,
};

/// What Discord names a tile.
pub const NAME: &[u8] = b"gif-result";
/// Places remembered, past which the picker's next frame starts over.
const MOST: usize = 2048;

static TILE: Hook = hook!("gif tile", draw);
/// The function, and where a GIF's link is.
static FOUND: OnceLock<(usize, usize)> = OnceLock::new();

thread_local! {
   static LINKS: RefCell<HashMap<usize, String>> = RefCell::new(HashMap::new());
}

/// Keeps what [`sync`] hooks, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   let tile = crate::located::GIF_TILE.get(ix);
   match tile.and_then(|tile| Ok((tile, crate::located::GIF_ITEM.get(ix)?.url))) {
      Ok(found) => {
         let _ = FOUND.set(found);
      },
      Err(err) => log::warn!("gif tiles: {err}, no labels by provider"),
   }
}

/// Whether tiles can tell their GIF's link.
pub fn ready() -> bool {
   FOUND.get().is_some()
}

/// Puts the hook in or out, on the UI thread at the flush only.
pub fn sync(wanted: bool) {
   let Some(&(tile, _)) = FOUND.get() else {
      return;
   };
   if let Err(err) = TILE.set(tile, wanted) {
      log::warn!("gif tiles: {err}");
   }
   if !wanted {
      let _ = LINKS.try_with(|links| links.try_borrow_mut().map(|mut links| links.clear()));
   }
}

/// The link of the GIF last drawn at `place`.
pub fn link(place: usize) -> Option<String> {
   LINKS
      .try_with(|links| links.try_borrow().ok()?.get(&place).cloned())
      .ok()
      .flatten()
}

/// `(out, picker, place, &GifItem, ..)`.
///
/// # Safety
/// `call` is Discord's, of the function that draws a tile.
unsafe fn draw(call: Call) -> usize {
   guard("noting a GIF", || {
      let [_, _, place, item, ..] = call.x;
      let Some(&(_, url)) = FOUND.get().filter(|_| item != 0) else {
         return;
      };
      // SAFETY: the `&GifItem` this tile is drawn from, whose `String` link
      // is at the located field.
      let Some(link) = (unsafe { crate::gif_menu::text_at((item + url) as *const u8) }) else {
         return;
      };
      let _ = LINKS.try_with(|links| {
         let mut links = links.try_borrow_mut().ok()?;
         if links.len() >= MOST {
            links.clear();
         }
         links.insert(place, link)
      });
   });
   // SAFETY: the caller's call.
   unsafe { TILE.pass(&call) }
}
