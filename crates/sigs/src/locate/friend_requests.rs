//! The Friends page's row list, which the `sort-friend-requests` and
//! `friend-request-dates` tweaks reorder and annotate, as Equicord's
//! `SortFriendRequests` does.
//!
//! The page (`discord-desktop-friends`, `nav/friends.rs`) keeps the rows it
//! lists in a `Vec` of 0x70-byte rows in its state. A row whose first word is
//! below 2 is a person: the user id sits at [`USER_ID`] and the relationship
//! type at [`RELATIONSHIP`] (3 a received request, 4 a sent one). Headers and
//! other rows use the higher tags of that word.
//!
//! The page's render rebuilds the list when its inputs change, drops the old
//! one and stores the new one in place, with the new one still in its frame:
//!
//! ```text
//! movaps [rbp + fresh], xmm0      ; the new Vec: cap, ptr, len
//! lea  rcx, [state + rows]
//! mov  [rbp + ..], rcx
//! call drop_rows                  ; drop_in_place::<Vec<Row>>(rcx)
//! mov  rax, [rbp + fresh + 0x10]
//! lea  rcx, [state + rows]
//! mov  [rcx + 0x10], rax
//! movaps xmm0, [rbp + fresh]
//! movups [rcx], xmm0
//! ```
//!
//! Each list item renders through one `FnOnce` shim, which reads the row at
//! its index from the same `Vec` and writes the item's `AnyElement` to a slot
//! its closure points at:
//!
//! ```text
//! mov  rbx, rcx                   ; the closure
//! mov  rax, [rcx]                 ; its arguments
//! mov  rcx, [rax]
//! and  qword [rax], 0             ; taken once
//! ...
//! mov  r14, rdx                   ; the page state
//! mov  r13, [rax + index]         ; the item's index
//! ...
//! imul rax, r13, 0x70
//! add  rax, [r14 + rows + 8]
//! cmp  r13, [r14 + rows + 0x10]
//! ...
//! mov  rcx, [rbx + out]           ; the element's slot
//! ```
//!
//! Newer builds load the index first, take the arguments with
//! `cmp qword [rax], 0; mov qword [rax], 0` and copy the closure after.
//!
//! Both the shim and the page call the section header builder, the one
//! function loading [`SENT_HEADER`]. The row renderer, the one function
//! loading [`ROW_EXTRAS`], copies the row's relationship type out of its
//! props (the row, behind an `Rc` header) and branches on 4, 3 and 2.

use iced_x86::{
   Decoder,
   DecoderOptions,
   Instruction,
   MemorySize,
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

/// The pending tab's "Sent" header key, loaded only by the header builder.
const SENT_HEADER: &[u8] = b"FRIENDS_PENDING_SENT_HEADER";
/// The element id only the row renderer loads.
const ROW_EXTRAS: &[u8] = b"friend-row-extras";
/// The size of one row.
pub const ROW_SIZE: usize = 0x70;
/// Where a person row keeps the user id.
pub const USER_ID: usize = 0x60;
/// Where a person row keeps the relationship type.
pub const RELATIONSHIP: usize = 0x6A;
/// The `Rc` header in front of the row renderer's props.
const RC_HEADER: u64 = 0x10;
/// How far past the type's copy the renderer branches on it.
const TO_BRANCH: usize = 300;
/// The most instructions from the type's reload to its three compares. Newer
/// builds spill six argument registers in between.
const COMPARES: usize = 24;
/// The most instructions from loading the item shim's arguments to zeroing them.
const TAKE_REACH: usize = 4;

/// Where the Friends page's rows are stored and drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FriendRows {
   /// The `call rel32` that drops the page's old rows, the new ones at
   /// `[rbp + fresh]`. The callee takes only `rcx`.
   pub drop_call: usize,
   /// The frame offset of the new rows' `Vec` (cap, ptr, len) at that call.
   pub fresh:     u32,
   /// The offset of the rows' `Vec` in the page state.
   pub rows:      u32,
   /// The list item shim, `fn(closure, state, window, cx)`.
   pub item:      usize,
   /// Where the shim's arguments keep the item's index.
   pub index:     u32,
   /// Where the shim's closure keeps the pointer to the element's slot.
   pub out:       u32,
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   friend_rows(ix).map(|found| format!("{found:x?}"))
}

/// The Friends page's row store and list item shim.
pub fn friend_rows(ix: &Index<'_>) -> Found<FriendRows> {
   if !matches!(ix.isa, Isa::X86_64 { win64: true }) {
      return Err("the Friends page's rows are only located on Win64".into());
   }
   let header = ix.literal(SENT_HEADER).one("friends section header builder")?;
   check_renderer(ix)?;
   let callers = header.callers();
   let items = callers
      .iter()
      .filter_map(|func| item_shim(ix, func))
      .collect::<Vec<_>>();
   let [(item, index, out, rows)] = items[..] else {
      return Err(format!(
         "{} callers of the section header read rows like the list item shim, expected 1",
         items.len()
      ));
   };
   let stores = callers
      .iter()
      .filter(|func| func.start != item)
      .flat_map(|func| row_stores(ix, func, rows))
      .collect::<Vec<_>>();
   let [(drop_call, fresh)] = stores[..] else {
      return Err(format!(
         "{} places drop and store the page's rows at {rows:#x}, expected 1",
         stores.len()
      ));
   };
   Ok(FriendRows {
      drop_call,
      fresh: to_u32(fresh)?,
      rows: to_u32(rows)?,
      item,
      index: to_u32(index)?,
      out: to_u32(out)?,
   })
}

fn to_u32(value: u64) -> Found<u32> {
   u32::try_from(value).map_err(|_| format!("offset {value:#x} is too large"))
}

/// Checks the row renderer reads the relationship type at [`RELATIONSHIP`]
/// and branches on sent, received and blocked.
fn check_renderer(ix: &Index<'_>) -> Found<()> {
   let renderer = ix.literal(ROW_EXTRAS).one("friend row renderer")?;
   let code = insns(ix, &renderer)?;
   let want = RC_HEADER + RELATIONSHIP as u64;
   let found = code.windows(2).enumerate().any(|(at, pair)| {
      let [load, keep] = pair else {
         return false;
      };
      let is_load = load.mnemonic() == Mnemonic::Mov
         && load.op_count() == 2
         && load.op0_kind() == OpKind::Register
         && load.op0_register().size() == 1
         && load.op1_kind() == OpKind::Memory
         && load.memory_index() == Register::None
         && load.memory_base() != Register::RBP
         && load.memory_displacement64() == want;
      let kept = is_load
         && keep.mnemonic() == Mnemonic::Mov
         && keep.op0_kind() == OpKind::Memory
         && keep.memory_base() == Register::RBP
         && keep.op1_kind() == OpKind::Register
         && keep.op1_register() == load.op0_register();
      kept && branches_on_type(&code[at + 2..], keep.memory_displacement64())
   });
   if found {
      Ok(())
   } else {
      Err(format!(
         "{renderer:?} does not branch on a relationship type at {RELATIONSHIP:#x}"
      ))
   }
}

/// A `movzx reg, byte [rbp + slot]` soon followed by `cmp reg, 4`,
/// `cmp reg, 3` and `cmp reg, 2`, the compares maybe on a copy of `reg`.
fn branches_on_type(code: &[Instruction], slot: u64) -> bool {
   code.iter().take(TO_BRANCH).enumerate().any(|(at, insn)| {
      if insn.mnemonic() != Mnemonic::Movzx
         || insn.op1_kind() != OpKind::Memory
         || insn.memory_base() != Register::RBP
         || insn.memory_displacement64() != slot
      {
         return false;
      }
      let compared = compares(&code[at + 1..], insn.op0_register().full_register());
      [4, 3, 2].iter().all(|value| compared.contains(value))
   })
}

/// The values the next [`COMPARES`] instructions compare `reg`, or a full
/// copy of it, with. A copy stops counting once it is written otherwise.
fn compares(code: &[Instruction], reg: Register) -> Vec<u64> {
   let mut held = vec![reg];
   let mut values = Vec::new();
   for insn in code.iter().take(COMPARES) {
      if insn.op_count() == 0 || insn.op0_kind() != OpKind::Register {
         continue;
      }
      let dest = insn.op0_register();
      let full = dest.full_register();
      match insn.mnemonic() {
         Mnemonic::Cmp
            if held.contains(&full)
               && matches!(insn.op1_kind(), OpKind::Immediate8to32 | OpKind::Immediate32) =>
         {
            values.push(insn.immediate(1));
         },
         Mnemonic::Cmp | Mnemonic::Test => {},
         Mnemonic::Mov
            if insn.op1_kind() == OpKind::Register
               && dest.size() >= 4
               && held.contains(&insn.op1_register().full_register()) =>
         {
            held.push(full);
         },
         _ => held.retain(|kept| *kept != full),
      }
   }
   values
}

/// `func` as the list item shim: its start, the index's offset in its
/// arguments, the element slot's offset in its closure and the rows'
/// offset in the state.
fn item_shim(ix: &Index<'_>, func: &Func<'_>) -> Option<(usize, u64, u64, u64)> {
   let code = insns(ix, func).ok()?;
   let head = code.iter().take(40).collect::<Vec<_>>();
   // mov rax, [rcx], then the arguments are read and zeroed: taken once.
   let args = head
      .iter()
      .position(|insn| is_load(insn, Register::RAX, Register::RCX, 0))?;
   let near = &head[args + 1..head.len().min(args + 1 + TAKE_REACH)];
   let taken = near.iter().position(|insn| zeroes_args(insn))?;
   if !near[..taken].iter().any(|insn| reads_args(insn)) {
      return None;
   }
   // Older builds copy the closure out of rcx first, newer ones after the take.
   let closure = head
      .iter()
      .take_while(|insn| !writes(insn, Register::RCX))
      .find(|insn| is_mov_reg(insn, Register::RCX))?
      .op0_register();
   let state = head[args..]
      .iter()
      .find(|insn| is_mov_reg(insn, Register::RDX))?
      .op0_register();
   let index_load = head[args + 1..]
      .iter()
      .take_while(|insn| !writes(insn, Register::RAX))
      .find(|insn| {
         insn.mnemonic() == Mnemonic::Mov
            && insn.op_count() == 2
            && insn.op0_kind() == OpKind::Register
            && insn.op1_kind() == OpKind::Memory
            && insn.memory_base() == Register::RAX
            && insn.memory_index() == Register::None
            && insn.memory_displacement64() != 0
      })?;
   let index_reg = index_load.op0_register();
   let index = index_load.memory_displacement64();
   // imul rax, index, 0x70; add rax, [state + rows + 8]; ...; cmp index, [state + rows + 0x10]
   let at = code.iter().position(|insn| {
      insn.mnemonic() == Mnemonic::Imul
         && insn.op_count() == 3
         && insn.op1_kind() == OpKind::Register
         && insn.op1_register() == index_reg
         && insn.immediate(2) == ROW_SIZE as u64
   })?;
   let add = code.get(at + 1)?;
   if add.mnemonic() != Mnemonic::Add
      || add.op1_kind() != OpKind::Memory
      || add.memory_base() != state
      || add.memory_index() != Register::None
   {
      return None;
   }
   let rows = add.memory_displacement64().checked_sub(8)?;
   let bounded = code[at..].iter().take(4).any(|cmp| {
      cmp.mnemonic() == Mnemonic::Cmp
         && cmp.op0_kind() == OpKind::Register
         && cmp.op0_register() == index_reg
         && cmp.op1_kind() == OpKind::Memory
         && cmp.memory_base() == state
         && cmp.memory_displacement64() == rows + 0x10
   });
   if !bounded {
      return None;
   }
   // The last read of a closure word before the element is written back.
   let out = code
      .iter()
      .rev()
      .find(|insn| {
         insn.mnemonic() == Mnemonic::Mov
            && insn.op_count() == 2
            && insn.op0_kind() == OpKind::Register
            && insn.op1_kind() == OpKind::Memory
            && insn.memory_base() == closure
            && insn.memory_index() == Register::None
            && insn.memory_displacement64() != 0
      })?
      .memory_displacement64();
   Some((func.start, index, out, rows))
}

/// The calls in `func` that drop the rows at `rows` in the state, followed by
/// the store of the new rows from the frame, with that frame offset.
fn row_stores(ix: &Index<'_>, func: &Func<'_>, rows: u64) -> Vec<(usize, u64)> {
   let Ok(code) = insns(ix, func) else {
      return Vec::new();
   };
   code
      .windows(8)
      .enumerate()
      .filter_map(|(at, eight)| {
         let [lea, _, call, len, lea2, store_len, load, store] = eight else {
            return None;
         };
         let state = lea.memory_base();
         let fresh = load.memory_displacement64();
         // Newer builds reload the state from the frame between the two.
         let kept = code[at.saturating_sub(2)..at]
            .iter()
            .any(|keep| is_frame_store(keep) && keep.memory_displacement64() == fresh);
         let ok = kept
            && is_lea(lea, Register::RCX, rows)
            && state != Register::RBP
            && call.mnemonic() == Mnemonic::Call
            && call.op0_kind() == OpKind::NearBranch64
            && len.mnemonic() == Mnemonic::Mov
            && len.op1_kind() == OpKind::Memory
            && len.memory_base() == Register::RBP
            && len.memory_displacement64() == fresh + 0x10
            && is_lea(lea2, Register::RCX, rows)
            && lea2.memory_base() == state
            && store_len.op0_kind() == OpKind::Memory
            && store_len.memory_base() == Register::RCX
            && store_len.memory_displacement64() == 0x10
            && store_len.op1_register() == len.op0_register()
            && load.op1_kind() == OpKind::Memory
            && load.memory_base() == Register::RBP
            && store.op0_kind() == OpKind::Memory
            && store.memory_base() == Register::RCX
            && store.memory_displacement64() == 0
            && store.op1_register() == load.op0_register();
         ok.then(|| usize::try_from(call.ip()).ok().map(|ip| (ip, fresh))).flatten()
      })
      .collect()
}

/// `movaps [rbp + disp], xmm`.
fn is_frame_store(insn: &Instruction) -> bool {
   matches!(insn.mnemonic(), Mnemonic::Movaps | Mnemonic::Movups)
      && insn.op0_kind() == OpKind::Memory
      && insn.memory_base() == Register::RBP
      && insn.memory_index() == Register::None
      && insn.op1_kind() == OpKind::Register
}

/// `lea dst, [base + disp]` off a register other than `rbp`.
fn is_lea(insn: &Instruction, dst: Register, disp: u64) -> bool {
   insn.mnemonic() == Mnemonic::Lea
      && insn.op0_register() == dst
      && insn.memory_index() == Register::None
      && insn.memory_base() != Register::RBP
      && insn.memory_displacement64() == disp
}

/// `and qword [rax], 0` or `mov qword [rax], 0`.
fn zeroes_args(insn: &Instruction) -> bool {
   matches!(insn.mnemonic(), Mnemonic::And | Mnemonic::Mov)
      && at_args(insn)
      && insn.memory_size() == MemorySize::UInt64
      && matches!(insn.op1_kind(), OpKind::Immediate8to64 | OpKind::Immediate32to64)
      && insn.immediate(1) == 0
}

/// `mov reg, [rax]` or `cmp qword [rax], 0`.
fn reads_args(insn: &Instruction) -> bool {
   match insn.mnemonic() {
      Mnemonic::Mov => is_load(insn, insn.op0_register(), Register::RAX, 0),
      Mnemonic::Cmp => at_args(insn) && insn.op1_kind() != OpKind::Register,
      _ => false,
   }
}

/// An instruction whose first operand is `[rax]`.
fn at_args(insn: &Instruction) -> bool {
   insn.op_count() == 2
      && insn.op0_kind() == OpKind::Memory
      && insn.memory_base() == Register::RAX
      && insn.memory_index() == Register::None
      && insn.memory_displacement64() == 0
}

/// Whether `insn` overwrites `reg` (compares and pushes only read it).
fn writes(insn: &Instruction, reg: Register) -> bool {
   insn.op_count() > 0
      && insn.op0_kind() == OpKind::Register
      && insn.op0_register().full_register() == reg
      && !matches!(insn.mnemonic(), Mnemonic::Cmp | Mnemonic::Test | Mnemonic::Push)
}

/// `mov reg, src` between 64-bit registers.
fn is_mov_reg(insn: &Instruction, src: Register) -> bool {
   insn.mnemonic() == Mnemonic::Mov
      && insn.op_count() == 2
      && insn.op0_kind() == OpKind::Register
      && insn.op1_kind() == OpKind::Register
      && insn.op1_register() == src
      && insn.op0_register().size() == 8
}

/// `mov dst, [base + disp]`.
fn is_load(insn: &Instruction, dst: Register, base: Register, disp: u64) -> bool {
   insn.mnemonic() == Mnemonic::Mov
      && insn.op_count() == 2
      && insn.op0_kind() == OpKind::Register
      && insn.op0_register() == dst
      && insn.op1_kind() == OpKind::Memory
      && insn.memory_base() == base
      && insn.memory_index() == Register::None
      && insn.memory_displacement64() == disp
}

/// `func`'s instructions, without the `nop`s that pad calls.
fn insns(ix: &Index<'_>, func: &Func<'_>) -> Found<Vec<Instruction>> {
   let code = ix
      .image
      .read(func.start, func.end - func.start)
      .ok_or_else(|| format!("{func:?} is not readable"))?;
   Ok(Decoder::with_ip(64, code, func.start as u64, DecoderOptions::NONE)
      .into_iter()
      .filter(|insn| insn.mnemonic() != Mnemonic::Nop)
      .collect())
}

#[cfg(all(test, feature = "file"))]
mod tests {
   use crate::{
      file::BinaryFile,
      index::{
         Index,
         Isa,
      },
   };

   /// Runs the locator on the build `SUNBIRD_DISCORD_EXE` names.
   #[test]
   #[ignore = "needs SUNBIRD_DISCORD_EXE"]
   fn locates_the_friends_rows_on_the_build() {
      let Ok(path) = std::env::var("SUNBIRD_DISCORD_EXE") else {
         return;
      };
      let data = std::fs::read(&path).unwrap();
      let parsed = BinaryFile::parse(&path, &data).unwrap();
      let ix = Index::new(parsed.image(), Isa::X86_64 { win64: true });
      let found = super::friend_rows(&ix).unwrap();
      println!("{found:x?}");
      assert_eq!(found.rows, 0x290);
      assert_eq!(found.index, 0x10);
      assert_eq!(found.out, 0x10);
      assert_ne!(found.drop_call, 0);
   }
}
