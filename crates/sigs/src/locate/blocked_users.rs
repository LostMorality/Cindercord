//! The "Blocked accounts" list in Settings, which the `blocked-user-tools`
//! tweak searches and adds profile buttons to, as Equicord's
//! `BetterBlockedUsers` does.
//!
//! One function builds both sections of the page, the blocked accounts and
//! the ignored ones, as `fn(out, page, is_blocked, ids, len, window, cx)`. It
//! loads [`SECTION`], and it reads how many accounts to show from the page's
//! state:
//!
//! ```text
//! mov  r12, rdx                   ; the page state
//! ...
//! xor  al, 1
//! movzx eax, al
//! mov  rax, [r12 + rax*8 + shown]
//! ```
//!
//! It hands the user ids it shows to a function that collects their rows into
//! a `Vec<AnyElement>`, `fn(out, closure)`. The closure starts with the ids'
//! slice iterator, and keeps a pointer to the last row's index at
//! [`LAST_INDEX`]:
//!
//! ```text
//! mov  rcx, [rdx + 8]             ; the ids' end
//! sub  rcx, [rdx]                 ; and start
//! ...
//! shr  rcx, 3
//! ```
//!
//! That function's loop, the one function loading [`UNBLOCK`], builds each row
//! as a `Div` with its Unblock or Unignore button last.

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

/// The blocked section's title key.
const SECTION: &[u8] = b"USER_SETTINGS_BLOCKED_USERS_V2";
/// The element id of a blocked row's button.
const UNBLOCK: &[u8] = b"mp-unblock";
/// Where the collector's closure keeps the pointer to the last row's index.
pub const LAST_INDEX: usize = 0x28;
/// The most instructions into a function its arguments are read in.
const HEAD: usize = 48;

/// Where the blocked accounts are drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BlockedUsers {
   /// The section builder, `fn(out, page, is_blocked, ids, len, window, cx)`.
   pub section: usize,
   /// The rows' collector, `fn(out, closure)`.
   pub rows:    usize,
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   blocked_users(ix).map(|found| format!("{found:x?}"))
}

/// The section builder and the collector of its rows.
pub fn blocked_users(ix: &Index<'_>) -> Found<BlockedUsers> {
   if !matches!(ix.isa, Isa::X86_64 { win64: true }) {
      return Err("the blocked accounts are only located on Win64".into());
   }
   let each = ix.literal(UNBLOCK).one("blocked accounts row loop")?;
   let callers = each.callers().iter().map(|func| func.start).collect::<Vec<_>>();
   let [rows] = callers[..] else {
      return Err(format!(
         "{} functions call the blocked accounts row loop, expected 1",
         callers.len()
      ));
   };
   if ix.call_sites(rows).len() != 1 {
      return Err("the blocked accounts rows are collected in more than one place".into());
   }
   // The settings search loads the same key.
   let section = ix
      .literal(SECTION)
      .filter(|func| func.calls_at().iter().any(|&(_, callee)| callee == rows))
      .one("blocked accounts section")?;
   if !reads_shown(&head(ix, &section)?) {
      return Err(format!("{section:?} reads no shown count off its second argument"));
   }
   let collector = ix.func(rows)?;
   if !reads_ids(&head(ix, &collector)?) {
      return Err(format!("{collector:?} does not start from a slice of ids"));
   }
   Ok(BlockedUsers {
      section: section.start,
      rows,
   })
}

/// `mov state, rdx`, then `mov reg, [state + index*8 + shown]`.
fn reads_shown(code: &[Instruction]) -> bool {
   let Some(state) = code
      .iter()
      .find(|insn| {
         insn.mnemonic() == Mnemonic::Mov
            && insn.op0_kind() == OpKind::Register
            && insn.op1_kind() == OpKind::Register
            && insn.op1_register() == Register::RDX
      })
      .map(Instruction::op0_register)
   else {
      return false;
   };
   code.iter().any(|insn| {
      insn.mnemonic() == Mnemonic::Mov
         && insn.op1_kind() == OpKind::Memory
         && insn.memory_base() == state
         && insn.memory_index() != Register::None
         && insn.memory_index_scale() == 8
   })
}

/// `mov reg, [rdx + 8]`, `sub reg, [rdx]`, then `shr reg, 3`.
fn reads_ids(code: &[Instruction]) -> bool {
   let from_closure = |insn: &Instruction, disp: u64| {
      insn.op1_kind() == OpKind::Memory
         && insn.memory_base() == Register::RDX
         && insn.memory_index() == Register::None
         && insn.memory_displacement64() == disp
   };
   code.windows(2).enumerate().any(|(at, pair)| {
      let reg = pair[0].op0_register();
      pair[0].mnemonic() == Mnemonic::Mov
         && from_closure(&pair[0], 8)
         && pair[1].mnemonic() == Mnemonic::Sub
         && pair[1].op0_register() == reg
         && from_closure(&pair[1], 0)
         && code[at + 2..].iter().any(|insn| {
            insn.mnemonic() == Mnemonic::Shr && insn.op0_register() == reg && insn.immediate(1) == 3
         })
   })
}

/// `func`'s first [`HEAD`] instructions.
fn head(ix: &Index<'_>, func: &Func<'_>) -> Found<Vec<Instruction>> {
   let code = ix
      .image
      .read(func.start, func.end - func.start)
      .ok_or_else(|| format!("{func:?} is not readable"))?;
   Ok(Decoder::with_ip(64, code, func.start as u64, DecoderOptions::NONE)
      .into_iter()
      .take(HEAD)
      .collect())
}
