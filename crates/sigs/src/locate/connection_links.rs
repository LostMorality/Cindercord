//! What a connected account on a profile links to.

use std::collections::BTreeSet;

use crate::{
   Found,
   index::{
      Index,
      Op,
   },
   locate::{
      arg_offset,
      regs_of,
      seeded_steps,
   },
   one,
};

/// `link(out, &account) -> out`, an `Option<String>` that is `None` for a
/// service without pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ConnectionLinks {
   pub func: usize,
}

/// Where an account keeps its service, id and name, a `String` each with its
/// text and length after the capacity.
pub const KIND: usize = 0;
pub const ID: usize = 0x18;
pub const NAME: usize = 0x30;

/// Two services' addresses, each before the id or name written after it.
const PAGES: [&[u8]; 3] = [
   b"https://steamcommunity.com/profiles/\xC0",
   b"https://www.youtube.com/channel/\xC0",
   b"https://open.spotify.com/user/\xC0",
];
/// The page of a website, whose id goes between the two parts as it is.
const WEBSITE: &[u8] = b"\x08https://\xC0\x01/\0";

/// Locates [`ConnectionLinks`]: the one function that writes the pages of
/// [`PAGES`] and a [`WEBSITE`], and reads its account as this says.
pub fn connection_links(ix: &Index<'_>) -> Found<ConnectionLinks> {
   let mut writers = None::<BTreeSet<usize>>;
   for page in PAGES.into_iter().chain([WEBSITE]) {
      // A template's length is the byte before its text.
      let ahead = usize::from(page[0] != WEBSITE[0]);
      let loads = ix
         .text(page)
         .into_iter()
         .flat_map(|at| {
            let start = at - ahead;
            ix.flat_loaders(start..start + 1)
               .iter()
               .map(|func| func.start)
               .collect::<Vec<_>>()
         })
         .collect::<BTreeSet<_>>();
      writers = Some(match writers {
         None => loads,
         Some(known) => known.intersection(&loads).copied().collect(),
      });
   }
   let writers = writers.unwrap_or_default().into_iter().collect::<Vec<_>>();
   let func = one("connection link builder", &writers)?;
   let account = ix.isa.slot_arg(0).ok_or("no argument registers")?;
   let steps = seeded_steps(ix, ix.func(func)?.head(64), &[(account, 0)]);
   let read = steps
      .iter()
      .zip(regs_of(ix, &steps))
      .filter_map(|(step, regs)| {
         match step.op {
            Op::Load {
               base,
               offset,
               size: 8,
               ..
            } => Some(arg_offset(regs[usize::from(base)])? + offset),
            _ => None,
         }
      })
      .collect::<BTreeSet<_>>();
   let texts = [KIND, ID, NAME]
      .into_iter()
      .flat_map(|at| [at + 8, at + 16])
      .map(usize::cast_signed)
      .collect::<BTreeSet<_>>();
   if read != texts {
      return Err(format!("connection link builder: the account is read at {read:x?}"));
   }
   Ok(ConnectionLinks { func })
}
