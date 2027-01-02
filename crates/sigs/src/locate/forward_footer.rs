//! The line under a forwarded message that names where it is from.
//!
//! A forwarded message is a leyline node made by one of two builders, one for
//! each way a row draws messages, `fn(&snapshot, message: u64, body, &theme) ->
//! node`. Both give the node the id [`TEMPLATE`] with their second argument:
//!
//! ```text
//! mov  [message], rdx
//! ...
//! mov  [args], &message
//! lea  rdx, [TEMPLATE]
//! call format
//! ```
//!
//! Each adds the footer through a function of its own, which leaves it out for
//! a snapshot whose source is unknown:
//!
//! ```text
//! test r8, r8                     ; Option<&source>
//! je   done
//! call footer                     ; fn(&source, &theme, &press) -> node
//! call child_node(column, footer)
//! done:
//! ```
//!
//! The footer's own node has an id, `forward-footer`, only from 102113 on.

use super::favorite_media::flow::{
   Abi,
   Body,
   Flow,
   Val,
};
use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
   },
};

/// A forwarded message's id, as `format!` keeps it.
const TEMPLATE: &[u8] = b"\x08forward-\xc0\x00";

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ForwardFooter {
   /// The forwarded message's builders, `fn(&snapshot, message: u64, body,
   /// &theme) -> node`.
   pub rows:   [usize; 2],
   /// `fn(&source, &theme, &press) -> node`, which only they reach.
   pub footer: usize,
}

/// Locates [`ForwardFooter`], where nodes get their children from
/// `child_node`.
pub fn forward_footer(ix: &Index<'_>, child_node: usize) -> Found<ForwardFooter> {
   if !matches!(ix.isa, Isa::X86_64 { win64: true }) {
      return Err("the forwarded footer is only located on Win64".to_owned());
   }
   let abi = Abi::of(ix.isa)?;
   let templates = ix.text(TEMPLATE);
   let builders = ix.literal(TEMPLATE);
   let builders = builders.iter().collect::<Vec<_>>();
   let [first, second] = builders[..] else {
      return Err(format!(
         "{} functions build forwarded messages, not 2",
         builders.len()
      ));
   };
   let mut footers = Vec::new();
   for row in [first, second] {
      in_registers(ix, row)?;
      let body = Body::new(ix, abi, ix.func(row.start)?).ok_or("a forwarded row is unreadable")?;
      if !names_message(&body.flow(ix), &templates) {
         return Err(format!("{row:?} is not named after its second argument"));
      }
      footers.push(footer_of(ix, abi, row, child_node)?);
   }
   let [footer, other] = footers[..] else {
      return Err("no forwarded footers".to_owned());
   };
   let func = ix.func(footer)?;
   in_registers(ix, &func)?;
   if footer != other || ix.call_sites(footer).len() != 2 {
      return Err(format!(
         "the forwarded rows' footers, {footer:#x} and {other:#x}, are not one of their own"
      ));
   }
   Ok(ForwardFooter {
      rows: [first.start, second.start],
      footer,
   })
}

/// Checks that `func` takes no more arguments than fit in registers.
fn in_registers(ix: &Index<'_>, func: &Func<'_>) -> Found<()> {
   super::stack_arity(ix, func).map_or(Ok(()), |takes| {
      Err(format!(
         "{func:?} takes {takes} arguments, not only registers"
      ))
   })
}

/// Whether the function formats its id once, from its second argument.
fn names_message(flow: &Flow, templates: &[usize]) -> bool {
   let mut formats = flow.calls.iter().filter(|call| {
      matches!(call.int(1), Some(Val::Addr(at)) if templates.iter().any(|&text| text as u64 == at))
   });
   let (Some(format), None) = (formats.next(), formats.next()) else {
      return false;
   };
   let slot = |slot: i64| {
      flow
         .fills
         .iter()
         .rev()
         .find(|fill| fill.index < format.index && fill.slot == slot)
         .map(|fill| fill.value)
   };
   let Some(Val::Frame(args)) = format.int(2) else {
      return false;
   };
   matches!(slot(args), Some(Val::Frame(message)) if slot(message) == Some(Val::Arg(1)))
}

/// The footer `row` adds, through the one function only it calls which makes a
/// node of its third argument and adds it to its first.
fn footer_of(ix: &Index<'_>, abi: Abi, row: &Func<'_>, child_node: usize) -> Found<usize> {
   let mut called = row.calls();
   called.sort_unstable();
   called.dedup();
   let footers = called
      .into_iter()
      .filter(|&callee| ix.call_sites(callee).len() == 1)
      .filter_map(|callee| added(&Body::at(ix, abi, callee)?.flow(ix), child_node))
      .collect::<Vec<_>>();
   crate::one("forwarded footer", &footers)
}

/// The one function whose node, made of the third argument, `flow` adds to its
/// first argument, when it does nothing else.
fn added(flow: &Flow, child_node: usize) -> Option<usize> {
   let [made, add] = &flow.calls[..] else {
      return None;
   };
   (made.int(0) == Some(Val::Arg(2))
      && made.int(1) == Some(Val::Arg(1))
      && add.target == Some(child_node)
      && add.int(0) == Some(Val::Arg(0))
      && add.int(1) == Some(Val::Ret(0)))
   .then_some(made.target)
   .flatten()
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   let found = forward_footer(ix, super::header::message_header(ix)?.child_node)?;
   for at in found.rows.into_iter().chain([found.footer]) {
      super::hookable(ix, at)?;
   }
   Ok(format!("{found:x?}"))
}

#[cfg(test)]
mod tests {
   use super::*;
   use crate::locate::favorite_media::flow::{
      Call,
      Fill,
   };

   const TEXT: usize = 0x5000;
   const CHILD: usize = 0x900;
   const FOOTER: usize = 0x700;

   #[test]
   fn a_row_is_named_after_its_message() {
      let flow = |message: Val, text: usize| {
         let fill = |index, slot, value| {
            Fill {
               index,
               slot,
               value,
               size: 8,
            }
         };
         Flow {
            calls: vec![Call::made(5, 0x100, &[
               Val::Frame(-0x18),
               Val::Addr(text as u64),
               Val::Frame(-0x30),
            ])],
            fills: vec![
               fill(1, -0x40, message),
               fill(3, -0x30, Val::Frame(-0x40)),
               fill(7, -0x30, Val::Imm(0)),
            ],
            ..Flow::default()
         }
      };
      assert!(names_message(&flow(Val::Arg(1), TEXT), &[TEXT]));
      assert!(!names_message(&flow(Val::Arg(0), TEXT), &[TEXT]));
      assert!(!names_message(&flow(Val::Arg(1), TEXT + 1), &[TEXT]));
   }

   #[test]
   fn the_footer_is_made_of_the_source_and_added() {
      let made = || Call::made(3, FOOTER, &[Val::Arg(2), Val::Arg(1), Val::Frame(-0x60)]);
      let add = |to: Val| Call::made(6, CHILD, &[to, Val::Ret(0)]);
      let flow = |calls: Vec<Call>| {
         Flow {
            calls,
            ..Flow::default()
         }
      };
      assert_eq!(
         added(&flow(vec![made(), add(Val::Arg(0))]), CHILD),
         Some(FOOTER)
      );
      assert_eq!(
         added(&flow(vec![made(), add(Val::Arg(0))]), CHILD + 1),
         None
      );
      assert_eq!(added(&flow(vec![made(), add(Val::Arg(1))]), CHILD), None);
      assert_eq!(added(&flow(vec![made()]), CHILD), None);
      assert_eq!(
         added(&flow(vec![made(), add(Val::Arg(0)), made()]), CHILD),
         None
      );
   }
}
