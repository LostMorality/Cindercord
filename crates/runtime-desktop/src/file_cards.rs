//! Boxes named `file-card-{message}-{file}` at the foot of the cards of files
//! attached to messages, for [`crate::box_trees`] to fill.
//!
//! A card is a leyline node, so its box is a component of ours, its last
//! child, which draws a `Div` with that name. The card's builder tells which
//! file it is of, and the call that gives the card its last child hands over
//! the node ([`phoenix_sigs::locate::file_card`]). Cards nothing goes in stay
//! as Discord makes them.

use std::{
   cell::Cell,
   ffi::c_void,
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicUsize,
         Ordering,
      },
   },
};

use phoenix_hook::image::Image;

use crate::{
   box_trees,
   component::{
      self,
      Components,
   },
   gpui::{
      self,
      NodeStyleFn,
      RawAnyElement,
      RawDiv,
      RcFnVtbl,
      Style,
      gpui_px,
   },
   modal,
};

/// `(message, &item, &look, &blurb, overlay) -> node`.
type BuildFn = unsafe extern "C" fn(u64, *const u8, usize, usize, usize) -> usize;
/// `(card, child) -> card`.
type ChildFn = unsafe extern "C" fn(usize, usize) -> usize;

static BUILD: OnceLock<BuildFn> = OnceLock::new();
static CHILD: OnceLock<ChildFn> = OnceLock::new();
static FOUND: OnceLock<Found> = OnceLock::new();
/// Where the attachment's id is in the card's item.
static FILE: AtomicUsize = AtomicUsize::new(0);
static BOX_VTBL: RcFnVtbl = component::vtable(draw);
/// The message and file of each card given a box. A box holds its place here.
static CARDS: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());

struct Found {
   components: Components,
   style:      NodeStyleFn,
}

thread_local! {
   /// The message and file of the card being built on this thread, when
   /// something goes in it.
   static CARD: Cell<Option<(u64, u64)>> = const { Cell::new(None) };
}

pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   match hook(image, ix) {
      Ok(at) => log::info!("file cards: hooked @ {at:#x}"),
      Err(err) => log::warn!("file cards: {err}"),
   }
}

fn hook(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) -> Result<usize, String> {
   if gpui::layout().is_none() {
      return Err("this build's element layout is not known".to_owned());
   }
   let found = crate::located::FILE_CARD.get(ix)?;
   let style = crate::located::NODE_STYLE.get(ix)?;
   let _ = FOUND.set(Found {
      components: Components::locate(ix)?,
      // SAFETY: the locator found `node_style(&node) -> &mut StyleRefinement`.
      style:      unsafe { std::mem::transmute::<usize, NodeStyleFn>(style) },
   });
   FILE.store(found.file, Ordering::Release);
   // SAFETY: both run before Discord's threads, and each detour takes what the
   // locator read off its target. Without the second the first does nothing.
   unsafe {
      let original =
         crate::hook::<BuildFn>(image, found.build, build as *const () as usize, "file card")
            .ok_or("the card's builder was not hooked")?;
      let _ = BUILD.set(original);
      let original = crate::hook_call::<ChildFn>(
         image,
         found.last,
         last_child as *const () as usize,
         "file card's last child",
      )
      .ok_or("the card's last child was not hooked")?;
      let _ = CHILD.set(original);
   }
   Ok(found.build)
}

/// Whether cards get boxes that nodes can be drawn in.
pub fn ready() -> bool {
   CHILD.get().is_some() && modal::supports_div_id() && box_trees::ready()
}

fn name(message: u64, file: u64) -> String {
   format!("file-card-{message}-{file}")
}

unsafe extern "C" fn build(
   message: u64,
   item: *const u8,
   look: usize,
   blurb: usize,
   overlay: usize,
) -> usize {
   struct Guard(Option<(u64, u64)>);
   impl Drop for Guard {
      fn drop(&mut self) {
         CARD.set(self.0);
      }
   }
   let original = *BUILD.wait();
   let card = (box_trees::wanted() && !item.is_null())
      .then(|| {
         // SAFETY: Discord's own item, which keeps the attachment's id where
         // the locator read it.
         let file = unsafe {
            item
               .add(FILE.load(Ordering::Acquire))
               .cast::<u64>()
               .read_unaligned()
         };
         std::panic::catch_unwind(|| box_trees::goes_by(&name(message, file)))
            .unwrap_or(false)
            .then_some((message, file))
      })
      .flatten();
   let _guard = Guard(CARD.replace(card));
   // SAFETY: the original with Discord's own arguments.
   unsafe { original(message, item, look, blurb, overlay) }
}

unsafe extern "C" fn last_child(card: usize, child: usize) -> usize {
   let original = *CHILD.wait();
   // SAFETY: the original with Discord's own arguments.
   let card = unsafe { original(card, child) };
   let Some((message, file)) = CARD.take() else {
      return card;
   };
   if card == 0 {
      return card;
   }
   std::panic::catch_unwind(|| {
      let place = place_of(message, file);
      // SAFETY: the node Discord's call just handed back, on the render
      // thread, which gets the returned one in its place.
      unsafe { add_box(card, message, file, place) }
   })
   .ok()
   .flatten()
   .unwrap_or(card)
}

/// Where in [`CARDS`] the card is.
fn place_of(message: u64, file: u64) -> u64 {
   let mut cards = CARDS.lock().unwrap_or_else(PoisonError::into_inner);
   let known = cards.iter().position(|&card| card == (message, file));
   let at = known.unwrap_or(cards.len());
   if known.is_none() {
      cards.push((message, file));
   }
   drop(cards);
   at as u64
}

/// `card` with its box under the icon, name and size, across its whole width.
///
/// # Safety
/// `card` is a live node the caller owns, on the render thread, which uses the
/// returned node in its place.
unsafe fn add_box(card: usize, message: u64, file: u64, place: u64) -> Option<usize> {
   let found = FOUND.get()?;
   let layout = gpui::layout()?;
   let mut node = std::ptr::with_exposed_provenance_mut::<c_void>(card);
   // SAFETY: the getter Discord's own setters call on a live handle, which it
   // may swap for a node of its own.
   let style = unsafe { (found.style)((&raw mut node).cast_const()) };
   let card = node.expose_provenance();
   if style.is_null() {
      return Some(card);
   }
   // SAFETY: `style` is that node's live `StyleRefinement`.
   let style = unsafe { Style::at(style, &layout.style) };
   style.set(style.at.flex_wrap, modal::FLEX_WRAP);
   // The card's gap is between the icon and the name. What goes in the box
   // brings its own room.
   style.length(style.at.gap[1], gpui_px(0.0));
   let key = format!("sunbird-{}", name(message, file));
   // SAFETY: forwarded from the caller.
   Some(unsafe { found.components.push(card, &key, place, &BOX_VTBL) })
}

unsafe extern "C" fn draw(
   out: *mut RawAnyElement,
   slot: *const u64,
   _window: usize,
   app: usize,
) -> *mut RawAnyElement {
   // SAFETY: GPUI calls the closure with its slot and a return slot.
   unsafe { component::draw(out, slot, app, box_at) }
}

/// The empty box of the card at `place` in [`CARDS`].
fn box_at(place: u64) -> Option<RawDiv> {
   let (message, file) = *CARDS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .get(usize::try_from(place).ok()?)?;
   let mut holder = gpui::raw_div()?;
   gpui::style_div(&mut holder, |s| {
      s.length(s.at.size[0], gpui::W_FULL);
      s.length(s.at.min_size[0], gpui_px(0.0));
      s.float(s.at.flex_shrink, 0.0);
   });
   modal::set_div_id(&mut holder, &name(message, file)).then_some(holder)
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn a_card_keeps_its_place() {
      let first = place_of(1, 2);
      let second = place_of(1, 3);
      assert_ne!(first, second);
      assert_eq!(place_of(1, 2), first);
      assert_eq!(name(1, 2), "file-card-1-2");
   }
}
