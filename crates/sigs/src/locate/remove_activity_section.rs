//! The member list's activity section, which the `remove-activity-section`
//! tweak leaves out, as Equicord's `EquiTweaks` does with Remove Activity
//! Section on.
//!
//! The section, an "Activity" header with its settings cog over the activity
//! cards, is drawn by the friends crate (`discord-desktop-friends`,
//! `ui/member_activity.rs`), the one function loading
//! `member-activity-header`. The member list cannot name that crate, so the
//! friends crate's init registers a global holding a table of functions, the
//! renderer first, keyed by the table's `TypeId`:
//!
//! ```text
//! lea  rdx, [table]           ; { renderer, ... }
//! lea  r8, [location]
//! mov  rcx, cx
//! call register               ; movups xmm0, [type_id] ... set_global
//! ```
//!
//! Both member lists (`list.rs` and `mana_member_list.rs`) build the section
//! through one small function that reads the global back and calls its first
//! entry, falling back to an empty element when the global is missing or the
//! renderer returns nothing:
//!
//! ```text
//! call try_global             ; Option of the table, reads the same type_id
//! mov  rax, [slot]            ; the renderer, 0 when the global is missing
//! test rax, rax
//! je   short empty
//! ...
//! call [dispatch]             ; renderer(out, ...)
//! cmp  qword [out], 0
//! je   short empty
//! ...                         ; return the rendered section
//! empty:
//! mov  rcx, ret
//! call empty_element
//! ```
//!
//! Making the first `je short` a `jmp short` (`74` to `EB`) always takes the
//! client's own "no activity provider" path: the renderer never runs and the
//! list gets an empty element where the header and cards would be.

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
      Op,
      Step,
   },
   locate::CodePatch,
};

/// The id only the activity section's renderer loads.
const HEADER: &[u8] = b"member-activity-header";
/// The section title key the renderer also loads.
const TITLE: &[u8] = b"CONTENT_INVENTORY_MEMBERLIST_GROUP_TITLE";
/// The newer member list, one of the two that build the section.
const MANA_LIST: &str = "mana_member_list.rs";
/// The most steps from the registration's table load to its call.
const TO_REGISTER: usize = 6;
/// The most calls between the table's first function and the renderer.
const TO_TABLE: usize = 5;
/// The size of a `TypeId`.
const TYPE_ID: usize = 16;

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   section_branch(ix).map(|patches| format!("{patches:x?}"))
}

/// The patch that makes the member list skip its activity section.
pub fn section_branch(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the member list's activity section is only located on x86-64".into());
   }
   let renderer = ix.literal(HEADER).one("member activity renderer")?;
   if !ix
      .literal(TITLE)
      .iter()
      .any(|func| func.start == renderer.start)
   {
      return Err(format!(
         "{renderer:?} does not load the activity section's title"
      ));
   }
   let type_id = provider_type_id(ix, renderer.start)?;
   let mut wrappers = ix
      .source(MANA_LIST)
      .iter()
      .flat_map(Func::calls)
      .collect::<Vec<usize>>();
   wrappers.sort_unstable();
   wrappers.dedup();
   let found = wrappers
      .into_iter()
      .filter_map(|start| ix.func(start).ok())
      .filter_map(|func| fallback_branch(ix, &func, &type_id))
      .collect::<Vec<usize>>();
   let [site] = found[..] else {
      return Err(format!(
         "{} member list calls read the activity provider and fall back, expected 1",
         found.len()
      ));
   };
   Ok(vec![CodePatch::at(ix, site, &[0xEB])?])
}

/// The `TypeId` the friends crate registers the renderer's table under. The
/// table starts with the renderer itself, or with the first of a few functions
/// between the two.
fn provider_type_id(ix: &Index<'_>, renderer: usize) -> Found<[u8; TYPE_ID]> {
   let mut level = vec![renderer];
   let mut why = String::new();
   for _ in 0..=TO_TABLE {
      let mut found = Vec::new();
      for &entry in &level {
         match registered(ix, entry) {
            Ok(type_id) => found.push(type_id),
            Err(err) => why = err,
         }
      }
      match found[..] {
         [] => {},
         [type_id] => return Ok(type_id),
         _ => return Err("the activity section is registered more than once".into()),
      }
      let mut above = level
         .iter()
         .filter_map(|&entry| ix.func(entry).ok())
         .flat_map(|func| {
            func
               .callers()
               .iter()
               .map(|caller| caller.start)
               .collect::<Vec<_>>()
         })
         .collect::<Vec<usize>>();
      above.sort_unstable();
      above.dedup();
      level = above;
   }
   Err(why)
}

/// The `TypeId` the friends crate registers the table starting with `entry`
/// under.
fn registered(ix: &Index<'_>, entry: usize) -> Found<[u8; TYPE_ID]> {
   let [table] = ix.image.pointers_to(entry)[..] else {
      return Err(format!("expected one table holding {entry:#x}"));
   };
   let init = ix
      .loaders(table..table + 1)
      .one("activity provider registration")?;
   let steps = init.steps();
   let load = steps
      .iter()
      .position(|step| matches!(step.op, Op::Addr { target, .. } if target == table))
      .ok_or_else(|| format!("{init:?} does not load the table {table:#x}"))?;
   let register = steps
      .iter()
      .skip(load + 1)
      .take(TO_REGISTER)
      .find_map(|step| init.callee(step))
      .ok_or_else(|| format!("no call after the table {table:#x} in {init:?}"))?;
   let register = ix.func(register)?;
   let [type_id] = type_ids(ix, &register)[..] else {
      return Err(format!("{register:?} does not read one `TypeId`"));
   };
   Ok(type_id)
}

/// The first `je short` of `func` when it is the member list's read of the
/// activity provider: its first call reads the global keyed by `type_id`,
/// then `mov reg, [slot]; test reg, reg; je short empty` skips the
/// renderer's one call, after which a second `je empty` skips the rendered
/// element, and `empty` builds the fallback with a call.
fn fallback_branch(ix: &Index<'_>, func: &Func<'_>, type_id: &[u8; TYPE_ID]) -> Option<usize> {
   let steps = func.steps();
   let first_call = steps
      .iter()
      .position(|step| matches!(step.op, Op::Call(_)))?;
   let branches = steps
      .iter()
      .enumerate()
      .skip(first_call + 1)
      .filter(|(_, step)| matches!(step.op, Op::Branch(_)))
      .map(|(at, _)| at)
      .take(2)
      .collect::<Vec<usize>>();
   let [missing, returned_none] = branches[..] else {
      return None;
   };
   let (Op::Branch(empty), Op::Branch(also)) = (steps[missing].op, steps[returned_none].op) else {
      return None;
   };
   let short_je = ix
      .image
      .read(steps[missing].at, 2)
      .is_some_and(|bytes| bytes[0] == 0x74);
   if empty != also
      || !short_je
      || !is_je(ix, &steps[returned_none])
      || !tests_loaded_slot(ix, &steps[..missing])
      || !matches!(steps[returned_none - 1].op, Op::CmpMem {
         offset: 0,
         size: 8,
         value: 0,
         ..
      })
   {
      return None;
   }
   let renders = steps[missing + 1..returned_none]
      .iter()
      .filter(|step| decode(ix, step).is_some_and(|insn| insn.mnemonic() == Mnemonic::Call))
      .count();
   let empty_at = steps.iter().position(|step| step.at == empty)?;
   let builds_empty = steps
      .get(empty_at..empty_at + 2)
      .is_some_and(|tail| tail.iter().any(|step| matches!(step.op, Op::Call(_))));
   if renders != 1 || empty_at <= returned_none || !builds_empty {
      return None;
   }
   let getter = through_thunk(ix, func.callee(&steps[first_call])?);
   let getter = ix.func(getter).ok()?;
   let reads = getter
      .calls()
      .into_iter()
      .filter_map(|callee| ix.func(callee).ok())
      .any(|callee| type_ids(ix, &callee).contains(type_id));
   reads.then_some(steps[missing].at)
}

/// Whether the steps before a branch end in `mov reg, [base]; test reg, reg`.
fn tests_loaded_slot(ix: &Index<'_>, before: &[Step]) -> bool {
   let [.., load, test] = before else {
      return false;
   };
   let Some(slot) = decode(ix, load).filter(|insn| {
      insn.mnemonic() == Mnemonic::Mov
         && insn.op0_kind() == OpKind::Register
         && insn.op0_register().size() == 8
         && insn.op1_kind() == OpKind::Memory
         && insn.memory_index() == Register::None
         && insn.memory_displacement64() == 0
   }) else {
      return false;
   };
   decode(ix, test).is_some_and(|insn| {
      insn.mnemonic() == Mnemonic::Test
         && insn.op0_kind() == OpKind::Register
         && insn.op1_kind() == OpKind::Register
         && insn.op0_register() == slot.op0_register()
         && insn.op1_register() == slot.op0_register()
   })
}

/// The 16-byte `rip`-relative reads of `func` that hold a `TypeId`.
fn type_ids(ix: &Index<'_>, func: &Func<'_>) -> Vec<[u8; TYPE_ID]> {
   func
      .steps()
      .iter()
      .filter_map(|step| decode(ix, step))
      .filter(|insn| {
         (0..insn.op_count()).any(|op| insn.op_kind(op) == OpKind::Memory)
            && insn.memory_base() == Register::RIP
            && insn.memory_size().size() == TYPE_ID
      })
      .filter_map(|insn| {
         ix.image
            .read(usize::try_from(insn.memory_displacement64()).ok()?, TYPE_ID)
      })
      .filter_map(|bytes| <[u8; TYPE_ID]>::try_from(bytes).ok())
      .collect()
}

/// `target`, or where it jumps when it is a lone `jmp rel32` thunk.
fn through_thunk(ix: &Index<'_>, target: usize) -> usize {
   match ix.image.read(target, 5) {
      Some([0xE9, rel @ ..]) => {
         let rel = i32::from_le_bytes([rel[0], rel[1], rel[2], rel[3]]);
         (target + 5).wrapping_add_signed(rel as isize)
      },
      _ => target,
   }
}

/// Whether `step` is a `je`.
fn is_je(ix: &Index<'_>, step: &Step) -> bool {
   decode(ix, step).is_some_and(|insn| insn.mnemonic() == Mnemonic::Je)
}

/// Decodes the one instruction at `step`.
fn decode(ix: &Index<'_>, step: &Step) -> Option<Instruction> {
   let code = ix.image.read(step.at, usize::from(step.len))?;
   Some(Decoder::with_ip(64, code, step.at as u64, DecoderOptions::NONE).decode())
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
   fn locates_the_activity_fallback_on_the_build() {
      let Ok(path) = std::env::var("SUNBIRD_DISCORD_EXE") else {
         return;
      };
      let data = std::fs::read(&path).unwrap();
      let parsed = BinaryFile::parse(&path, &data).unwrap();
      let ix = Index::new(parsed.image(), Isa::X86_64 { win64: true });
      let found = super::section_branch(&ix).unwrap();
      println!("{found:x?}");
      assert_eq!(found.len(), 1);
      assert_eq!(found[0].len, 1);
      assert_eq!(found[0].shipped[0], 0x74);
      assert_eq!(found[0].patched[0], 0xEB);
   }
}
