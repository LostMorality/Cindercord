//! What keeps app commands out of the `/` list while a reply is open, for the
//! `commands-while-replying` tweak, and the open reply itself.
//!
//! The message box asks for its pending reply and hands the list's builder
//! whether there is one. With it set, the builder lists only the built-ins
//! that send text:
//!
//! ```text
//! reply = pending(state, channel); list(.., text_only: reply.is_some(), ..)
//! ```
//!
//! Up to 2.0.101652 the flag is one of the builder's arguments. From
//! 2.0.101966 it is a field of the query the builder takes by reference.

use iced_x86::Mnemonic;

use crate::{
   Found,
   index::{
      Index,
      Isa,
      Native,
      Op,
      Reg,
      Step,
      Value,
      flow,
   },
   locate::{
      CodePatch,
      commands::{
         BuiltinSections,
         at_most,
      },
   },
};

/// Which of `browse`'s arguments says the list holds only text commands.
const BROWSE_TEXT_ONLY: usize = 4;
/// The words the detour of a builder taking a query forwards.
pub const QUERY_ARGS: usize = 4;
/// The words the detour of the reply lookup forwards.
const LOOKUP_ARGS: usize = 3;
/// The words the reply store and the pane's way to it take.
const STORE_ARGS: usize = 3;
/// The most bytes of a reply, whose flags come after all it holds that is wider
/// than a byte.
pub const REPLY_MOST: usize = 0x200;
/// How far before the builder's call its caller sets the flag.
const SET_REACH: usize = 24;
/// How far before the flag the reply was looked up.
const LOOKUP_REACH: usize = 24;
/// How far before a call its first argument is taken.
const ARGUMENT_REACH: usize = 8;
/// The message box's list, which asks for the reply before each query.
const CHAT: &str = "discord-desktop-chat/src/chat/autocomplete.rs";
/// How soon after the lookup its caller sets a query's flag from it.
const FLAG_REACH: usize = 4;

/// Where the builder learns that only text commands fit.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub enum TextOnly {
   /// The caller's `setne [sp + slot]`, one byte of which makes it `seto`.
   /// The `cmp reply, -1` before it overflows for no reply Discord has.
   Argument(CodePatch),
   /// The byte at `offset` of the query the builder takes.
   Field {
      builder: usize,
      query:   Query,
      offset:  usize,
   },
}

/// Where a list builder finds its query.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Query {
   pub argument: usize,
   /// The query's place in the closure environment the argument points at,
   /// `None` when the argument points at the query itself.
   pub word:     Option<usize>,
}

/// Discord's lookup of a message box's open reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OpenReply {
   /// `lookup(out, state, channel) -> out`, `out`'s first word `-1` for none.
   pub lookup:  usize,
   pub message: usize,
   pub author:  usize,
}

/// Discord's store of open replies, which every way to open, change or close
/// one goes through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReplyStore {
   /// `set(client, channel: u64, reply: &Reply)`, a reply of plain data whose
   /// first word is `-1` to close the channel's.
   pub set:     usize,
   /// `open(pane: &mut ChatPane, reply: &Reply, cx)`, which sets the reply of
   /// the pane's channel and has it drawn. The pane opens with a word, 1 for
   /// a channel's, and the channel's id.
   pub open:    usize,
   pub message: usize,
   pub author:  usize,
   /// The bytes saying whether the reply pings and whether the reply bar
   /// shows the switch for that.
   pub mention: usize,
   pub toggle:  usize,
}

struct Set {
   patch:  CodePatch,
   lookup: Option<usize>,
}

pub fn text_only(ix: &Index<'_>, sections: &BuiltinSections) -> Found<TextOnly> {
   x86(ix)?;
   argument(ix, sections)?.map_or_else(
      || field(ix, sections),
      |set| Ok(TextOnly::Argument(set.patch)),
   )
}

pub fn open_reply(ix: &Index<'_>, sections: &BuiltinSections) -> Found<OpenReply> {
   x86(ix)?;
   let lookup = argument(ix, sections)?.map_or_else(
      || flagging(ix),
      |set| {
         set.lookup
            .ok_or_else(|| "no lookup gives the reply flag".to_owned())
      },
   )?;
   at_most(ix, lookup, LOOKUP_ARGS, "open reply lookup")?;
   let (_, [message, author]) = written(ix, [b"message_id", b"author_id"])?;
   Ok(OpenReply {
      lookup,
      message,
      author,
   })
}

/// The open reply's serializer and the offsets of `fields` in the reply. JSON
/// never names the struct, so it is the function that writes the one field
/// only a reply has.
fn written<const N: usize>(ix: &Index<'_>, fields: [&[u8]; N]) -> Found<(usize, [usize; N])> {
   let mut found = ix
      .text(b"show_mention_toggle")
      .into_iter()
      .flat_map(|at| ix.flat_loaders(at..at + 1))
      .filter_map(|func| {
         let steps = func.flat_steps();
         let offsets = fields.map(|name| written_field(ix, &steps, name));
         offsets
            .iter()
            .all(Option::is_some)
            .then(|| (func.start, offsets.map(Option::unwrap_or_default)))
      })
      .collect::<Vec<_>>();
   found.sort_unstable();
   found.dedup();
   match found[..] {
      [found] => Ok(found),
      _ => Err(format!("{} layouts for an open reply", found.len())),
   }
}

/// The store of open replies, the reply serializer's caller.
///
/// Of its own callers the chat pane is the only one that calls it twice: for a
/// reply that changes what is drawn and for one that doesn't.
pub fn reply_store(ix: &Index<'_>) -> Found<ReplyStore> {
   x86(ix)?;
   let (serializer, [message, author, mention, toggle]) =
      written(ix, [b"message_id", b"author_id", b"should_mention", b"show_mention_toggle"])?;
   if toggle != mention + 1 || mention < author.max(message) + 8 || toggle >= REPLY_MOST - 8 {
      return Err(format!(
         "a reply's flags at {mention:#x} and {toggle:#x} don't follow its ids"
      ));
   }
   let set = ix.func(serializer)?.callers().one("open reply store")?;
   at_most(ix, set.start, STORE_ARGS, "open reply store")?;
   let twice = set
      .callers()
      .iter()
      .filter(|caller| calls_to(&caller.steps(), set.start).count() == 2)
      .map(|caller| caller.start)
      .collect::<Vec<_>>();
   let [open] = twice[..] else {
      return Err(format!("{} functions set an open reply twice", twice.len()));
   };
   at_most(ix, open, STORE_ARGS, "chat pane's open reply")?;
   Ok(ReplyStore {
      set: set.start,
      open,
      message,
      author,
      mention,
      toggle,
   })
}

/// Field `name`'s offset in what a JSON serializer writes, which takes the
/// struct first and returns its error in a register:
///
/// ```text
/// field(&mut map, name, name_len, &reply.name)
/// ```
fn written_field(ix: &Index<'_>, steps: &[Step], name: &[u8]) -> Option<usize> {
   let [root, key, value] = [0, 1, 3].map(|index| ix.isa.arg(index));
   let (root, key, value) = (root?, key?, value?);
   let kept = steps.iter().find_map(|step| {
      match step.op {
         Op::Move { dst, src } if src == root => Some(dst),
         _ => None,
      }
   })?;
   steps
      .split(|step| matches!(step.op, Op::Call(_)))
      .filter(|window| {
         window.iter().any(|step| {
            matches!(step.op, Op::Addr { reg, target }
               if reg == key && ix.image.read(target, name.len()) == Some(name))
         })
      })
      .find_map(|window| {
         window.iter().find_map(|step| {
            match step.op {
               Op::Offset { reg, base, offset } if reg == value && base == kept => {
                  usize::try_from(offset).ok()
               },
               _ => None,
            }
         })
      })
}

fn x86(ix: &Index<'_>) -> Found<()> {
   if matches!(ix.isa, Isa::X86_64 { .. }) {
      Ok(())
   } else {
      Err("the reply flag is only located on x86-64".into())
   }
}

/// The one caller of a `browse` caller that passes it whether a reply is open.
fn argument(ix: &Index<'_>, sections: &BuiltinSections) -> Found<Option<Set>> {
   let mut sets = Vec::new();
   for builder in ix.func(sections.browse.func)?.callers().iter() {
      for caller in builder.callers().iter() {
         let steps = caller.steps();
         for at in calls_to(&steps, builder.start) {
            sets.extend(set_before(ix, &steps[..at])?);
         }
      }
   }
   match sets.len() {
      0 | 1 => Ok(sets.pop()),
      many => Err(format!("{many} callers set the list's reply flag")),
   }
}

fn calls_to(steps: &[Step], callee: usize) -> impl Iterator<Item = usize> {
   steps
      .iter()
      .enumerate()
      .filter(move |(_, step)| step.op == Op::Call(callee))
      .map(|(at, _)| at)
}

/// `cmp reply, -1; ..; setne [sp + slot]` among the arguments of the call that
/// `steps` leads up to.
fn set_before(ix: &Index<'_>, steps: &[Step]) -> Found<Option<Set>> {
   let from = steps.len().saturating_sub(SET_REACH);
   let mut found = steps
      .iter()
      .enumerate()
      .skip(from)
      .rev()
      .take_while(|(_, step)| !matches!(step.op, Op::Call(_)))
      .filter(|(_, step)| matches!(step.native, Native::X86(Mnemonic::Setne)))
      // `0F 95 44 24 slot`.
      .filter(|(_, step)| ix.image.read(step.at, 4) == Some(&[0x0F, 0x95, 0x44, 0x24]));
   let Some((at, set)) = found.next() else {
      return Ok(None);
   };
   if found.next().is_some() {
      return Err(format!("the call after {:#x} takes two flags", set.at));
   }
   let Some(reply) = steps[..at]
      .iter()
      .rev()
      .take(ARGUMENT_REACH)
      .find_map(|step| {
         match step.op {
            Op::Cmp { reg, value } if missing(value) => Some(reg),
            _ => None,
         }
      })
   else {
      return Ok(None);
   };
   Ok(Some(Set {
      patch:  CodePatch::at(ix, set.at + 1, &[0x90])?,
      lookup: looked_up(ix, &steps[..at], reply),
   }))
}

/// The call that filled the frame slot `reply` was read from.
fn looked_up(ix: &Index<'_>, steps: &[Step], reply: Reg) -> Option<usize> {
   let from = steps.len().saturating_sub(LOOKUP_REACH);
   let (read, slot) = steps
      .iter()
      .enumerate()
      .skip(from)
      .rev()
      .find(|(_, step)| step.writes & 1 << reply != 0)
      .and_then(|(at, step)| {
         match step.op {
            Op::Load { base, offset, .. } if ix.isa.is_frame(base) => Some((at, (base, offset))),
            _ => None,
         }
      })?;
   let (call, callee) = steps[..read]
      .iter()
      .enumerate()
      .rev()
      .find_map(|(at, step)| {
         match step.op {
            Op::Call(callee) => Some((at, callee)),
            _ => None,
         }
      })?;
   fills(ix, &steps[..call], slot).then_some(callee)
}

/// The lookup whose answer the message box puts in a query:
///
/// ```text
/// lookup(&mut slot, ..); cmp slot, -1; setne query.flag
/// ```
fn flagging(ix: &Index<'_>) -> Found<usize> {
   let mut found = Vec::new();
   for func in ix.source(CHAT).iter() {
      let steps = func.steps();
      for (at, step) in steps.iter().enumerate() {
         let Op::Call(callee) = step.op else {
            continue;
         };
         let after = &steps[at + 1..steps.len().min(at + 1 + FLAG_REACH)];
         let Some((tested, slot)) = after.iter().enumerate().find_map(|(at, step)| {
            match step.op {
               Op::CmpMem {
                  base,
                  offset,
                  value,
                  ..
               } if ix.isa.is_frame(base) && missing(value) => Some((at, (base, offset))),
               _ => None,
            }
         }) else {
            continue;
         };
         let set = after
            .get(tested + 1)
            .is_some_and(|step| matches!(step.native, Native::X86(Mnemonic::Setne)));
         if set && fills(ix, &steps[..at], slot) {
            found.push(callee);
         }
      }
   }
   found.sort_unstable();
   found.dedup();
   match found[..] {
      [lookup] => Ok(lookup),
      _ => Err(format!("{} lookups set a query's reply flag", found.len())),
   }
}

/// Whether the call `steps` leads up to returns through the frame's `slot`.
fn fills(ix: &Index<'_>, steps: &[Step], slot: (Reg, isize)) -> bool {
   ix.isa.arg(0).is_some_and(|out| {
      let near = &steps[steps.len().saturating_sub(ARGUMENT_REACH)..];
      let last = near.iter().rev().find(|step| {
         step.writes & 1 << out != 0 || matches!(step.op, Op::Call(_))
      });
      matches!(last.map(|step| step.op), Some(Op::Offset { base, offset, .. })
         if (base, offset) == slot)
   })
}

/// Whether `value` is the first word of no reply.
const fn missing(value: u64) -> bool {
   value == u64::MAX || value == u32::MAX as u64
}

/// The query field every `browse` call of one builder passes on.
fn field(ix: &Index<'_>, sections: &BuiltinSections) -> Found<TextOnly> {
   let browse = sections.browse.func;
   let mut found = Vec::new();
   for builder in ix.func(browse)?.callers().iter() {
      let steps = builder.steps();
      let reads = calls_to(&steps, browse)
         .map(|at| flag_read(ix, &steps[..at]))
         .collect::<Option<Vec<_>>>();
      let Some(reads) = reads else {
         continue;
      };
      let [(_, _, offset), ..] = reads[..] else {
         continue;
      };
      if reads.iter().any(|read| read.2 != offset) {
         continue;
      }
      if let Some(query) = query_in(ix, &steps, &reads) {
         found.push((builder.start, query, offset));
      }
   }
   let [(builder, query, offset)] = found[..] else {
      return Err(format!("{} list builders take a reply flag", found.len()));
   };
   at_most(ix, builder, QUERY_ARGS, "list builder")?;
   Ok(TextOnly::Field {
      builder,
      query,
      offset,
   })
}

/// The load of the flag the `browse` call after `steps` takes: its place, its
/// base and its offset.
fn flag_read(ix: &Index<'_>, steps: &[Step]) -> Option<(usize, Reg, usize)> {
   // Win64's fifth argument sits past its callee's home space.
   let stacked = || {
      steps
         .iter()
         .enumerate()
         .rev()
         .take(ARGUMENT_REACH * 2)
         .find_map(|(at, step)| {
            match step.op {
               Op::Store {
                  value: Value::Reg(reg),
                  base,
                  offset: 0x20,
                  size: 1,
               } if base == ix.isa.sp() => Some((at, reg)),
               _ => None,
            }
         })
   };
   let (at, flag) = ix
      .isa
      .arg(BROWSE_TEXT_ONLY)
      .map_or_else(stacked, |reg| Some((steps.len(), reg)))?;
   let (at, load) = steps[..at]
      .iter()
      .enumerate()
      .rev()
      .find(|(_, step)| step.writes & 1 << flag != 0)?;
   match load.op {
      Op::Load {
         base,
         offset,
         size: 1,
         ..
      } if !ix.isa.is_frame(base) => Some((at, base, usize::try_from(offset).ok()?)),
      _ => None,
   }
}

/// Where the builder finds what every one of `reads` reads from: an argument,
/// or a word of the closure environment that is one.
fn query_in(ix: &Index<'_>, steps: &[Step], reads: &[(usize, Reg, usize)]) -> Option<Query> {
   let from_query = |seeds: &[Vec<flow::Held>]| {
      let holders = holders(ix, steps, seeds);
      reads
         .iter()
         .all(|&(at, base, _)| holders[at].contains(&base))
   };
   (0..QUERY_ARGS).find_map(|argument| {
      let entry = [vec![(ix.isa.arg(argument)?, 0)]];
      if from_query(&entry) {
         return Some(Query {
            argument,
            word: None,
         });
      }
      let environment = holders(ix, steps, &entry);
      steps
         .iter()
         .zip(&environment)
         .enumerate()
         .find_map(|(at, (step, held))| {
            let Op::Load {
               reg,
               base,
               offset,
               size: 8,
            } = step.op
            else {
               return None;
            };
            let word = usize::try_from(offset)
               .ok()
               .filter(|_| held.contains(&base))?;
            let mut seeds = vec![Vec::new(); at + 2];
            seeds[at + 1] = vec![(reg, 0)];
            from_query(&seeds).then_some(Query {
               argument,
               word: Some(word),
            })
         })
   })
}

/// The registers that hold what `seeds` starts with, before each step.
fn holders(ix: &Index<'_>, steps: &[Step], seeds: &[Vec<flow::Held>]) -> Vec<Vec<Reg>> {
   let mut holders = Vec::with_capacity(steps.len());
   // Each read has to be from a holder, so a path the walk lost refuses it.
   let _ = flow::follow_seeds(ix.isa, steps, seeds, |_, held| {
      holders.push(
         held
            .iter()
            .filter(|held| held.1 == 0)
            .map(|held| held.0)
            .collect::<Vec<_>>(),
      );
   });
   holders.resize(steps.len(), Vec::new());
   holders
}
