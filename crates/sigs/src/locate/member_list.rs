//! What draws the member list beside a channel.

use crate::{
   Found,
   index::Index,
   locate::server_tooltip::loader,
};

/// The id of the list's own group headings.
const HEADING: &[u8] = b"member-list-heading";

/// The list's render, `fn(out: &mut AnyElement, &self, window, cx) -> out`:
/// the one function loading [`HEADING`]. One function calls it, which hands
/// the element on.
pub fn render(ix: &Index<'_>) -> Found<usize> {
   let render = ix.func(loader(ix, HEADING)?)?;
   render.callers().one("the member list render's caller")?;
   crate::locate::entry_hookable(ix, render.start)?;
   Ok(render.start)
}
