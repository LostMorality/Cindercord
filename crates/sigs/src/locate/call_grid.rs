//! What shows a call as a grid again when its big stream is clicked, see
//! `runtime-desktop/src/call_grid.rs`.

use serde::{
   Deserialize,
   Serialize,
};

use crate::{
   index::{
      Func,
      Funcs,
      Index,
      Op,
      Reg,
      Step,
      Value,
      flow,
   },
   locate::{
      Found,
      user_panel::funcs_loading,
   },
};

/// The op `set_focused_stream` runs, packed in one literal with its siblings.
const FOCUS_OP: &[u8] = b"focus stream";
/// The op `open_stream` joins the stream's channel with.
const JOIN_OP: &[u8] = b"join voice";
/// The tile clicks Discord has, each with its own `open_stream`.
pub const CLICKS: usize = 3;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallGrid {
   /// `(key: &mut String, multiple: bool, ..)`, each `open_stream` with what
   /// it runs afterwards. They return nothing.
   pub clicks: [usize; CLICKS],
   /// `set_focused_stream(key: &mut Option<String>, &mut App)`.
   pub focus:  usize,
   /// `(out, &Client, channel: u64) -> Focus`: what a call shows big, picked
   /// by Discord while nobody chose.
   pub shown:  usize,
   /// `(&Client, channel: u64) -> bool`: shows a call as a grid until someone
   /// chooses again, whether what changed.
   pub grid:   usize,
}

pub fn call_grid(ix: &Index<'_>) -> Found<CallGrid> {
   let focus = funcs_loading(ix, FOCUS_OP).one("set_focused_stream")?;
   let open = funcs_loading(ix, JOIN_OP).and(&focus.callers());
   let clicks = open
      .callers()
      .iter()
      .map(|func| func.start)
      .collect::<Vec<usize>>()
      .try_into()
      .map_err(|clicks: Vec<usize>| format!("{} functions open a stream tile", clicks.len()))?;
   if !reads_none(ix, &focus) {
      return Err("set_focused_stream tells no stream another way".to_owned());
   }
   let big = shown(ix, &open)?;
   Ok(CallGrid {
      clicks,
      focus: focus.start,
      shown: big.start,
      grid: grid(ix, &big)?.start,
   })
}

/// Whether `focus` compares the first word of its key with the all ones that
/// stand for `None`, which the detour reads too.
fn reads_none(ix: &Index<'_>, focus: &Func<'_>) -> bool {
   const NONE: u64 = u64::MAX;
   let Some(key) = ix.isa.arg(0) else {
      return false;
   };
   let mut first_words: Vec<Reg> = Vec::new();
   let mut reads = false;
   flow::follow(ix.isa, &focus.steps(), key, |step, held| {
      match step.op {
         Op::CmpMem {
            base,
            offset: 0,
            size: 8,
            value: NONE,
         } => reads |= held(base),
         Op::Cmp { reg, value: NONE } => reads |= first_words.contains(&reg),
         _ => {},
      }
      first_words.retain(|&reg| !overwrites(ix, step, reg));
      match step.op {
         Op::Load {
            reg,
            base,
            offset: 0,
            size: 8,
         } if held(base) => first_words.push(reg),
         Op::LoadPair {
            regs: [reg, _],
            base,
            offset: 0,
            size: 8,
         } if held(base) => {
            first_words.push(reg);
         },
         _ => {},
      }
   });
   reads
}

/// Whether `reg` holds something else after `step`.
const fn overwrites(ix: &Index<'_>, step: &Step, reg: Reg) -> bool {
   let bit = 1 << reg;
   step.writes & bit != 0 || (flow::calls(step) && ix.isa.caller_saved() & bit != 0)
}

/// Every `open_stream` reads what is big through one small getter, whose only
/// call into the voice API is this.
fn shown<'ix>(ix: &'ix Index<'ix>, open: &Funcs<'ix>) -> Found<Func<'ix>> {
   let api = ix.source("crates/api/src/voice.rs");
   let first = open.iter().next().ok_or("nothing opens a stream tile")?;
   let shared = first
      .calls()
      .into_iter()
      .filter(|&callee| open.iter().all(|func| func.calls().contains(&callee)))
      .filter_map(|callee| ix.function(callee));
   ix.funcs(
      shared
         .flat_map(|getter| getter.calls())
         .filter(|&callee| api.iter().any(|func| func.start == callee)),
   )
   .one("what a call shows big")
}

/// A second click on the person shown big reads what is big and shows the grid,
/// which notes the channel twice side by side: as the call nothing is picked
/// for, and as the one of the person chosen, who is nobody.
fn grid<'ix>(ix: &'ix Index<'ix>, shown: &Func<'ix>) -> Found<Func<'ix>> {
   let callees = shown
      .callers()
      .iter()
      .flat_map(Func::calls)
      .collect::<Vec<_>>();
   ix.funcs(callees)
      .filter(|func| keeps_twice(ix, func, 1))
      .one("what shows a call as a grid")
}

/// Whether `func` stores its argument `nth` in two words side by side, through
/// one base register left alone in between.
fn keeps_twice(ix: &Index<'_>, func: &Func<'_>, nth: usize) -> bool {
   const WORD: isize = 8;
   let Some(entry) = ix.isa.arg(nth) else {
      return false;
   };
   let mut kept: Vec<(Reg, isize)> = Vec::new();
   let mut twice = false;
   flow::follow(ix.isa, &func.steps(), entry, |step, held| {
      let (base, words) = match step.op {
         Op::Store { value: Value::Reg(value), base, offset, size: 8 } => {
            (base, [Some((value, offset)), None])
         },
         Op::StorePair { values: [first, second], base, offset, size: 8 } => {
            (base, [Some((first, offset)), Some((second, offset + WORD))])
         },
         _ => (0, [None, None]),
      };
      for (value, offset) in words.into_iter().flatten() {
         if held(value) {
            twice |= [offset - WORD, offset + WORD]
               .iter()
               .any(|&beside| kept.contains(&(base, beside)));
            kept.push((base, offset));
         }
      }
      kept.retain(|&(base, _)| !overwrites(ix, step, base));
   });
   twice
}
