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
//! The function building a row's data, `fn(out, list, index, cx)`, is the one
//! that shows the count. It hands the run to a small function only it calls,
//! which collects the ids of a run of spam:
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HiddenRuns {
   /// The run lookup, `fn(out, messages, len, index) -> out`.
   pub lookup:  usize,
   /// The row data's builder, `fn(out, list, index, cx)`.
   pub row:     usize,
   /// Where a message keeps the divider above it, -1 for none.
   pub divider: usize,
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   hidden_runs(ix).map(|found| format!("{found:x?}"))
}

/// The run lookup and the row data's builder.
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
   let row = lookup
      .callers()
      .filter(|func| {
         func.calls_at().iter().any(|&(_, callee)| {
            ix.call_sites(callee).len() == 1
               && ix.func(callee).is_ok_and(|callee| {
                  callee.end - callee.start <= IDS_BYTES && reads_run(&code(ix, &callee))
               })
         })
      })
      .one("hidden message row data")?;
   Ok(HiddenRuns {
      lookup: lookup.start,
      row: row.start,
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
