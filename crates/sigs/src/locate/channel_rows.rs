//! The pass that picks which channels a server's channel list shows, for the
//! `hide-collapsed-channels` and `show-resource-channels` tweaks.
//!
//! `libdiscord/crates/channels/src/lib.rs` walks a server's categories. Each
//! channel and thread gets a level: 0 is hidden with the muted ones, 1 shows
//! only while its category is open, 2 always shows (unread, mentioned, open or
//! in use, and every thread). When a category's rows are done, the pass hands
//! them to a filter that keeps the ones at or above a threshold, 1 for an open
//! category and 2 for a collapsed one:
//!
//! ```text
//! inc  collapsed               ; 0 or 1, now 1 or 2
//! mov  [threshold], collapsed
//! ..
//! lea  rax, [threshold]
//! mov  [rows + 0x20], rax
//! ..
//! lea  rdx, [rows]
//! call keep_rows               ; fn(&mut list, &mut rows)
//! ```
//!
//! The category's own row was pushed before. No row is above 2, so a threshold
//! of 3 leaves a collapsed category with none.
//!
//! On a server with onboarding, whose Server Guide hides its resources, the
//! same pass drops channels flagged `IS_GUILD_RESOURCE_CHANNEL` (1 << 7)
//! before they get a level:
//!
//! ```text
//! cmp  byte [hides_resources], 0
//! je   opted_in
//! ..
//! call is_resource             ; fn(state, channel) -> bool
//! ..                           ; dropped unless open
//! opted_in:
//! or   cl, [no_onboarding]     ; the test every other server's channels get
//! ```
//!
//! With that `je` always taken, a resource channel is listed like any other.

use iced_x86::{
   Instruction,
   Mnemonic,
   OpKind,
   Register,
};
use phoenix_hook::image::Format;

use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
      Step,
   },
   locate::{
      CodePatch,
      rows::decode,
   },
};

/// The channel kinds that show in a collapsed category while unread, as bits.
const UNREAD_KINDS: u32 = 0x29_DC21;
/// `IS_GUILD_RESOURCE_CHANNEL`'s bit.
const RESOURCE_BIT: u64 = 7;
/// Where a filter's rows keep the pointer to its threshold.
pub const THRESHOLD: usize = 0x20;
/// The most steps between the threshold's `inc` and the filter's call.
const TO_FILTER: usize = 36;
/// The most steps between the resource test's `je` and its call.
const TO_RESOURCE: usize = 5;
/// The channel flag getters are a map lookup and a bit.
const GETTER_MAX: usize = 0x80;

/// What `sigscan` prints for the collapsed categories' filter.
pub fn probe_filter(ix: &Index<'_>) -> Found<String> {
   if ix.image.format != Format::Pe {
      return Ok("not a Windows build".to_owned());
   }
   filter_call(ix).map(|site| format!("call {site:#x}"))
}

/// What `sigscan` prints for the resource channels' test.
pub fn probe_resources(ix: &Index<'_>) -> Found<String> {
   if ix.image.format != Format::Pe {
      return Ok("not a Windows build".to_owned());
   }
   resource_test(ix).map(|patches| format!("{patches:x?}"))
}

/// The call that keeps a category's shown rows: `fn(&mut list, &mut rows)`,
/// with the `u8` threshold behind the pointer at `rows` + [`THRESHOLD`].
pub fn filter_call(ix: &Index<'_>) -> Found<usize> {
   let pass = pass(ix)?;
   let code = code(ix, &pass);
   let sites = (0..code.len())
      .filter_map(|at| filter_after(&code, at))
      .collect::<Vec<usize>>();
   let [site] = sites[..] else {
      return Err(format!(
         "{} row filters in {pass:?}, expected one",
         sites.len()
      ));
   };
   let target = code[site].1.near_branch_target();
   let filter = ix.func(usize::try_from(target).map_err(|err| err.to_string())?)?;
   if !compares_threshold(&self::code(ix, &filter)) {
      return Err(format!(
         "{filter:?} does not compare rows with their threshold"
      ));
   }
   Ok(code[site].0.at)
}

/// The patch that stops the channel list from leaving out resource channels.
pub fn resource_test(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   let pass = pass(ix)?;
   let code = code(ix, &pass);
   let tests = (1..code.len())
      .filter(|&at| {
         is_unset_test(&code[at - 1].1)
            && code[at].1.mnemonic() == Mnemonic::Je
            && code[at + 1..].iter().take(TO_RESOURCE).any(|(_, insn)| {
               insn.mnemonic() == Mnemonic::Call
                  && insn.op0_kind() == OpKind::NearBranch64
                  && is_resource_getter(ix, insn.near_branch_target())
            })
      })
      .collect::<Vec<usize>>();
   let [test] = tests[..] else {
      return Err(format!(
         "{} resource tests in {pass:?}, expected one",
         tests.len()
      ));
   };
   let (step, insn) = &code[test];
   if insn.near_branch_target() <= step.at as u64 {
      return Err(format!(
         "the resource test's `je` at {:#x} goes back",
         step.at
      ));
   }
   let bytes = ix
      .image
      .read(step.at, usize::from(step.len))
      .ok_or_else(|| format!("{:#x} is unmapped", step.at))?;
   let patched =
      always_taken(bytes).ok_or_else(|| format!("the `je` at {:#x} is {bytes:x?}", step.at))?;
   Ok(vec![CodePatch::whole(ix, step.at, patched)?])
}

fn pass<'ix>(ix: &'ix Index<'ix>) -> Found<Func<'ix>> {
   if !matches!(ix.isa, Isa::X86_64 { win64: true }) || ix.image.format != Format::Pe {
      return Err("the channel list's pass is only mapped on Windows x86-64".to_owned());
   }
   ix.source("libdiscord/crates/channels/src/lib.rs")
      .filter(|func| {
         code(ix, func).iter().any(|(_, insn)| {
            insn.mnemonic() == Mnemonic::Mov
               && insn.op1_kind() == OpKind::Immediate32
               && insn.immediate32() == UNREAD_KINDS
         })
      })
      .one("channel list pass")
}

fn code(ix: &Index<'_>, func: &Func<'_>) -> Vec<(Step, Instruction)> {
   func
      .steps()
      .into_iter()
      .filter_map(|step| decode(ix, &step).map(|insn| (step, insn)))
      .collect()
}

/// The index of the filter call the `inc` at `at` sets the threshold of.
fn filter_after(code: &[(Step, Instruction)], at: usize) -> Option<usize> {
   let inc = &code[at].1;
   if inc.mnemonic() != Mnemonic::Inc || inc.op0_kind() != OpKind::Register {
      return None;
   }
   let raised = inc.op0_register();
   let store = &code.get(at + 1)?.1;
   if raised.size() != 1
      || store.mnemonic() != Mnemonic::Mov
      || store.op1_kind() != OpKind::Register
      || store.op1_register() != raised
   {
      return None;
   }
   let threshold = frame_slot(store)?;
   let after = &code[at + 2..code.len().min(at + 2 + TO_FILTER)];
   // `lea reg, [threshold]`, then `mov [rows + THRESHOLD], reg`.
   let pointer = after.iter().position(|(_, insn)| {
      insn.mnemonic() == Mnemonic::Lea && frame_slot(insn) == Some(threshold)
   })?;
   let held = after[pointer].1.op0_register();
   let kept = &after.get(pointer + 1)?.1;
   if kept.mnemonic() != Mnemonic::Mov
      || kept.op1_kind() != OpKind::Register
      || kept.op1_register() != held
   {
      return None;
   }
   let rows = frame_slot(kept)?.wrapping_sub(THRESHOLD as u64);
   let call = after[pointer..]
      .iter()
      .position(|(_, insn)| insn.mnemonic() == Mnemonic::Call)?
      + pointer;
   let passes_rows = after[pointer..call].iter().any(|(_, insn)| {
      insn.mnemonic() == Mnemonic::Lea
         && insn.op0_register() == Register::RDX
         && frame_slot(insn) == Some(rows)
   });
   (passes_rows && after[call].1.op0_kind() == OpKind::NearBranch64).then_some(at + 2 + call)
}

/// Whether the filter loads a pointer from [`THRESHOLD`] and drops the rows
/// whose level is below the byte behind it.
fn compares_threshold(code: &[(Step, Instruction)]) -> bool {
   code.iter().enumerate().any(|(at, (_, load))| {
      load.mnemonic() == Mnemonic::Mov
         && load.op0_kind() == OpKind::Register
         && load.op0_register().size() == 8
         && load.op1_kind() == OpKind::Memory
         && load.memory_displacement64() == THRESHOLD as u64
         && load.memory_index() == Register::None
         && code[at + 1..].windows(2).any(|pair| {
            let (compare, below) = (&pair[0].1, &pair[1].1);
            compare.mnemonic() == Mnemonic::Cmp
               && compare.op0_kind() == OpKind::Register
               && compare.op0_register().size() == 1
               && compare.op1_kind() == OpKind::Memory
               && compare.memory_base() == load.op0_register()
               && compare.memory_displacement64() == 0
               && below.mnemonic() == Mnemonic::Jb
         })
   })
}

/// Whether `target` reads bit [`RESOURCE_BIT`] of one byte of a channel.
fn is_resource_getter(ix: &Index<'_>, target: u64) -> bool {
   let Some(func) = usize::try_from(target)
      .ok()
      .and_then(|target| ix.func(target).ok().filter(|func| func.start == target))
   else {
      return false;
   };
   func.size() < GETTER_MAX
      && code(ix, &func)
         .windows(2)
         .any(|pair| takes_resource_bit(&pair[0].1, &pair[1].1))
}

/// `movzx reg, byte [mem]; shr reg8, RESOURCE_BIT`.
fn takes_resource_bit(load: &Instruction, shift: &Instruction) -> bool {
   load.mnemonic() == Mnemonic::Movzx
      && load.op1_kind() == OpKind::Memory
      && load.memory_size().size() == 1
      && shift.mnemonic() == Mnemonic::Shr
      && shift.op0_register().size() == 1
      && shift.op0_register().full_register() == load.op0_register().full_register()
      && shift.op1_kind() == OpKind::Immediate8
      && u64::from(shift.immediate8()) == RESOURCE_BIT
}

/// `cmp byte [frame], 0`.
fn is_unset_test(insn: &Instruction) -> bool {
   insn.mnemonic() == Mnemonic::Cmp
      && insn.memory_size().size() == 1
      && frame_slot(insn).is_some()
      && insn.op1_kind() == OpKind::Immediate8
      && insn.immediate8() == 0
}

/// The offset from `rbp` of the memory `insn` has an operand in.
fn frame_slot(insn: &Instruction) -> Option<u64> {
   (0..insn.op_count())
      .any(|op| insn.op_kind(op) == OpKind::Memory)
      .then_some(insn)
      .filter(|insn| insn.memory_base() == Register::RBP && insn.memory_index() == Register::None)
      .map(Instruction::memory_displacement64)
}

/// The leading bytes that make a `je` or `jne` unconditional: `EB` for a short
/// one, `nop` and `E9` for a near one, which keeps its `rel32`.
pub(crate) const fn always_taken(bytes: &[u8]) -> Option<&'static [u8]> {
   match bytes {
      [0x74 | 0x75, _] => Some(&[0xEB]),
      [0x0F, 0x84 | 0x85, _, _, _, _] => Some(&[0x90, 0xE9]),
      _ => None,
   }
}

#[cfg(test)]
mod tests {
   use iced_x86::{
      Decoder,
      DecoderOptions,
   };

   use super::*;

   fn one(bytes: &[u8]) -> Instruction {
      Decoder::with_ip(64, bytes, 0x1000, DecoderOptions::NONE).decode()
   }

   #[test]
   fn a_jump_is_made_unconditional_in_place() {
      assert_eq!(always_taken(&[0x74, 0x34]), Some(&[0xEB][..]));
      assert_eq!(always_taken(&[0x75, 0x34]), Some(&[0xEB][..]));
      assert_eq!(
         always_taken(&[0x0F, 0x84, 1, 0, 0, 0]),
         Some(&[0x90, 0xE9][..])
      );
      assert_eq!(always_taken(&[0x72, 0x34]), None);
      assert_eq!(always_taken(&[0xEB, 0x34]), None);
      assert_eq!(one(&[0x90, 0xE9, 1, 0, 0, 0]).mnemonic(), Mnemonic::Nop);
      // The near jump ends where the shipped one did, so it lands there too.
      assert_eq!(
         Decoder::with_ip(64, &[0xE9, 1, 0, 0, 0], 0x1001, DecoderOptions::NONE)
            .decode()
            .near_branch_target(),
         one(&[0x0F, 0x84, 1, 0, 0, 0]).near_branch_target(),
      );
   }

   #[test]
   fn a_shift_by_a_register_reads_no_bit() {
      // movzx eax, byte [rcx]
      let load = one(&[0x0F, 0xB6, 0x01]);
      let by = u8::try_from(RESOURCE_BIT).unwrap();
      // shr al, RESOURCE_BIT
      assert!(takes_resource_bit(&load, &one(&[0xC0, 0xE8, by])));
      // shr al, cl
      assert!(!takes_resource_bit(&load, &one(&[0xD2, 0xE8])));
   }

   #[test]
   fn only_a_frame_byte_against_zero_is_the_hidden_test() {
      // cmp byte [rbp+25Ch], 0
      assert!(is_unset_test(&one(&[0x80, 0xBD, 0x5C, 2, 0, 0, 0])));
      // cmp byte [rbp+25Ch], 1
      assert!(!is_unset_test(&one(&[0x80, 0xBD, 0x5C, 2, 0, 0, 1])));
      // cmp byte [rax+10h], 0
      assert!(!is_unset_test(&one(&[0x80, 0x78, 0x10, 0])));
      // cmp qword [rbp+70h], 0
      assert!(!is_unset_test(&one(&[0x48, 0x83, 0x7D, 0x70, 0])));
   }
}
