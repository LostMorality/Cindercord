//! What a name is drawn from: the text a message header, a reply and a member
//! row take, the APP tag after an author, and the tooltip any node can have.

use crate::{
   Found,
   index::{
      Func,
      Index,
      Op,
      Reg,
      Step,
      Value,
      flow,
   },
   locate::header::MessageHeader,
   one,
   only,
};

/// How long the pointer rests on a message's time before its tooltip shows.
const TIME_DELAY_NANOS: u64 = 750_000_000;
/// The app tag's element id template in a header, and in a reply.
const HEADER_APP_TAG: &[u8] = b"\x0fheader-app-tag-\xc0\x00";
const REPLY_APP_TAG: &[u8] = b"\x0ereply-app-tag-\xc0\x00";
/// The element id template of the author's name in a reply.
const REPLY_NAME: &[u8] = b"\x0breply-name-\xc0\x00";
/// Where an `Arc<str>` keeps its text, after its two counts.
const ARC_TEXT: isize = 0x10;

/// Locates `tooltip(node, &text, placement: u8, delay_secs: u64, delay_nanos:
/// u32) -> node`, moving the 24-byte `SmolStr` in.
///
/// A header gives its time a tooltip through a wrapper that adds the delay,
/// the one place of a header builder that names 750 ms.
pub fn node_tooltip(ix: &Index<'_>, header: &MessageHeader) -> Found<usize> {
   let mut found = Vec::new();
   for builder in builders(header) {
      let builder = ix.func(builder)?;
      let mut near = builder.calls();
      // The wrapper is short enough on arm64 to pass for an outlined stub,
      // which `calls` looks through.
      near.extend(builder.steps().iter().filter_map(|step| {
         match step.op {
            Op::Call(target) => Some(target),
            _ => None,
         }
      }));
      near.sort_unstable();
      near.dedup();
      let near = near.into_iter().filter_map(|start| ix.func(start).ok());
      for func in near.chain([ix.func(builder.start)?]) {
         found.extend(delayed(&func));
      }
   }
   found.sort_unstable();
   found.dedup();
   only(found, "a header time's tooltip")
}

/// The functions `func` hands the time's delay, right before each call.
fn delayed(func: &Func<'_>) -> Vec<usize> {
   const REACH: usize = 12;
   let steps = func.steps();
   let after = |at: usize| {
      steps[at..]
         .iter()
         .take(REACH)
         .find(|step| flow::calls(step) || matches!(step.op, Op::Jump(_)))
         .and_then(|step| {
            match step.op {
               Op::Jump(target) => Some(target),
               _ => func.callee(step),
            }
         })
   };
   steps
      .iter()
      .enumerate()
      .filter(|(_, step)| {
         matches!(
            step.op,
            Op::Imm {
               value: TIME_DELAY_NANOS,
               ..
            } | Op::Store {
               value: Value::Imm(TIME_DELAY_NANOS),
               ..
            }
         )
      })
      .filter_map(|(at, _)| after(at))
      .collect()
}

fn builders(header: &MessageHeader) -> Vec<usize> {
   let mut builders = header
      .sites
      .iter()
      .map(|site| site.builder)
      .collect::<Vec<_>>();
   builders.sort_unstable();
   builders.dedup();
   builders
}

/// The calls making the APP tag after an author's name.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HeaderTag {
   /// One call per header builder, each to `tag`.
   pub sites: Vec<usize>,
   /// `tag(kind: u8, verified: u8, &theme) -> node`.
   pub tag:   usize,
}

/// Locates [`HeaderTag`]: each header builder makes the tag with the last
/// call before it loads the tag's id template.
pub fn header_tag(ix: &Index<'_>) -> Found<HeaderTag> {
   let anchor = one("header-app-tag template", &ix.text(HEADER_APP_TAG))?;
   let mut sites = Vec::new();
   let mut tags = Vec::new();
   for builder in ix.flat_loaders(anchor..anchor + 1).iter() {
      let steps = builder.flat_steps();
      let at = template(&steps, anchor).ok_or("the app tag template's load was not found")?;
      let call = steps[..at]
         .iter()
         .rev()
         .find(|step| flow::calls(step))
         .ok_or("nothing is called before the app tag's id")?;
      tags.push(
         builder
            .callee(call)
            .ok_or("the app tag is made through a pointer")?,
      );
      sites.push(call.at);
   }
   tags.sort_unstable();
   tags.dedup();
   Ok(HeaderTag {
      sites,
      tag: only(tags, "the app tag's maker")?,
   })
}

fn template(steps: &[Step], anchor: usize) -> Option<usize> {
   steps
      .iter()
      .position(|step| matches!(step.op, Op::Addr { target, .. } if target == anchor))
}

/// Whether header name producer `func` takes the name as an `Arc<str>` it
/// owns, in its second and third arguments.
///
/// It hands the text and its length to its first call, then gives the `Arc`
/// up or keeps it in a `SmolStr`. ELF builds leave all that to a function
/// called with both.
pub fn takes_name(ix: &Index<'_>, func: usize) -> Found<bool> {
   let (Some(arc), Some(len)) = (ix.isa.arg(1), ix.isa.arg(2)) else {
      return Ok(false);
   };
   Ok(consumes(ix, func, arc, len)? || {
      let into = ix.func(func)?;
      let steps = into.flat_steps();
      let call = steps
         .iter()
         .find(|step| flow::calls(step))
         .and_then(|call| Some((call.at, into.callee(call)?)));
      match call {
         Some((at, callee)) => {
            match (passed(ix, &steps, arc, at), passed(ix, &steps, len, at)) {
               (Some(arc), Some(len)) => consumes(ix, callee, arc, len)?,
               _ => false,
            }
         },
         None => false,
      }
   })
}

/// The argument register that holds what came in as `entry` at the call `at`.
fn passed(ix: &Index<'_>, steps: &[Step], entry: Reg, at: usize) -> Option<Reg> {
   let mut found = None;
   flow::follow(ix.isa, steps, entry, |step, holds| {
      if step.at == at {
         found = (0..4).filter_map(|n| ix.isa.arg(n)).find(|&reg| holds(reg));
      }
   });
   found
}

fn consumes(ix: &Index<'_>, func: usize, arc: Reg, len: Reg) -> Found<bool> {
   const REACH: usize = 48;
   /// A `SmolStr`'s first byte when it holds an `Arc<str>`.
   const SHARED: u64 = 0x19;
   let steps = ix.func(func)?.flat_steps();
   let steps = &steps[..steps.len().min(REACH)];
   let Some(call_at) = steps
      .iter()
      .find(|step| flow::calls(step))
      .map(|step| step.at)
   else {
      return Ok(false);
   };
   let mut text = false;
   let _ = flow::follow_any(ix.isa, steps, arc, |step, held| {
      if step.at == call_at {
         text = (0..4)
            .filter_map(|n| ix.isa.arg(n))
            .any(|reg| held(reg).contains(&ARC_TEXT));
      }
   });
   let sized = passed(ix, steps, len, call_at).is_some();
   let mut kept = false;
   flow::follow(ix.isa, steps, arc, |step, holds| {
      kept |= match step.op {
         Op::Atomic { base, offset: 0 } => holds(base),
         Op::Store {
            value: Value::Imm(SHARED),
            size: 1,
            ..
         } => true,
         _ => false,
      };
   });
   Ok(text && sized && kept)
}

/// The memory `step` copies into a vector register, `(base, offset, bytes)`.
fn vector_load(step: &Step) -> Option<(Reg, isize, isize)> {
   if let Op::VecLoad {
      base, offset, size, ..
   } = step.op
   {
      return Some((base, offset, isize::from(size)));
   }
   let read = step.untraced_load?;
   let (offset, size) = read.span?;
   Some((read.base, offset, size))
}

/// How a member row's name builder takes the name and its color.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MemberArgs {
   /// The second argument is the address of the name's 24-byte `SmolStr`.
   pub name:  bool,
   /// The fourth is the address of its `Option<Hsla>`: a `u32` tag, then four
   /// `f32`s.
   pub color: bool,
}

/// Locates [`MemberArgs`] of name builder `func`, whose reads of either ELF
/// builds leave to a function it hands the address to.
pub fn member_args(ix: &Index<'_>, func: usize) -> Found<MemberArgs> {
   let (Some(name), Some(color)) = (ix.isa.arg(1), ix.isa.arg(3)) else {
      return Err("no argument registers".to_owned());
   };
   both(
      reads_all(ix, func, name, &[(0, 1), (0, 16), (0x10, 8)], true),
      reads_all(ix, func, color, &[(0, 4), (4, 16)], true),
   )
}

/// What was proven of either argument, or why neither could be.
fn both(name: Found<bool>, color: Found<bool>) -> Found<MemberArgs> {
   match (name, color) {
      (Err(err), Ok(false) | Err(_)) | (Ok(false), Err(err)) => Err(err),
      (name, color) => {
         Ok(MemberArgs {
            name:  name.unwrap_or(false),
            color: color.unwrap_or(false),
         })
      },
   }
}

/// Whether `func` reads every `(offset, size)` of `wanted` off the address it
/// gets in `entry`, or with `deeper` one function it hands that address to.
/// Fails when none does and one of those could not be read.
fn reads_all(
   ix: &Index<'_>,
   func: usize,
   entry: Reg,
   wanted: &[(isize, isize)],
   deeper: bool,
) -> Found<bool> {
   let func = ix.func(func)?;
   let steps = func.flat_steps();
   let mut reads = Vec::new();
   let mut handed = Vec::new();
   flow::follow(ix.isa, &steps, entry, |step, holds| {
      if flow::calls(step) {
         let reg = (0..4).filter_map(|n| ix.isa.arg(n)).find(|&reg| holds(reg));
         handed.extend(reg.and_then(|reg| Some((func.callee(step)?, reg))));
         return;
      }
      let (base, offset, size) = match step.op {
         Op::Load {
            base, offset, size, ..
         }
         | Op::CmpMem {
            base, offset, size, ..
         } => (base, offset, isize::from(size)),
         _ => {
            match vector_load(step) {
               Some(read) => read,
               None => return,
            }
         },
      };
      if holds(base) {
         reads.push((offset, size));
      }
   });
   if wanted.iter().all(|read| reads.contains(read)) {
      return Ok(true);
   }
   let mut failed = None;
   for (callee, reg) in handed.into_iter().filter(|_| deeper) {
      match reads_all(ix, callee, reg, wanted, false) {
         Ok(true) => return Ok(true),
         Ok(false) => {},
         Err(err) => failed = Some(err),
      }
   }
   failed.map_or(Ok(false), Err)
}

/// The line over a reply naming who it answers, and where the props it takes
/// as its second argument keep them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReplyName {
   pub func:  usize,
   /// The author's `Option<u64>` id: a tag, `1` when there is one, then the id.
   pub user:  usize,
   /// The author's name, an `Option<String>` whose capacity is -1 for none.
   pub name:  usize,
   /// Its color, an `Option<Hsla>` as [`MemberArgs::color`] has it.
   pub color: usize,
}

/// Locates [`ReplyName`].
///
/// The builder tests the name against none and keeps its address right before
/// it makes the APP tag, tests the id's tag and loads the id right before it
/// names the element, and copies the color out in a vector and a word.
pub fn reply_name(ix: &Index<'_>) -> Found<ReplyName> {
   /// How many steps before the name's template its author is read.
   const USER_REACH: usize = 200;
   let tag = one("reply-app-tag template", &ix.text(REPLY_APP_TAG))?;
   let name = one("reply-name template", &ix.text(REPLY_NAME))?;
   let func = ix
      .flat_loaders(tag..tag + 1)
      .and(&ix.flat_loaders(name..name + 1))
      .one("the reply builder")?;
   super::entry_hookable(ix, func.start)?;
   let props = ix.isa.arg(1).ok_or("no second argument register")?;
   let steps = func.flat_steps();
   let tag_at = template(&steps, tag).ok_or("the reply's app tag was not found")?;
   let name_at = template(&steps, name).ok_or("the reply's name was not found")?;
   let mut at = 0;
   let mut none = Vec::new();
   let mut kept = Vec::new();
   let mut tested = Vec::new();
   let mut users = Vec::new();
   let mut vectors = Vec::new();
   let mut words = Vec::new();
   flow::follow(ix.isa, &steps, props, |step, holds| {
      let index = at;
      at += 1;
      if let Some((base, offset, 16)) = vector_load(step)
         && holds(base)
      {
         vectors.push(offset);
      }
      match step.op {
         Op::CmpMem {
            base,
            offset,
            size,
            value,
         } if holds(base) => {
            if size == 8 && value == u64::MAX {
               none.push(offset);
            }
            if value == 0 || value == 1 {
               tested.push((index, offset));
            }
         },
         Op::Offset { base, offset, .. }
            if index < tag_at && holds(base) && none.contains(&offset) =>
         {
            kept.push(offset);
         },
         Op::Load {
            base,
            offset,
            size: 8,
            ..
         } if holds(base)
            && (name_at.saturating_sub(USER_REACH)..name_at).contains(&index)
            && tested
               .iter()
               .any(|&(test, tag)| tag + 8 == offset && test + USER_REACH > index) =>
         {
            users.push(offset - 8);
         },
         Op::Load {
            base,
            offset,
            size: 4,
            ..
         } if holds(base) => words.push(offset),
         _ => {},
      }
   });
   let colors = vectors
      .into_iter()
      .filter(|offset| words.contains(&(offset + 16)))
      .collect::<Vec<_>>();
   let field = |offsets: Vec<isize>, what: &str| {
      let what = format!("the reply's {what}");
      usize::try_from(only(offsets, &what)?).map_err(|_| format!("{what} is before its props"))
   };
   Ok(ReplyName {
      func:  func.start,
      user:  field(users, "author")?,
      name:  field(kept, "name")?,
      color: field(colors, "name color")?,
   })
}

#[cfg(test)]
mod tests {
   use super::both;

   #[test]
   fn a_function_that_cannot_be_read_fails_only_where_nothing_is_proven() {
      let failed = || Err("unread".to_owned());
      assert!(both(failed(), Ok(false)).is_err());
      assert!(both(Ok(false), failed()).is_err());
      let args = both(Ok(true), failed()).expect("the name is proven");
      assert!(args.name && !args.color);
      let args = both(Ok(false), Ok(false)).expect("both were read");
      assert!(!args.name && !args.color);
   }
}
