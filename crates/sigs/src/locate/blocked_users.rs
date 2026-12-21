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
//!
//! Since 2.0.101652 the page is built of leyline nodes instead. The section
//! is `fn(page, is_blocked, ids, len, f32, u8, ptr) -> node`, a row is a node
//! too, and the loop may be a function of its own between the collector and
//! the row's builder. A node's children are 32-byte entries, one of them inline,
//! which [`children`] finds from the call that adds one:
//!
//! ```text
//! mov  rax, [rcx + capacity]
//! cmp  rax, 2                     ; fewer are inline, where the pointer is
//! mov  rcx, [rcx + len]
//! ...
//! shl  r8, 5
//! ```

use iced_x86::{
   Decoder,
   DecoderOptions,
   FlowControl,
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

/// The bytes of one of a node's children.
pub const CHILD: usize = 0x20;

/// Where the blocked accounts are drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BlockedUsers {
   /// The section builder, `fn(out, page, is_blocked, ids, len, window, cx)`,
   /// or with `nodes` `fn(page, is_blocked, ids, len, f32, u8, ptr) -> node`.
   pub section: usize,
   /// The rows' collector, `fn(out, closure)`.
   pub rows:    usize,
   /// Whether the section and its rows are leyline nodes, not elements.
   pub nodes:   bool,
}

/// Where a leyline node keeps its children: a pointer and a length at `data`,
/// or the one child itself while `capacity` is under 2, which then counts it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Children {
   /// `fn(&mut node) -> &mut contents`, making a shared node its own first.
   pub contents: usize,
   pub data:     usize,
   pub capacity: usize,
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   let found = blocked_users(ix)?;
   if !found.nodes {
      return Ok(format!("{found:x?}"));
   }
   let poster = super::favorite_media::favorite_media(ix)?
      .poster
      .ok_or("no component node on this build")?;
   let children = children(ix, poster.push)?;
   Ok(format!("{found:x?}, {children:x?}"))
}

/// The section builder and the collector of its rows.
pub fn blocked_users(ix: &Index<'_>) -> Found<BlockedUsers> {
   if !matches!(ix.isa, Isa::X86_64 { win64: true }) {
      return Err("the blocked accounts are only located on Win64".into());
   }
   let row = ix.literal(UNBLOCK).one("blocked accounts row")?;
   let above = only_caller(ix, &row)?;
   // The settings search loads the same key.
   let section_of = |rows: usize| {
      ix.literal(SECTION)
         .filter(|func| func.calls_at().iter().any(|&(_, callee)| callee == rows))
         .one("blocked accounts section")
   };
   // The loop is its own function only on some builds.
   let (collector, section) = if let Ok(section) = section_of(above.start) {
      (above, section)
   } else {
      let collector = only_caller(ix, &above)?;
      let section = section_of(collector.start)?;
      (collector, section)
   };
   let start = head(ix, &section)?;
   // Only the older shape is handed somewhere to write its element.
   let nodes = reads_shown(&start, Register::RCX);
   if ix.call_sites(collector.start).len() != 1 {
      return Err("the blocked accounts rows are collected in more than one place".into());
   }
   if !nodes && !reads_shown(&start, Register::RDX) {
      return Err(format!("{section:?} reads no shown count off its page"));
   }
   if nodes {
      for &site in &ix.call_sites(section.start) {
         takes_seven(ix, site)?;
      }
   }
   if !reads_ids(&head(ix, &collector)?) {
      return Err(format!("{collector:?} does not start from a slice of ids"));
   }
   Ok(BlockedUsers {
      section: section.start,
      rows: collector.start,
      nodes,
   })
}

/// The one function calling `func`.
fn only_caller<'i>(ix: &'i Index<'i>, func: &Func<'_>) -> Found<Func<'i>> {
   let callers = func.callers().iter().map(|caller| caller.start).collect::<Vec<_>>();
   let [caller] = callers[..] else {
      return Err(format!("{} functions call {func:?}, expected 1", callers.len()));
   };
   ix.func(caller)
}

/// Checks that the call at `site` passes three arguments on the stack, the
/// first of them an `f32`.
fn takes_seven(ix: &Index<'_>, site: usize) -> Found<()> {
   let func = ix
      .function(site)
      .ok_or_else(|| format!("{site:#x} is in no function"))?;
   let code = body(ix, &func)?;
   let at = code
      .iter()
      .position(|insn| insn.ip() == site as u64)
      .ok_or_else(|| format!("{site:#x} is inside no instruction of {func:?}"))?;
   let mut passed = code[..at]
      .iter()
      .rev()
      .take(12)
      .take_while(|insn| insn.flow_control() == FlowControl::Next)
      .filter(|insn| {
         insn.op0_kind() == OpKind::Memory
            && insn.memory_base() == Register::RSP
            && insn.memory_displacement64() >= 0x20
      })
      .map(|insn| (insn.memory_displacement64(), insn.mnemonic()))
      .collect::<Vec<_>>();
   passed.sort_unstable_by_key(|&(at, _)| at);
   if matches!(passed[..], [(0x20, Mnemonic::Movss), (0x28, Mnemonic::Mov), (0x30, Mnemonic::Mov)])
   {
      return Ok(());
   }
   Err(format!("the section call at {site:#x} passes {passed:x?} on the stack"))
}

/// Where nodes keep their children, from `push`, which adds a component to
/// one: it takes the node's contents, then hands them and the new child to
/// the list's own push.
pub fn children(ix: &Index<'_>, push: usize) -> Found<Children> {
   let calls = ix.func(push)?.calls_at();
   let mut found = Vec::new();
   for pair in calls.windows(2) {
      let [(_, contents), (_, append)] = pair else {
         continue;
      };
      let Ok(append) = ix.func(*append) else {
         continue;
      };
      if let Some((data, capacity)) = child_list(&body(ix, &append)?) {
         found.push(Children {
            contents: *contents,
            data,
            capacity,
         });
      }
   }
   crate::one("node child push", &found)
}

/// The offsets `(data, capacity)` of the child list whose push is `code`.
fn child_list(code: &[Instruction]) -> Option<(usize, usize)> {
   let load = |insn: &Instruction| {
      (insn.mnemonic() == Mnemonic::Mov
         && insn.op1_kind() == OpKind::Memory
         && insn.memory_base() == Register::RCX
         && insn.memory_index() == Register::None)
         .then(|| usize::try_from(insn.memory_displacement64()).ok())
         .flatten()
         .map(|at| (insn.op0_register(), at))
   };
   let head = &code[..code.len().min(HEAD)];
   let (capacity, len) = head.windows(3).find_map(|three| {
      let (reg, capacity) = load(&three[0])?;
      (three[1].mnemonic() == Mnemonic::Cmp
         && three[1].op0_register() == reg
         && three[1].op1_kind() != OpKind::Memory
         && three[1].immediate(1) == 2)
         .then(|| load(&three[2]))
         .flatten()
         .map(|(_, len)| (capacity, len))
   })?;
   let data = len.checked_sub(8)?;
   let strides = code
      .iter()
      .filter(|insn| insn.mnemonic() == Mnemonic::Shl)
      .map(|insn| 1_usize << (insn.immediate(1) & 31))
      .collect::<Vec<_>>();
   // One child is inline, so the capacity follows the bytes of one.
   (!strides.is_empty() && strides.iter().all(|&stride| stride == CHILD) && data + CHILD == capacity)
      .then_some((data, capacity))
}

/// `mov reg, [page + index*8 + shown]`, off `page` or a copy of it.
fn reads_shown(code: &[Instruction], page: Register) -> bool {
   let copy = copy_of(code, page);
   code.iter().any(|insn| {
      insn.mnemonic() == Mnemonic::Mov
         && insn.op1_kind() == OpKind::Memory
         && (insn.memory_base() == page || Some(insn.memory_base()) == copy)
         && insn.memory_index() != Register::None
         && insn.memory_index_scale() == 8
   })
}

/// The register `code` first copies `reg` to.
fn copy_of(code: &[Instruction], reg: Register) -> Option<Register> {
   code
      .iter()
      .find(|insn| {
         insn.mnemonic() == Mnemonic::Mov
            && insn.op0_kind() == OpKind::Register
            && insn.op1_kind() == OpKind::Register
            && insn.op1_register() == reg
      })
      .map(Instruction::op0_register)
}

/// `mov reg, [rdx + 8]`, `sub reg, [rdx]`, then `shr reg, 3`, off rdx or a
/// copy of it.
fn reads_ids(code: &[Instruction]) -> bool {
   let copy = copy_of(code, Register::RDX);
   let from_closure = |insn: &Instruction, disp: u64| {
      insn.op1_kind() == OpKind::Memory
         && (insn.memory_base() == Register::RDX || Some(insn.memory_base()) == copy)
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
   let mut code = body(ix, func)?;
   code.truncate(HEAD);
   Ok(code)
}

/// `func`'s instructions.
fn body(ix: &Index<'_>, func: &Func<'_>) -> Found<Vec<Instruction>> {
   let code = ix
      .image
      .read(func.start, func.end - func.start)
      .ok_or_else(|| format!("{func:?} is not readable"))?;
   Ok(Decoder::with_ip(64, code, func.start as u64, DecoderOptions::NONE)
      .into_iter()
      .collect())
}
