//! `READY`, which Phoenix's session parses itself, past the gateway registry.

use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
      Op,
      Reg,
      Value,
      flow,
   },
};

/// How many instructions open a READY caller before what tells it apart.
const HEAD: usize = 48;

/// `serde_json::from_slice::<Ready>`, `fn(out, &mut SliceRead)`, the first
/// call of the `READY` handler `ready`. The session's handler and its text
/// parse call it too.
pub fn ready_parse<'ix>(ix: &'ix Index<'ix>, ready: usize) -> Found<Func<'ix>> {
   let first = *ix
      .func(ready)?
      .calls()
      .first()
      .ok_or_else(|| format!("READY handler at {ready:#x} makes no call"))?;
   let parse = ix.func(first)?;
   let callers = parse.callers().len();
   if callers < 3 {
      return Err(format!(
         "READY's first call at {first:#x} has {callers} callers, too few for its parse"
      ));
   }
   Ok(parse)
}

/// `serde_json::from_slice::<ReadySupplemental>`, `fn(out, ptr, len) -> out`.
///
/// It is the `READY_SUPPLEMENTAL` handler's first call, which stores the text
/// it takes into its reader as it opens. Phoenix's session calls it on the
/// gateway frame too and never passes the event through the registry.
pub fn supplemental_text(ix: &Index<'_>, handler: usize) -> Found<usize> {
   let ptr = ix.isa.slot_arg(0).ok_or("no text argument register")?;
   let len = ix.isa.slot_arg(1).ok_or("no length argument register")?;
   let first = *ix
      .func(handler)?
      .calls()
      .first()
      .ok_or_else(|| format!("READY_SUPPLEMENTAL handler at {handler:#x} makes no call"))?;
   if !stores_text(&ix.func(first)?, ptr, len) {
      return Err(format!(
         "READY_SUPPLEMENTAL handler's first call at {first:#x} takes no text"
      ));
   }
   Ok(first)
}

/// The session's READY parse for text under 2 MB, `fn(out, ptr, len) -> out`:
/// the caller of [`ready_parse`] that stores the text it takes into its reader
/// as it opens.
fn ready_text(ix: &Index<'_>, parse: &Func<'_>) -> Found<usize> {
   let ptr = ix.isa.slot_arg(0).ok_or("no text argument register")?;
   let len = ix.isa.slot_arg(1).ok_or("no length argument register")?;
   parse
      .callers()
      .filter(|func| stores_text(func, ptr, len))
      .one("READY text parse")
      .map(|func| func.start)
}

/// The session's READY handler and the gateway frame's text accessor it reads
/// READY's text through.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct ReadySource {
   /// The handler, a future's poll `fn(out, self, cx) -> out` that parses the
   /// text.
   pub handler:  usize,
   /// `fn(&Arc<Frame>) -> &str`. Discord reads READY's text through it again
   /// after the parse to hydrate guilds from the spans the parse recorded.
   pub text:     usize,
   /// A separate text accessor used to check the parsed slice at dispatch.
   pub dispatch: Option<usize>,
}

/// The caller of [`ready_text`] and the call whose result it passes as the
/// text. 101966 walks every READY in steps and parses none whole, which leaves
/// only the handler's own reads.
pub fn ready_source(ix: &Index<'_>, parse: &Func<'_>) -> Found<ReadySource> {
   ready_text(ix, parse).map_or_else(
      |err| walked_source(ix, parse).map_err(|walked| format!("{err}, {walked}")),
      |text| parsed_source(ix, text),
   )
}

/// The handler timing the walk's last step, and the accessor whose length it
/// compares with [`WHOLE_MAX`].
fn walked_source(ix: &Index<'_>, parse: &Func<'_>) -> Found<ReadySource> {
   const FINISH: &[u8] = b"ready.parse_finish";
   /// One past the longest READY that 101652 parses whole.
   const WHOLE_MAX: u64 = 0x20_0001;
   /// Steps from the accessor's return to the compare.
   const NEAR: usize = 4;
   let len = match ix.isa {
      Isa::X86_64 { .. } => 2,
      _ => 1,
   };
   let handler = ix.literal(FINISH).one("READY walk")?;
   let steps = handler.steps();
   let read = steps.iter().enumerate().find_map(|(at, step)| {
      let Op::Call(source) = step.op else {
         return None;
      };
      steps[at + 1..]
         .iter()
         .take(NEAR)
         .any(|step| {
            matches!(step.op, Op::Cmp { reg, value: WHOLE_MAX } if reg == len)
         })
         .then_some(source)
   });
   let text = read.ok_or("READY walk measures no text")?;
   Ok(ReadySource {
      handler: handler.start,
      text,
      dispatch: dispatch_source(ix, parse, text)?,
   })
}

/// The caller of the parse at `text` and the call whose result it passes.
fn parsed_source(ix: &Index<'_>, text: usize) -> Found<ReadySource> {
   let ptr = ix.isa.slot_arg(0).ok_or("no text argument register")?;
   let (handler, text) = crate::only(feeds(ix, text, ptr, None), "READY text source")?;
   Ok(ReadySource {
      handler,
      text,
      dispatch: None,
   })
}

/// The accessor at dispatch, where a caller of `parse` checks both words of the
/// parsed slice against the text it is passed in `r8` and `r9`, unless that is
/// `text` too.
fn dispatch_source(ix: &Index<'_>, parse: &Func<'_>, text: usize) -> Found<Option<usize>> {
   if !matches!(ix.isa, Isa::X86_64 { win64: true }) {
      return Ok(None);
   }
   let mut found = parse
      .callers()
      .iter()
      .flat_map(|caller| feeds(ix, caller.start, 8, Some(9)))
      .map(|(_, source)| source)
      .collect::<Vec<_>>();
   found.sort_unstable();
   found.dedup();
   let source = crate::only(found, "READY dispatch text")?;
   Ok((source != text).then_some(source))
}

/// Callers passing the previous call's result as the text at `target`.
fn feeds(ix: &Index<'_>, target: usize, ptr: Reg, len: Option<Reg>) -> Vec<(usize, usize)> {
   let ret = ix.isa.ret();
   let mut found = Vec::new();
   for site in ix.call_sites(target) {
      let Some(caller) = ix.function(site) else {
         continue;
      };
      let steps = caller.steps();
      let Some(at) = steps.iter().position(|step| step.at == site) else {
         continue;
      };
      let Some(call) = steps[..at].iter().rposition(flow::calls) else {
         continue;
      };
      let Op::Call(source) = steps[call].op else {
         continue;
      };
      let fed = |from, to| {
         let mut passed = false;
         flow::follow(ix.isa, &steps[call + 1..=at], from, |step, holds| {
            if step.at == site {
               passed = holds(to);
            }
         });
         passed
      };
      if fed(ret, ptr) && len.is_none_or(|reg| fed(2, reg)) {
         found.push((caller.start, source));
      }
   }
   found
}

/// Whether `func` stores `ptr` and `len` as it got them to adjacent words.
fn stores_text(func: &Func<'_>, ptr: Reg, len: Reg) -> bool {
   let mut live = 1_u32 << ptr | 1 << len;
   let mut stored = Vec::<(Reg, Reg, isize)>::new();
   for step in func.head(HEAD) {
      let mut store = |value: Reg, base: Reg, offset: isize| {
         if live & 1 << value != 0 {
            stored.push((value, base, offset));
         }
      };
      match step.op {
         Op::Store {
            value: Value::Reg(value),
            base,
            offset,
            size: 8,
         } => store(value, base, offset),
         Op::StorePair {
            values: [first, second],
            base,
            offset,
            size: 8,
         } => {
            store(first, base, offset);
            store(second, base, offset + 8);
         },
         _ => {},
      }
      live &= !step.writes;
   }
   stored
      .iter()
      .any(|&(value, base, offset)| value == ptr && stored.contains(&(len, base, offset + 8)))
}
