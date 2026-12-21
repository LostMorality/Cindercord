//! The bars standing in for messages of blocked and ignored users, which the
//! `blocked-user-tools` tweak merges, as `mergeHiddenMessages` of Equicord's
//! `BetterBlockedUsers` does.
//!
//! Every part of the chat that asks which bar a message is behind calls one
//! function of `views/timeline.rs`, `fn(out, messages, len, index) -> out`. It
//! writes the [`Run`] of hidden messages of one kind around `index`, and only
//! its kind, [`SHOWN`], for a message in no run. A run ends before a message
//! with a divider above it:
//!
//! ```text
//! cmp  qword [message + divider], -1
//! ...
//! mov  [rcx], first
//! mov  [rcx + 8], first_id
//! mov  [rcx + 0x10], count
//! mov  [rcx + 0x18], kind
//! ```
//!
//! The functions building a row's data are the ones that show the count. Each
//! hands the run, itself or through the function drawing the bar, to a small
//! function which collects the ids of a run of spam:
//!
//! ```text
//! mov   rax, [rdx]
//! mov   r10, [rdx + 0x10]
//! ...
//! movzx edx, byte [rdx + 0x18]
//! ```

use iced_x86::{
   Decoder,
   DecoderOptions,
   Instruction,
   Mnemonic,
   OpKind,
   Register,
};

use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
   },
};

/// The kind of a message in no run.
pub const SHOWN: u8 = 0xff;
/// The kind of a run of blocked users' messages.
pub const BLOCKED: u8 = 1;
/// The kind of a run of ignored users' messages.
pub const IGNORED: u8 = 2;

/// Where a run keeps how many messages it has.
const COUNT: u64 = 0x10;
/// Where a run keeps its kind.
const KIND: u64 = 0x18;
/// The most builders of a row's data a build has.
pub const MAX_ROWS: usize = 4;
/// The most arguments one of them takes.
pub const ROW_ARGS: usize = 6;
/// The longest the function collecting the ids of a run of spam gets.
const IDS_BYTES: usize = 0x80;

/// What the run lookup writes.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
   /// The index of its first message.
   pub first:    usize,
   /// The id of its first message.
   pub first_id: u64,
   pub count:    usize,
   pub kind:     u8,
}

/// Where hidden messages are put in runs.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HiddenRuns {
   /// The run lookup, `fn(out, messages, len, index) -> out`.
   pub lookup:  usize,
   /// The row data's builders, `fn(out, ..) -> out` of up to
   /// [`ROW_ARGS`] integer arguments. At most [`MAX_ROWS`].
   pub rows:    Vec<usize>,
   /// Where a message keeps the divider above it, -1 for none.
   pub divider: usize,
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   hidden_runs(ix).map(|found| format!("{found:x?}"))
}

/// The run lookup and the row data's builders.
pub fn hidden_runs(ix: &Index<'_>) -> Found<HiddenRuns> {
   if !matches!(ix.isa, Isa::X86_64 { win64: true }) {
      return Err("runs of hidden messages are only located on Win64".into());
   }
   let lookup = ix
      .source("views/timeline.rs")
      .filter(|func| writes_run(&code(ix, func)))
      .one("hidden message run lookup")?;
   let divider = divider(&code(ix, &lookup))
      .ok_or_else(|| format!("{lookup:?} compares no one divider with -1"))?;
   let callers: Vec<_> = lookup.callers().into_iter().collect();
   let mut ids: Vec<usize> = callers
      .iter()
      .flat_map(Func::calls_at)
      .map(|(_, callee)| callee)
      .filter(|&callee| {
         ix.func(callee).is_ok_and(|callee| {
            callee.end - callee.start <= IDS_BYTES && reads_run(&code(ix, &callee))
         })
      })
      .collect();
   ids.sort_unstable();
   ids.dedup();
   let &[ids] = ids.as_slice() else {
      return Err(format!("hidden message ids are collected at {ids:x?}"));
   };
   let mut takers: Vec<usize> = ix.func(ids)?.callers().into_iter().map(|func| func.start).collect();
   takers.push(ids);
   let rows: Vec<usize> = callers
      .iter()
      .filter(|func| {
         func
            .calls_at()
            .iter()
            .any(|(_, callee)| takers.contains(callee))
      })
      .map(|func| func.start)
      .collect();
   if rows.is_empty() || rows.len() > MAX_ROWS {
      return Err(format!("hidden message row data is built at {rows:x?}"));
   }
   Ok(HiddenRuns {
      lookup: lookup.start,
      rows,
      divider,
   })
}

/// `func`'s instructions, none when it is not readable.
fn code(ix: &Index<'_>, func: &Func<'_>) -> Vec<Instruction> {
   ix.image
      .read(func.start, func.end - func.start)
      .map_or_default(|code| {
         Decoder::with_ip(64, code, func.start as u64, DecoderOptions::NONE)
            .into_iter()
            .collect()
      })
}

/// Whether the operand in memory of `insn` is exactly `[base + disp]`.
fn at(insn: &Instruction, base: Register, disp: u64) -> bool {
   insn.memory_base() == base
      && insn.memory_index() == Register::None
      && insn.memory_displacement64() == disp
}

/// Whether `code` writes each part of a run to its first argument.
fn writes_run(code: &[Instruction]) -> bool {
   let writes = |disp, bytes| {
      code.iter().any(|insn| {
         insn.mnemonic() == Mnemonic::Mov
            && insn.op0_kind() == OpKind::Memory
            && insn.op1_kind() == OpKind::Register
            && insn.op1_register().size() == bytes
            && at(insn, Register::RCX, disp)
      })
   };
   writes(0, 8) && writes(8, 8) && writes(COUNT, 8) && writes(KIND, 1)
}

/// Whether `code` reads a run's first index, count and kind off its second
/// argument.
fn reads_run(code: &[Instruction]) -> bool {
   let reads = |mnemonic, disp| {
      code.iter().any(|insn| {
         insn.mnemonic() == mnemonic
            && insn.op1_kind() == OpKind::Memory
            && at(insn, Register::RDX, disp)
      })
   };
   reads(Mnemonic::Mov, 0) && reads(Mnemonic::Mov, COUNT) && reads(Mnemonic::Movzx, KIND)
}

/// The one place `code` compares eight bytes of a message with -1.
fn divider(code: &[Instruction]) -> Option<usize> {
   let mut found = code
      .iter()
      .filter(|insn| {
         insn.mnemonic() == Mnemonic::Cmp
            && insn.op0_kind() == OpKind::Memory
            && insn.memory_size().size() == 8
            && insn.memory_index() == Register::None
            && insn.op1_kind() == OpKind::Immediate8to64
            && insn.immediate(1) == u64::MAX
      })
      .map(Instruction::memory_displacement64);
   let first = found.next()?;
   found
      .all(|disp| disp == first)
      .then(|| usize::try_from(first).ok())
      .flatten()
}
