//! The bar Desktop shows over the message under the pointer (reactions,
//! reply, edit, the overflow menu), where plugins' hover buttons go.
//!
//! The bar is a leyline element tree, not a gpui `Div`: its builder makes the
//! row (id `hover-bar`, accessible name `Message Actions`) and the render
//! fills it with Discord's own buttons, each made by a closure that dispatches
//! one of Discord's message actions. The render hands its caller the row's
//! element, which the caller adds to the message as a child.

use crate::{
   Found,
   index::{
      Func,
      Index,
      Op,
   },
};

/// The bar's builder and the two renders that call it.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct HoverBar {
   /// `fn(cx, flag) -> El`, the empty row.
   pub builder:    usize,
   /// `fn(state, cx, flag) -> El`, the bar over a message.
   pub render:     usize,
   /// The render's other form, which it tail-jumps to for a message being
   /// deleted or sent.
   pub alternate:  usize,
   /// `state + message_id` holds the message's id, the first word both
   /// renders read off their state and the one the bar's `msg-bar-{id}` key
   /// formats.
   pub message_id: usize,
   /// `fn(bar, &shown: u8, ctx) -> El`, which adds the bar's own first
   /// button, Add Reaction, after the quick reactions and their divider. Only
   /// the render calls it, on every message it draws.
   pub first:      usize,
}

/// Locates [`HoverBar`].
///
/// The builder is the one function loading both `hover-bar` and its
/// fallback accessible name. It has two callers: the render, which ends one
/// path in a tail jump to the other, and that other form. The first button is
/// the function naming `ADD_REACTION` that only the render calls.
pub fn hover_bar(ix: &Index<'_>) -> Found<HoverBar> {
   let builder = ix
      .literal(b"hover-bar")
      .and(&ix.literal(b"Message Actions"))
      .one("hover bar builder")?;
   let callers = builder.callers();
   let [first, second] = callers.iter().collect::<Vec<_>>()[..] else {
      return Err(format!(
         "the hover bar builder has {} callers, not 2",
         callers.iter().count()
      ));
   };
   let jumps = |from: &Func<'_>, to: &Func<'_>| {
      from
         .steps()
         .iter()
         .any(|step| step.op == Op::Jump(to.start))
   };
   let (render, alternate) = match (jumps(first, second), jumps(second, first)) {
      (true, false) => (first, second),
      (false, true) => (second, first),
      _ => return Err("neither hover bar render tail-jumps to the other".to_owned()),
   };
   if render.callers().iter().count() != 1 {
      return Err(format!(
         "the hover bar render has {} callers, not 1",
         render.callers().iter().count()
      ));
   }
   let message_id = first_word(ix, render)?;
   if first_word(ix, alternate)? != message_id {
      return Err("the hover bar renders read different first words".to_owned());
   }
   let first = ix
      .literal(b"ADD_REACTION")
      .and(&ix.literal(b"Add Reaction"))
      .filter(|func| {
         let callers = func.callers();
         let mut starts = callers.iter().map(|caller| caller.start);
         starts.next() == Some(render.start) && starts.next().is_none()
      })
      .one("hover bar's Add Reaction button")?;
   Ok(HoverBar {
      builder: builder.start,
      render: render.start,
      alternate: alternate.start,
      message_id,
      first: first.start,
   })
}

/// The offset of the first 8-byte load `func` makes off its first argument
/// before it calls anything.
fn first_word(ix: &Index<'_>, func: &Func<'_>) -> Found<usize> {
   const FIELD: std::ops::Range<isize> = 0..0x200;
   let state = ix.isa.arg(0).ok_or("no argument registers")?;
   func
      .steps()
      .iter()
      .take_while(|step| !matches!(step.op, Op::Call(_) | Op::Jump(_)))
      .find_map(|step| {
         match step.op {
            Op::Load {
               base,
               offset,
               size: 8,
               ..
            } if base == state => Some(offset),
            _ => None,
         }
      })
      .filter(|offset| FIELD.contains(offset))
      .and_then(|offset| usize::try_from(offset).ok())
      .ok_or_else(|| {
         format!(
            "hover bar render {:#x} reads no word off its state",
            func.start
         )
      })
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   let bar = hover_bar(ix)?;
   Ok(format!(
      "builder {:#x}, render {:#x}, alternate {:#x}, message id +{:#x}, first button {:#x}",
      bar.builder, bar.render, bar.alternate, bar.message_id, bar.first
   ))
}
