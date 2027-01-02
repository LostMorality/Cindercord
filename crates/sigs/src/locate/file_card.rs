//! The card of a file attached to a message: the bordered box with the file's
//! icon, name and size, which plugins draw in the foot of.
//!
//! The card is built of leyline nodes, as `fn(message, &item, &look, &blurb,
//! overlay) -> node`, by the one function formatting [`TEMPLATE`] for its id:
//!
//! ```text
//! lea  rcx, [message]             ; the first argument, kept in the frame
//! lea  rax, [item + file]
//! mov  [args], rcx
//! mov  [args + 10h], rax
//! lea  rdx, [TEMPLATE]
//! call format
//! ...
//! mov  rcx, card
//! call set_id                     ; the id moves into the card
//! ...
//! call child_node(card, icon)
//! ...
//! call child_node(card, name_and_size)
//! ...
//! call child_node(frame, card)
//! ```
//!
//! What the function returns is the frame around the card, so the card is
//! only at hand where it gets its last child.

use super::favorite_media::flow::{
   Abi,
   Body,
   Call,
   Flow,
   Val,
};
use crate::{
   Found,
   index::{
      Index,
      Isa,
   },
};

/// The card's id, as `format!` keeps it.
const TEMPLATE: &[u8] = b"\x0afile-card-\xc0\x01-\xc0\x00";
/// How many arguments the builder takes.
const ARGS: usize = 5;
/// The bytes of one of `format!`'s arguments, its value's address first.
const FORMAT_ARG: i64 = 0x10;
/// How far into an attachment its id may be.
const FIELD: std::ops::Range<i64> = 0..0x400;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FileCard {
   /// `fn(message: u64, &item, &look, &blurb, overlay) -> node`.
   pub build: usize,
   /// `item + file` holds the attachment's id.
   pub file:  usize,
   /// The `child_node(card, child) -> card` call which adds the card's last
   /// child.
   pub last:  usize,
}

/// Locates [`FileCard`], where nodes get their children from `child_node`.
pub fn file_card(ix: &Index<'_>, child_node: usize) -> Found<FileCard> {
   if !matches!(ix.isa, Isa::X86_64 { win64: true }) {
      return Err("file cards are only located on Win64".to_owned());
   }
   let build = ix.literal(TEMPLATE).one("file card builder")?;
   let takes = super::stack_arity(ix, &build);
   if takes != Some(ARGS) {
      return Err(format!("{build:?} takes {takes:?} arguments, not {ARGS}"));
   }
   let templates = ix.text(TEMPLATE);
   let start = build.start;
   let body =
      Body::new(ix, Abi::of(ix.isa)?, build).ok_or("the file card builder is unreadable")?;
   let (file, last) = read(&body.flow(ix), &templates, child_node)?;
   let last = body.code.get(last).ok_or("no call at the last child")?.ip();
   Ok(FileCard {
      build: start,
      file,
      last: usize::try_from(last).map_err(|err| err.to_string())?,
   })
}

/// Where the id of the file is in the second argument, and which instruction
/// gives the card its last child.
fn read(flow: &Flow, templates: &[usize], child_node: usize) -> Found<(usize, usize)> {
   let named = |call: &Call| matches!(call.int(1), Some(Val::Addr(at)) if templates.iter().any(|&text| text as u64 == at));
   let mut formats = flow
      .calls
      .iter()
      .enumerate()
      .filter(|(_, call)| named(call));
   let (Some((at, format)), None) = (formats.next(), formats.next()) else {
      return Err("the file card's id is not formatted once".to_owned());
   };
   let Some(Val::Frame(args)) = format.int(2) else {
      return Err("the file card's id is not formatted from the frame".to_owned());
   };
   let slot = |slot: i64| {
      flow
         .fills
         .iter()
         .rev()
         .find(|fill| fill.index < format.index && fill.slot == slot)
         .map(|fill| fill.value)
   };
   let message = match slot(args) {
      Some(Val::Frame(kept)) => slot(kept),
      _ => None,
   };
   if message != Some(Val::Arg(0)) {
      return Err(format!(
         "the file card's id starts with {message:?}, not the message"
      ));
   }
   let file = match slot(args + FORMAT_ARG) {
      Some(Val::FieldAddr(1, file)) if FIELD.contains(&file) => {
         usize::try_from(file).map_err(|err| err.to_string())?
      },
      other => {
         return Err(format!(
            "the file card's id ends with {other:?}, not the file"
         ));
      },
   };
   // The id is the first thing the formatted text goes to, with the card.
   let card = flow
      .calls
      .get(at + 1)
      .filter(|call| matches!(call.int(1), Some(Val::Frame(_))))
      .and_then(|call| call.int(0))
      .filter(|card| matches!(card, Val::Ret(_)))
      .ok_or("the file card's id goes to no node")?;
   let mut children = flow.calls[at + 1..]
      .iter()
      .filter(|call| call.target == Some(child_node));
   let mut own = Vec::new();
   let framed = children.any(|call| {
      if call.int(0) == Some(card) {
         own.push(call.index);
         return false;
      }
      call.int(1) == Some(card)
   });
   if !framed || children.any(|call| call.int(0) == Some(card)) {
      return Err("the finished file card goes in no frame".to_owned());
   }
   match own[..] {
      [_, last] => Ok((file, last)),
      _ => Err(format!("the file card has {} children, not 2", own.len())),
   }
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   let found = file_card(ix, super::header::message_header(ix)?.child_node)?;
   super::hookable(ix, found.build)?;
   Ok(format!("{found:x?}"))
}

#[cfg(test)]
mod tests {
   use super::*;
   use crate::locate::favorite_media::flow::Fill;

   const TEXT: usize = 0x5000;
   const CHILD: usize = 0x900;
   const CARD: Val = Val::Ret(0);
   const FRAME: Val = Val::Ret(5);

   fn call(index: usize, target: usize, ints: &[Val]) -> Call {
      Call::made(index, target, ints)
   }

   fn flow() -> Flow {
      let fill = |index, slot, value| {
         Fill {
            index,
            slot,
            value,
            size: 8,
         }
      };
      Flow {
         calls: vec![
            call(4, 0x100, &[]),
            call(10, 0x200, &[
               Val::Frame(-0x40),
               Val::Addr(TEXT as u64),
               Val::Frame(-0x80),
            ]),
            call(12, 0x300, &[CARD, Val::Frame(-0x90)]),
            call(14, CHILD, &[CARD, Val::Ret(9)]),
            // The column gets a child of its own in between.
            call(16, CHILD, &[Val::Ret(4), Val::Ret(9)]),
            call(18, CHILD, &[CARD, Val::Ret(4)]),
            call(20, CHILD, &[FRAME, CARD]),
         ],
         fills: vec![
            fill(1, -0x20, Val::Arg(0)),
            fill(6, -0x80, Val::Frame(-0x20)),
            fill(7, -0x70, Val::FieldAddr(1, 0xC8)),
            // The slots are used again once the id is made.
            fill(15, -0x70, Val::Imm(1)),
         ],
         ..Flow::default()
      }
   }

   #[test]
   fn the_last_child_of_the_named_node_is_the_place() {
      assert_eq!(read(&flow(), &[TEXT], CHILD), Ok((0xC8, 18)));
   }

   #[test]
   fn another_id_or_shape_is_refused() {
      assert!(read(&flow(), &[TEXT + 1], CHILD).is_err());
      let changed = |change: fn(&mut Flow)| {
         let mut flow = flow();
         change(&mut flow);
         read(&flow, &[TEXT], CHILD)
      };
      // The message and the file the other way around.
      assert!(changed(|flow| flow.fills[0].value = Val::Arg(1)).is_err());
      assert!(changed(|flow| flow.fills[2].value = Val::FieldAddr(2, 0xC8)).is_err());
      // No frame around the card, one child, or three.
      assert!(changed(|flow| drop(flow.calls.pop())).is_err());
      assert!(changed(|flow| drop(flow.calls.remove(3))).is_err());
      assert!(changed(|flow| flow.calls.insert(5, call(17, CHILD, &[CARD, Val::Ret(9)]))).is_err());
      // A child that comes after the card is in its frame.
      assert!(changed(|flow| flow.calls.push(call(22, CHILD, &[CARD, Val::Ret(9)]))).is_err());
   }
}
