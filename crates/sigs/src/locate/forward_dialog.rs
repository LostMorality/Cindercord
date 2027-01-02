//! What opens the forward dialog, whatever the forward was asked with.
//!
//! Eleven functions of `forwarding/open.rs` end in one that takes `(state, 1,
//! channel, &subject, source, source_len, &Option<Message>, client, app)`. The
//! subject is a tag and a message's ID, or a tag, two lists of what was picked
//! to forward of a message and its ID, or a tag of something else. The media
//! viewer's opener is the one with a panic location in that file, and picks. The
//! one of whole messages is among the other callers.

use crate::{
   Found,
   index::{
      Index,
      Isa,
      Op,
      Step,
      Value,
   },
};

const SOURCE: &str = "forwarding/open.rs";
/// The tag of a whole message, whose ID follows it.
pub const MESSAGE: u64 = 0x8000_0000_0000_0000;
/// The tag of some of a message, whose ID follows the lists.
pub const PICKED: u64 = 0x8000_0000_0000_0001;
/// The openers that call it, of which most builds have eleven.
const CALLERS: std::ops::RangeInclusive<usize> = 6..=24;
/// The registers of the subject, `r9`, and of whether there is a channel.
const SUBJECT: u8 = 9;
const CHANNEL: u8 = 2;
/// A tag and two lists, right after which the ID is.
const LISTS: isize = 8 + 2 * 24;
/// How far ahead of the call the subject is put together.
const REACH: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct Opener {
   pub func:   usize,
   /// Where in a subject with lists the message's ID is.
   pub picked: usize,
}

/// Whether `ahead` of a call puts a subject with `tag` together that has
/// something at `offset`.
fn makes(ahead: &[Step], tag: u64, offset: isize) -> bool {
   let stores = |offset: isize| {
      ahead.iter().any(|step| {
         matches!(step.op, Op::Store { value: Value::Reg(_), base: SUBJECT, offset: to, size: 8 } if to == offset)
      })
   };
   ahead
      .iter()
      .any(|step| matches!(step.op, Op::Imm { value, .. } if value == tag))
      && ahead
         .iter()
         .any(|step| matches!(step.op, Op::Imm { reg: CHANNEL, value: 1 }))
      && stores(0)
      && stores(offset)
}

pub fn opener(ix: &Index<'_>) -> Found<Opener> {
   if !matches!(ix.isa, Isa::X86_64 { .. })
      || ix.image.format != phoenix_hook::image::Format::Pe
   {
      return Err("the forward dialog's opener is only located on Windows x86-64".into());
   }
   let viewer = ix.source(SOURCE).one("forward opener of the media viewer")?;
   let steps = viewer.steps();
   let (at, func) = steps
      .iter()
      .enumerate()
      .rev()
      .find_map(|(at, step)| {
         match step.op {
            Op::Call(target) => Some((at, target)),
            _ => None,
         }
      })
      .ok_or("the media viewer's forward opener calls nothing")?;
   if !makes(&steps[at.saturating_sub(REACH)..at], PICKED, LISTS) {
      return Err("the media viewer's forward opener puts together no such subject".into());
   }
   let callers = ix
      .function(func)
      .filter(|found| found.start == func)
      .ok_or_else(|| format!("{func:#x} is no function"))?
      .callers();
   let count = callers.iter().count();
   if !CALLERS.contains(&count) {
      return Err(format!("{func:#x} opens forwards from {count} places"));
   }
   callers
      .filter(|caller| {
         let steps = caller.steps();
         steps
            .iter()
            .position(|step| step.op == Op::Call(func))
            .is_some_and(|at| makes(&steps[at.saturating_sub(REACH)..at], MESSAGE, 8))
      })
      .one("forward opener of whole messages")?;
   Ok(Opener {
      func,
      picked: LISTS.unsigned_abs(),
   })
}
