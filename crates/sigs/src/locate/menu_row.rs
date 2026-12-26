//! The function that draws what a menu row holds: its picture, its icon, its
//! label.
//!
//! Every row of every menu ends as one item type, whose `u16` icon sits where
//! the server menu's rows have theirs, and one function of `leyline`'s
//! `menu.rs` turns it into elements. It takes a table of references, among
//! them the item and the label's two colors, one for a row under the pointer:
//!
//! ```text
//! mov  rsi, [ctx+10h]            ; the item
//! ...
//! mov  rax, [ctx+rax*8+28h]      ; the label's color, `0xRRGGBBAA`
//! mov  edx, [rax]
//! ...
//! movzx ebx, word [rsi+icon]
//! ```

use crate::{
   Found,
   index::{
      Index,
      Isa,
      Op,
      Reg,
   },
   locate::{
      hookable,
      menu,
      passes_on,
   },
   one,
};

/// [`menu_row`]'s find.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MenuRow {
   /// `fn(refs: &[*const (); N], element) -> element`.
   pub draw:    usize,
   /// The item's place in `refs`, in bytes.
   pub item:    usize,
   /// Its label's colors', `[highlighted, plain]` in either order.
   pub colors:  [usize; 2],
   /// The item's `u16` icon, `u16::MAX` for none.
   pub icon:    usize,
   /// The item's picture: its name, a string, and 24 bytes on its URL. Each
   /// is `Option`, 0xFF in the first byte for none.
   pub picture: Option<usize>,
}

/// How many arguments the runtime's detour passes on.
const ARGS: usize = 4;
/// Bytes a string of an item takes.
const TEXT: isize = 24;

/// The place both of a row's colors have in the references, as an array the
/// code indexes, and whose element it reads a `u32` through.
fn colors(ops: &[Op]) -> Option<isize> {
   let mut found = ops
      .windows(4)
      .filter_map(|near| {
         let Op::LoadIndexed {
            reg,
            scale: 8,
            offset,
            size: 8,
            ..
         } = near[0]
         else {
            return None;
         };
         near[1..]
            .iter()
            .any(|op| matches!(*op, Op::Load { base, offset: 0, size: 4, .. } if base == reg))
            .then_some(offset)
      })
      .collect::<Vec<_>>();
   found.dedup();
   let &[offset] = found.as_slice() else {
      return None;
   };
   (offset > 0 && offset % 8 == 0).then_some(offset)
}

/// Where the references hold the item: the load from the first argument into
/// the register the icon is read off.
fn item(ops: &[Op], refs: Reg, icon: isize) -> Option<isize> {
   const HEAD: usize = 32;
   let held = ops.iter().find_map(|op| {
      match *op {
         Op::Load {
            base,
            offset,
            size: 2,
            ..
         } if offset == icon => Some(base),
         _ => None,
      }
   })?;
   ops.iter().take(HEAD).find_map(|op| {
      match *op {
         Op::Load {
            reg,
            base,
            offset,
            size: 8,
         } if reg == held && base == refs => Some(offset),
         _ => None,
      }
   })
}

/// The one optional string of the item another follows right after, both read
/// before the row draws them together.
fn picture(ops: &[Op], icon: isize) -> Option<usize> {
   const NEAR: usize = 24;
   let held = ops.iter().find_map(|op| {
      match *op {
         Op::Load {
            base,
            offset,
            size: 2,
            ..
         } if offset == icon => Some(base),
         _ => None,
      }
   })?;
   // An optional string's first byte read, then its address taken.
   let read = |at: usize| {
      let Op::Load {
         base,
         offset,
         size: 1,
         ..
      } = ops[at]
      else {
         return None;
      };
      (base == held
         && ops[at + 1..].iter().take(NEAR).any(
            |op| matches!(*op, Op::Offset { base, offset: at, .. } if base == held && at == offset),
         ))
      .then_some(offset)
   };
   let strings = (0..ops.len()).filter_map(read).collect::<Vec<_>>();
   let mut pairs = strings
      .windows(2)
      .filter(|pair| pair[1] == pair[0] + TEXT)
      .map(|pair| pair[0])
      .collect::<Vec<_>>();
   pairs.sort_unstable();
   pairs.dedup();
   match pairs[..] {
      [name] => usize::try_from(name).ok(),
      _ => None,
   }
}

/// The function drawing the rows of items whose icon sits `icon` bytes in.
pub fn menu_row(ix: &Index<'_>, icon: usize) -> Found<MenuRow> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("menu rows are only located on x86-64".to_owned());
   }
   let refs = ix.isa.arg(0).ok_or("no first argument")?;
   let at = icon.cast_signed();
   let mut found = Vec::new();
   for func in ix.source("leyline/src/menu.rs").iter() {
      let ops = func
         .flat_steps()
         .iter()
         .map(|step| step.op)
         .collect::<Vec<_>>();
      let (Some(colors), Some(item)) = (colors(&ops), item(&ops, refs, at)) else {
         continue;
      };
      found.push(MenuRow {
         draw: func.start,
         item: usize::try_from(item).map_err(|_| "the item sits before the references")?,
         colors: [colors.cast_unsigned(), colors.cast_unsigned() + 8],
         icon,
         picture: picture(&ops, at),
      });
   }
   let row = one("menu row drawing", &found)?;
   passes_on(ix, &ix.func(row.draw)?, ARGS)?;
   hookable(ix, row.draw)?;
   Ok(row)
}

/// The function as the locator report prints it.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   let item = menu::message_context_menu(ix)?.layout.size;
   let icon = menu::target_menus(ix, item)?
      .guild?
      .items
      .and_then(|items| items.style.icon)
      .ok_or("the server menu's item has no known icon")?;
   menu_row(ix, icon).map(|row| format!("{row:x?}"))
}

#[cfg(test)]
mod tests {
   use super::{
      colors,
      item,
      picture,
   };
   use crate::index::{
      Op,
      Reg,
   };

   const REFS: Reg = 1;
   const ITEM: Reg = 6;

   const fn string(offset: isize) -> [Op; 2] {
      [
         Op::Load {
            reg: 0,
            base: ITEM,
            offset,
            size: 1,
         },
         Op::Offset {
            reg: 2,
            base: ITEM,
            offset,
         },
      ]
   }

   #[test]
   fn a_row_is_read_from_its_references() {
      let mut ops = vec![
         Op::Load {
            reg:    ITEM,
            base:   REFS,
            offset: 0x10,
            size:   8,
         },
         Op::LoadIndexed {
            reg:    0,
            base:   REFS,
            index:  0,
            scale:  8,
            offset: 0x28,
            size:   8,
         },
         Op::Load {
            reg:    2,
            base:   0,
            offset: 0,
            size:   4,
         },
         Op::Load {
            reg:    3,
            base:   ITEM,
            offset: 0x496,
            size:   2,
         },
      ];
      ops.extend([string(0x260), string(0x1E8), string(0x200)].concat());
      assert_eq!(colors(&ops), Some(0x28));
      assert_eq!(item(&ops, REFS, 0x496), Some(0x10));
      assert_eq!(picture(&ops, 0x496), Some(0x1E8));
   }

   #[test]
   fn two_pairs_of_strings_leave_the_picture_open() {
      let mut ops = vec![Op::Load {
         reg:    3,
         base:   ITEM,
         offset: 0x496,
         size:   2,
      }];
      ops.extend([string(0x1E8), string(0x200), string(0x300), string(0x318)].concat());
      assert_eq!(picture(&ops, 0x496), None);
   }
}
