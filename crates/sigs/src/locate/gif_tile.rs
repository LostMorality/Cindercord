//! The function that draws one GIF of the picker.
//!
//! It names the tile `gif-result` with its place among the GIFs, and the star,
//! the hover box and the menu in it `gif-star`, `gif-hover` and
//! `gif-result-menu`. It takes `(out, picker, place, &GifItem, ..)`.

use crate::{
   Found,
   index::{
      Index,
      Isa,
      Op,
      Value,
   },
   locate::{
      element_places,
      passes_on,
   },
};

/// The function, which a detour can hand all of its arguments.
pub fn tile(ix: &Index<'_>) -> Found<usize> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the GIF tile is only located on x86-64".into());
   }
   let tile = ix
      .literal(b"gif-star")
      .and(&ix.literal(b"gif-result-menu"))
      .one("GIF tile")?;
   passes_on(ix, &tile, element_places(ix.isa))?;
   let kept = |index| {
      ix.isa.arg(index).is_some_and(|arg| {
         tile.steps().iter().take(32).any(|step| match step.op {
            Op::Move { src, .. } => src == arg,
            Op::Store {
               value: Value::Reg(value),
               ..
            } => value == arg,
            _ => false,
         })
      })
   };
   if kept(2) && kept(3) {
      Ok(tile.start)
   } else {
      Err(format!("the GIF tile {tile:?} takes no place and no GIF"))
   }
}
