//! Locates the row of buttons on the card of a file waiting to be sent.
//!
//! The row's builder takes the upload's id, adds the spoiler, edit and remove
//! buttons through one function and names the row:
//!
//! ```text
//! bar(out, upload, spoiler, editable, clip, ..) {
//!    if editable { row = add(row, button("tile-spoiler")); row = add(row, button("tile-modify")) }
//!    row = add(row, button("tile-remove")); out = row.id("tile-action-bar")
//! }
//! ```
//!
//! Builds hold a copy for each kind of card. All call the one `add`.

use std::collections::BTreeMap;

use iced_x86::{
   Decoder,
   DecoderOptions,
   Mnemonic,
   OpKind,
};

use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
      Native,
      Op,
      Step,
      flow,
   },
   locate::{
      commands::at_most,
      framed_steps,
      stack_arg,
   },
};

const BAR: &[u8] = b"tile-action-bar";
const SPOILER: &[u8] = b"tile-spoiler";
/// The words a detour of the row's builder forwards.
pub const BAR_ARGS: usize = 8;
/// Which of them says the file is a clip.
pub const CLIP_ARG: usize = 4;
/// The bytes of a button: its element id, label, handler, icon and flags.
pub const BUTTON: usize = 0x58;
/// The largest row the detour has room for.
pub const ROW_MOST: usize = 0x400;
/// The buttons a row has at most, each added by its own call.
const BUTTONS: usize = 3;

/// The builders of the row and what adds a button to it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct UploadTile {
   pub bars: Vec<Bar>,
   /// `add(out, row, &mut button) -> out`, which moves both into `out`.
   pub add:  usize,
   /// The row's size.
   pub row:  usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Bar {
   pub func:  usize,
   /// Its call that adds the spoiler button, the first in the row.
   pub first: usize,
}

pub fn upload_tile(ix: &Index<'_>) -> Found<UploadTile> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the buttons of a waiting file are only located on x86-64".into());
   }
   let bars = loads(ix, BAR);
   let spoilers = loads(ix, SPOILER);
   let mut found = UploadTile {
      bars: Vec::new(),
      add:  0,
      row:  0,
   };
   for (&start, &bar) in &bars {
      let Some(&spoiler) = spoilers.get(&start) else {
         continue;
      };
      let func = ix.func(start)?;
      let (add, first) = adds(&func.calls_at(), spoiler, bar)
         .ok_or_else(|| format!("{start:#x} adds no buttons to a waiting file's row"))?;
      if found.add != 0 && found.add != add {
         return Err(format!(
            "rows add buttons with {:#x} and {add:#x}",
            found.add
         ));
      }
      at_most(ix, start, BAR_ARGS, "waiting file's row")?;
      if matches!(ix.isa, Isa::X86_64 { win64: true }) && !reads_clip(ix, &func) {
         return Err(format!("{start:#x} reads no flag for a clip"));
      }
      found.add = add;
      found.bars.push(Bar { func: start, first });
   }
   if found.bars.is_empty() {
      return Err("no row of buttons for a waiting file".into());
   }
   at_most(ix, found.add, 3, "waiting file's button")?;
   found.row = row_size(ix, &ix.func(found.add)?)?;
   Ok(found)
}

/// The last load of `text` in each function that has one.
fn loads(ix: &Index<'_>, text: &[u8]) -> BTreeMap<usize, usize> {
   ix.text(text)
      .into_iter()
      .flat_map(|at| ix.loads_of(at..at + 1))
      .filter_map(|(site, _)| Some((ix.function(site)?.start, site)))
      .collect()
}

/// The last function called [`BUTTONS`] times by the load of the row's name,
/// and its first call past the load of the spoiler button's.
fn adds(calls: &[(usize, usize)], spoiler: usize, bar: usize) -> Option<(usize, usize)> {
   let row = calls
      .iter()
      .filter(|&&(site, _)| spoiler < site && site < bar)
      .collect::<Vec<_>>();
   let &&(_, add) = row
      .iter()
      .rev()
      .find(|(_, target)| row.iter().filter(|(_, other)| other == target).count() == BUTTONS)?;
   row.iter()
      .find(|(_, target)| *target == add)
      .map(|&&(site, _)| (add, site))
}

/// Whether `func` reads [`CLIP_ARG`] as a flag.
fn reads_clip(ix: &Index<'_>, func: &Func<'_>) -> bool {
   let mut read = false;
   flow::walk(ix.isa, &framed_steps(func), |_, step, vals| {
      if let Op::Load {
         base,
         offset,
         size: 1,
         ..
      } = step.op
         && let flow::Val::Stack(at) = vals[usize::from(base)]
      {
         read |= stack_arg(ix, at + offset) == Some(CLIP_ARG);
      }
   });
   read
}

/// The size of the row `add` copies out, once its buttons are known to be
/// [`BUTTON`] bytes each.
fn row_size(ix: &Index<'_>, add: &Func<'_>) -> Found<usize> {
   let steps = add.steps();
   if !steps.iter().any(|step| scaled(ix, step) == Some(BUTTON)) {
      return Err(format!(
         "{:#x} adds no button of {BUTTON:#x} bytes",
         add.start
      ));
   }
   let copy = steps
      .iter()
      .rposition(|step| matches!(step.op, Op::Call(_)))
      .unwrap_or_default();
   steps[..copy]
      .iter()
      .rev()
      .take(4)
      .find_map(|step| constant(ix, step))
      .filter(|size| (BUTTON..=ROW_MOST).contains(size) && size % 8 == 0)
      .ok_or_else(|| format!("{:#x} copies a row of no usable size", add.start))
}

fn scaled(ix: &Index<'_>, step: &Step) -> Option<usize> {
   immediate(ix, step, Mnemonic::Imul, 2)
}

fn constant(ix: &Index<'_>, step: &Step) -> Option<usize> {
   immediate(ix, step, Mnemonic::Mov, 1)
}

/// Operand `operand` of `step` when it is a number and the instruction is
/// `mnemonic` into a register.
fn immediate(ix: &Index<'_>, step: &Step, mnemonic: Mnemonic, operand: u32) -> Option<usize> {
   if !matches!(step.native, Native::X86(found) if found == mnemonic) {
      return None;
   }
   let code = ix.image.read(step.at, usize::from(step.len))?;
   let ins = Decoder::new(64, code, DecoderOptions::NONE).decode();
   (ins.op_count() == operand + 1
      && ins.op0_kind() == OpKind::Register
      && matches!(
         ins.op_kind(operand),
         OpKind::Immediate32 | OpKind::Immediate8to64 | OpKind::Immediate32to64
      ))
   .then(|| usize::try_from(ins.immediate(operand)).ok())?
}

#[cfg(test)]
mod tests {
   use super::adds;

   #[test]
   fn the_first_button_is_added_past_the_spoilers_name() {
      let calls = [
         (0x10, 9),
         (0x20, 7),
         (0x30, 5),
         (0x40, 7),
         (0x50, 5),
         (0x60, 7),
         (0x70, 5),
         (0x80, 3),
         (0x90, 5),
      ];
      assert_eq!(adds(&calls, 0x18, 0x88), Some((5, 0x30)));
      assert_eq!(adds(&calls, 0x38, 0x88), None);
   }
}
