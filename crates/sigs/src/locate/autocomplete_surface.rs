//! Where the message box's autocomplete popup (slash commands, mentions,
//! channels and emoji) fills its surface, for `autocomplete_floor`.
//!
//! The popup's builder names its two boxes `autocomplete-layer` and
//! `autocomplete-surface`, then fills the surface with a color it reads from
//! Mana's theme: `surface.bg(theme.color)`, the color passed by value. Some
//! builds hold the builder twice, once for each kind of list.
//!
//! The chat's own message box (and the box for editing a message) draws its
//! popup without those names, in functions compiled from the chat's
//! `autocomplete.rs`. They read the same field of the theme and hand it to
//! `div.bg(color)`, which takes the `div` by value and returns another. The
//! list of slash commands, with its column of apps, fills another kind of
//! `div` than the plain lists do, through a function of its own.

use std::collections::BTreeSet;

use crate::{
   Found,
   index::{
      Index,
      Isa,
      Op,
      Reg,
      Step,
   },
};

/// Most instructions between the color's read and the call that takes it.
const NEAR: usize = 8;

/// The chat's file that draws the popup over its message boxes.
const CHAT: &str = "discord-desktop-chat/src/chat/autocomplete.rs";

/// Most fills the chat's popups can have.
pub const MOST_CHAT: usize = 6;

/// Every call that fills an autocomplete popup.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Fills {
   /// Calls to `fn(surface, color: u32) -> surface`, one in each copy of the
   /// named popup's builder, all to the same function.
   pub named: Vec<usize>,
   /// Calls to `fn(out, div, color: u32) -> out` in the chat's popups, one
   /// function for each kind of `div`. At most [`MOST_CHAT`].
   pub chat:  Vec<usize>,
}

/// One fill: the call, the function it calls and the color's place in the
/// theme.
struct Fill {
   site:   usize,
   target: usize,
   field:  isize,
}

pub fn fills(ix: &Index<'_>) -> Found<Fills> {
   if ix.isa == Isa::Aarch64 {
      return Err("arm64 not supported yet".to_owned());
   }
   let color = ix.isa.arg(1).ok_or("no second argument register")?;
   let named: Vec<Fill> = ix
      .literal(b"autocomplete-surface")
      .and(&ix.literal(b"autocomplete-layer"))
      .iter()
      .flat_map(|popup| calls(ix, &popup.steps(), color))
      .collect();
   one_target(&named, "autocomplete popup fill")?;
   let fields: BTreeSet<_> = named.iter().map(|fill| fill.field).collect();
   let field = crate::only(fields.into_iter().collect(), "autocomplete popup color")?;

   let color = ix.isa.arg(2).ok_or("no third argument register")?;
   let chat: Vec<Fill> = ix
      .source(CHAT)
      .iter()
      .flat_map(|popup| calls(ix, &popup.steps(), color))
      .filter(|fill| fill.field == field)
      .collect();
   // Newer builds draw every popup through the named builder.
   if chat.len() > MOST_CHAT {
      return Err(format!("{} chat autocomplete popup fills", chat.len()));
   }
   let sites = |fills: Vec<Fill>| fills.into_iter().map(|fill| fill.site).collect();
   Ok(Fills { named: sites(named), chat: sites(chat) })
}

/// Fails unless every fill calls the same function.
fn one_target(fills: &[Fill], what: &str) -> Found<usize> {
   let targets: BTreeSet<_> = fills.iter().map(|fill| fill.target).collect();
   crate::only(targets.into_iter().collect(), what)
}

/// The calls in `steps` right after a four byte field is read into `color`,
/// each with its target.
fn calls(ix: &Index<'_>, steps: &[Step], color: Reg) -> Vec<Fill> {
   steps
      .iter()
      .enumerate()
      .filter_map(|(at, step)| {
         let field = match step.op {
            Op::Load { reg, size: 4, offset, .. } if reg == color && offset != 0 => offset,
            _ => return None,
         };
         let call = steps[at + 1..]
            .iter()
            .take(NEAR)
            .find(|next| matches!(next.op, Op::Call(_)) || next.writes & 1 << color != 0)?;
         match call.op {
            Op::Call(target) if super::rows::hookable(ix, call) => Some(Fill {
               site: call.at,
               target,
               field,
            }),
            _ => None,
         }
      })
      .collect()
}
