//! The box named `forward-footer` for the line under a forwarded message, for
//! [`crate::box_trees`] to fill.
//!
//! Discord's line is a leyline node ([`phoenix_sigs::locate::forward_footer`]),
//! which no `Div` stands for. While something goes in the box or hears of it,
//! the line is put in a node with a component of ours, which draws the box.
//! Discord's own line stays in there until a tree that replaces it is mounted
//! for its message.

use std::{
   cell::Cell,
   ffi::c_void,
   sync::OnceLock,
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

/// `(&snapshot, message, body, &theme) -> node`.
type RowFn = unsafe extern "C" fn(usize, u64, usize, usize) -> usize;
/// `(&source, &theme, &press) -> node`.
type FooterFn = unsafe extern "C" fn(usize, usize, usize) -> usize;
/// `(node, child) -> node`.
type ChildFn = unsafe extern "C" fn(usize, usize) -> usize;

/// The box around the line, whose message is in the name of the box it is in.
pub const NAME: &str = "forward-footer";
/// `FlexDirection::Column`.
const COLUMN: u8 = 1;

static ROWS: [OnceLock<RowFn>; 2] = [const { OnceLock::new() }; 2];
static FOOTER: OnceLock<FooterFn> = OnceLock::new();
static FOUND: OnceLock<Found> = OnceLock::new();
static BOX_VTBL: RcFnVtbl = component::vtable(draw);

struct Found {
   components: Components,
   style:      NodeStyleFn,
   child:      ChildFn,
}

thread_local! {
   /// The forwarded message being built on this thread.
   static MESSAGE: Cell<Option<u64>> = const { Cell::new(None) };
}

pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   match hook(image, ix) {
      Ok(at) => log::info!("forwarded footer: hooked @ {at:#x}"),
      Err(err) => log::warn!("forwarded footer: {err}"),
   }
}

fn hook(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) -> Result<usize, String> {
   if gpui::layout().is_none() {
      return Err("this build's element layout is not known".to_owned());
   }
   let found = crate::located::FORWARD_FOOTER.get(ix)?;
   let style = crate::located::NODE_STYLE.get(ix)?;
   let child = crate::located::HEADER.get(ix)?.child_node;
   let components = Components::locate(ix)?;
   // SAFETY: the locators found `node_style(&node) -> &mut StyleRefinement`
   // and `child_node(node, child) -> node`.
   let _ = FOUND.set(unsafe {
      Found {
         components,
         style: std::mem::transmute::<usize, NodeStyleFn>(style),
         child: std::mem::transmute::<usize, ChildFn>(child),
      }
   });
   let rows = [
      row::<0> as *const () as usize,
      row::<1> as *const () as usize,
   ];
   // SAFETY: these run before Discord's threads, and each detour takes what
   // the locator read off its target. The rows only tell the footer its
   // message, so without the footer they do nothing.
   unsafe {
      for ((slot, at), detour) in ROWS.iter().zip(found.rows).zip(rows) {
         let original = crate::hook::<RowFn>(image, at, detour, "forwarded message")
            .ok_or("a forwarded message's builder was not hooked")?;
         let _ = slot.set(original);
      }
      let original = crate::hook::<FooterFn>(
         image,
         found.footer,
         footer as *const () as usize,
         "forwarded footer",
      )
      .ok_or("the footer's builder was not hooked")?;
      let _ = FOOTER.set(original);
   }
   Ok(found.footer)
}

unsafe extern "C" fn row<const AT: usize>(
   snapshot: usize,
   message: u64,
   body: usize,
   theme: usize,
) -> usize {
   struct Guard(Option<u64>);
   impl Drop for Guard {
      fn drop(&mut self) {
         MESSAGE.set(self.0);
      }
   }
   let original = *ROWS[AT].wait();
   let _guard = Guard(MESSAGE.replace(box_trees::wanted().then_some(message)));
   // SAFETY: the original with Discord's own arguments.
   unsafe { original(snapshot, message, body, theme) }
}

unsafe extern "C" fn footer(source: usize, theme: usize, press: usize) -> usize {
   let original = *FOOTER.wait();
   // SAFETY: the original with Discord's own arguments, which own nothing.
   let build = || unsafe { original(source, theme, press) };
   let Some(message) = MESSAGE
      .get()
      .filter(|_| modal::supports_div_id())
      .filter(|_| std::panic::catch_unwind(|| box_trees::goes_by(NAME)).unwrap_or(false))
   else {
      return build();
   };
   let replaced =
      std::panic::catch_unwind(|| box_trees::replaces(&[&around(message), NAME], &[message]))
         .unwrap_or(false);
   // Discord's line, with its press, is not even made while one replaces it.
   let own = (!replaced).then(build);
   std::panic::catch_unwind(|| {
      // SAFETY: on the render thread, with the node Discord's builder just
      // made, which goes in the one returned in its place.
      unsafe { boxed(message, own) }
   })
   .ok()
   .flatten()
   .unwrap_or_else(|| own.unwrap_or_else(build))
}

/// The name of the box around the footer's: Discord's own of the forwarded
/// message.
fn around(message: u64) -> String {
   format!("forward-{message}")
}

/// The message of the footer whose box is in the one named `around`.
pub fn message_in(around: &str) -> Option<u64> {
   around.strip_prefix("forward-")?.parse().ok()
}

/// A node of the footer's box, under Discord's `own` line when that stays.
/// `own` is untouched on `None`.
///
/// # Safety
/// `own` is a live node the caller owns, on the render thread, which uses the
/// returned node in its place.
unsafe fn boxed(message: u64, own: Option<usize>) -> Option<usize> {
   let found = FOUND.get()?;
   let layout = gpui::layout()?;
   let mut node = std::ptr::with_exposed_provenance_mut::<c_void>(found.components.node());
   // SAFETY: the getter Discord's own setters call on a live handle, which it
   // may swap for a node of its own.
   let style = unsafe { (found.style)((&raw mut node).cast_const()) };
   if style.is_null() {
      return None;
   }
   // SAFETY: `style` is that node's live `StyleRefinement`.
   let style = unsafe { Style::at(style, &layout.style) };
   // A column, as the message is, so the line keeps its place and width.
   style.set(style.at.display, gpui::DISPLAY_FLEX);
   style.set(style.at.flex_direction, COLUMN);
   style.length(style.at.min_size[0], gpui_px(0.0));
   let mut node = node.expose_provenance();
   if let Some(own) = own {
      // SAFETY: both are live nodes, and the line moves into the column.
      node = unsafe { (found.child)(node, own) };
   }
   let key = format!("sunbird-{NAME}-{message}");
   // SAFETY: forwarded from the caller.
   Some(unsafe { found.components.push(node, &key, message, &BOX_VTBL) })
}

unsafe extern "C" fn draw(
   out: *mut RawAnyElement,
   slot: *const u64,
   _window: usize,
   app: usize,
) -> *mut RawAnyElement {
   // SAFETY: GPUI calls the closure with its slot and a return slot.
   unsafe { component::draw(out, slot, app, footer_box) }
}

/// The empty box of `message`'s footer, in one that says whose it is.
fn footer_box(message: u64) -> Option<RawDiv> {
   let mut inner = gpui::raw_div()?;
   let mut outer = gpui::raw_div()?;
   let named =
      modal::set_div_id(&mut inner, NAME) && modal::set_div_id(&mut outer, &around(message));
   named.then(|| gpui::push_div(outer, inner))
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn the_box_around_tells_the_message() {
      assert_eq!(message_in(&around(42)), Some(42));
      assert_eq!(message_in(NAME), None);
      assert_eq!(message_in("chat-visit-42"), None);
   }
}
