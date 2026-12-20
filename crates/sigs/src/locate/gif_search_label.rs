//! The GIF picker's "Search Klipy" line, which the `gif-search-tenor` and
//! `gif-search-giphy` tweaks rename after the provider a plugin serves GIFs
//! from.
//!
//! Discord builds the line in a small function of its own,
//! `fn(out: &mut Message) -> out`, which hands the shared intl lookup the key
//! `SEARCH_KLIPY`, its hash and the English line as the fallback:
//!
//! ```text
//! fallback = { "Search Klipy", 12, 1, 0 }
//! lookup(out, "SEARCH_KLIPY", 12, hash, &fallback)
//! return out
//! ```
//!
//! The lookup returns a plain translation as one variant, its tag byte
//! followed by the text's `&'static str`. It is the only tag byte the lookup
//! stores itself; the parsed messages come back from other functions whole.

use crate::{
   Found,
   index::{
      Index,
      Isa,
      Op,
      Value,
   },
};

const KEY: &[u8] = b"SEARCH_KLIPY";
/// What the fallback names, the word the tweaks replace.
const NAME: &[u8] = b"Klipy";
/// The message function only sets up the lookup's arguments.
const MAX_MESSAGE: usize = 0x80;
/// The lookup is shared by every translated line.
const MIN_LOOKUPS: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GifSearchLabel {
   /// `fn(out: &mut Message) -> out`, building the "Search Klipy" line.
   pub message: usize,
   /// The tag byte of a `Message` holding a plain `&'static str` at `+8`.
   pub plain:   u8,
}

pub fn gif_search_label(ix: &Index<'_>) -> Found<GifSearchLabel> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the GIF search line has an x86-64 locator only".to_owned());
   }
   let mut messages = ix
      .text(KEY)
      .into_iter()
      .flat_map(|at| ix.loads_of(at..at + 1))
      .filter_map(|(site, _)| ix.function(site))
      .filter(|func| func.size() <= MAX_MESSAGE && func.calls().len() == 1)
      .map(|func| func.start)
      .collect::<Vec<_>>();
   messages.sort_unstable();
   messages.dedup();
   let message = ix.func(crate::one("the Search Klipy message", &messages)?)?;
   let names_klipy = message.steps().iter().any(|step| {
      matches!(step.op, Op::Addr { target, .. }
      if ix.image.read(target, NAME.len() + 7).is_some_and(|text| {
         text.windows(NAME.len()).any(|window| window == NAME)
      }))
   });
   if !names_klipy {
      return Err(format!(
         "{:#x} loads {} without a fallback naming Klipy",
         message.start,
         String::from_utf8_lossy(KEY)
      ));
   }
   Ok(GifSearchLabel {
      message: message.start,
      plain:   plain_tag(ix, message.calls()[0])?,
   })
}

/// The tag byte of a plain text `Message`, from the intl lookup at `lookup`.
pub(super) fn plain_tag(ix: &Index<'_>, lookup: usize) -> Found<u8> {
   let callers = ix.call_sites(lookup).len();
   if callers < MIN_LOOKUPS {
      return Err(format!(
         "{lookup:#x} has {callers} callers, too few for the intl lookup"
      ));
   }
   let mut tags = ix
      .func(lookup)?
      .steps()
      .iter()
      .filter_map(|step| {
         match step.op {
            Op::Store {
               value: Value::Imm(value),
               size: 1,
               ..
            } => u8::try_from(value).ok(),
            _ => None,
         }
      })
      // The unwind state's own flag byte.
      .filter(|&tag| tag > 1)
      .collect::<Vec<_>>();
   tags.sort_unstable();
   tags.dedup();
   crate::one("the intl lookup's plain text tag", &tags)
}
