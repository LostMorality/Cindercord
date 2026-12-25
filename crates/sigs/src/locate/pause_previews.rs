//! What pauses stream and video previews while Discord is out of sight or out
//! of focus, for the `never-pause-previews` tweak.
//!
//! `discord-desktop-workspace` works out whether calls count as visible from
//! its windows, and tells the renderer and each account's client. Hidden calls
//! stop drawing at once, and 30 s later the voice engine stops incoming video
//! and Go Live. A picture-in-picture window already counts as visible, so both
//! functions have that way out:
//!
//! ```text
//! calls_visible(self, pop_outs):      ; logs "video: app visibility for calls changed"
//!    cmp  hidden, 1
//!    jne  visible                     ; jumps always when patched
//!    ..                               ; pop-outs, pins, picture-in-picture
//! account_hidden(self, .., account) -> bool:
//!    ..                               ; false for an account with a pop-out
//!    test has_window, has_window
//!    je   windows                     ; jumps nowhere when patched
//!    xor  eax, eax
//!    ret
//! windows:
//!    ..                               ; false for the main window's account
//!    mov  al, [self + pip_open]
//!    xor  al, 1
//!    ret
//! ```
//!
//! An account whose calls are never hidden is also never put in the background
//! once its windows were covered for long, which would hide its calls too.
//!
//! The account's own stream is another matter. "Pause my stream preview when
//! Discord isn't focused" is on by default, and two places in
//! `discord-desktop-voice` read it: the picture-in-picture window's update,
//! which `voice/video.rs` calls, and the call's tiles (`voice/call_body.rs`).
//!
//! ```text
//! mov  paused, [settings + pause]     ; picture-in-picture
//! ..
//! and  paused, unfocused              ; `xor paused, paused` when patched
//! and  paused, not_popped_out
//!
//! cmp  byte [settings + pause], 0     ; call_body.rs
//! je   playing
//! ..
//! call is_window_active
//! test al, al
//! jne  playing                        ; jumps always when patched
//! ```
//!
//! The setting's offset comes from the stream menu's checkbox for it.

use std::collections::BTreeSet;

use iced_x86::{
   Decoder,
   DecoderOptions,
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
      channel_rows::always_taken,
      rows::decode,
   },
};

const CALLS_VISIBLE: &[u8] = b"video: app visibility for calls changed";
const ACCOUNT_VISIBLE: &[u8] = b"video: account's calls visibility changed";
const PAUSE_SETTING: &[u8] = b"PAUSE_SELF_STREAM_PREVIEW_WHEN_UNFOCUSED";

/// The steps the calls' visibility test starts within.
const HEAD: usize = 14;
/// The most instructions of the leaf that tells whether an account's calls are
/// hidden.
const LEAF_MAX: usize = 32;
/// The most steps between reading the setting and using it.
const TO_USE: usize = 32;
/// The smallest offset of a settings field; smaller ones are a view's own.
const SETTINGS_MIN: u64 = 0x100;

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   if ix.image.format != Format::Pe {
      return Ok("not a Windows build".to_owned());
   }
   never_pause(ix).map(|patches| format!("{patches:x?}"))
}

/// The patches that keep previews playing. Each stands on its own, so any mix
/// of written and unwritten ones only pauses some previews.
pub fn never_pause(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   if !matches!(ix.isa, Isa::X86_64 { win64: true }) || ix.image.format != Format::Pe {
      return Err("the preview pause is only mapped on Windows x86-64".to_owned());
   }
   let setting = setting_offset(ix)?;
   Ok(vec![
      calls_visible(ix)?,
      account_visible(ix)?,
      pip_pause(ix, setting)?,
      tile_pause(ix, setting)?,
   ])
}

fn calls_visible(ix: &Index<'_>) -> Found<CodePatch> {
   let func = ix.literal(CALLS_VISIBLE).one("calls visibility update")?;
   let code = code(ix, &func);
   let first = code
      .iter()
      .take(HEAD)
      .position(|(_, insn)| is_conditional(insn))
      .ok_or_else(|| format!("no test at the start of {func:?}"))?;
   let (step, jump) = &code[first];
   let tests_hidden = first
      .checked_sub(1)
      .map(|at| &code[at].1)
      .is_some_and(|insn| {
         insn.mnemonic() == Mnemonic::Cmp
            && insn.op0_kind() == OpKind::Register
            && insn.op0_register().size() == 1
            && insn.op1_kind() == OpKind::Immediate8
            && insn.immediate8() == 1
      });
   // The visible side marks the calls shown and keeps that in a register.
   let shows = code
      .iter()
      .skip_while(|(step, _)| step.at as u64 != jump.near_branch_target())
      .take(5)
      .any(|(_, insn)| {
         insn.mnemonic() == Mnemonic::Mov
            && insn.op0_kind() == OpKind::Register
            && insn.op0_register().size() == 1
            && insn.op1_kind() == OpKind::Immediate8
            && insn.immediate8() == 1
      });
   if jump.mnemonic() != Mnemonic::Jne || !tests_hidden || !shows {
      return Err(format!(
         "{func:?} does not start by testing for hidden windows"
      ));
   }
   jump_always(ix, step)
}

fn account_visible(ix: &Index<'_>) -> Found<CodePatch> {
   let func = ix
      .literal(ACCOUNT_VISIBLE)
      .one("account calls visibility update")?;
   let mut leaves = code(ix, &func)
      .iter()
      .filter(|(_, insn)| {
         insn.mnemonic() == Mnemonic::Call && insn.op0_kind() == OpKind::NearBranch64
      })
      .map(|(_, insn)| insn.near_branch_target())
      .collect::<Vec<u64>>();
   leaves.sort_unstable();
   leaves.dedup();
   let sites = leaves
      .into_iter()
      .filter_map(|leaf| never_hidden(&leaf_code(ix, leaf)?))
      .collect::<Vec<u64>>();
   let [site] = sites[..] else {
      return Err(format!(
         "{} calls of {func:?} answer whether an account's calls are hidden, expected one",
         sites.len()
      ));
   };
   let site = usize::try_from(site).map_err(|err| err.to_string())?;
   CodePatch::at(ix, site, &[0])
}

/// The code from `at` to its last `ret`: a leaf has no unwind entry to bound
/// it, so it ends at the first `ret` no jump goes past.
fn leaf_code(ix: &Index<'_>, at: u64) -> Option<Vec<Instruction>> {
   let start = usize::try_from(at).ok()?;
   let bytes = (16..=LEAF_MAX * 8)
      .rev()
      .step_by(8)
      .find_map(|len| ix.image.read(start, len))?;
   leaf(bytes, at)
}

fn leaf(bytes: &[u8], at: u64) -> Option<Vec<Instruction>> {
   let mut code = Vec::new();
   let mut furthest = at;
   for insn in Decoder::with_ip(64, bytes, at, DecoderOptions::NONE)
      .iter()
      .take(LEAF_MAX)
   {
      if insn.is_invalid() || matches!(insn.mnemonic(), Mnemonic::Call | Mnemonic::Push) {
         return None;
      }
      if is_conditional(&insn) {
         furthest = furthest.max(insn.near_branch_target());
      }
      let ends = insn.mnemonic() == Mnemonic::Ret && insn.ip() >= furthest;
      code.push(insn);
      if ends {
         return Some(code);
      }
   }
   None
}

/// The displacement byte of the leaf's `je` over `xor eax, eax; ret`. Without
/// the jump, every way through the leaf answers no.
fn never_hidden(code: &[Instruction]) -> Option<u64> {
   let [.., load, flip, ret] = code else {
      return None;
   };
   let answers = load.mnemonic() == Mnemonic::Mov
      && load.op0_register() == Register::AL
      && load.op1_kind() == OpKind::Memory
      && load.memory_base() == Register::RCX
      && flip.mnemonic() == Mnemonic::Xor
      && flip.op0_register() == Register::AL
      && flip.op1_kind() == OpKind::Immediate8
      && flip.immediate8() == 1
      && ret.mnemonic() == Mnemonic::Ret;
   let at = code.windows(4).position(|run| {
      let [jump, zero, ret, window] = run else {
         return false;
      };
      jump.mnemonic() == Mnemonic::Je
         && jump.is_jcc_short()
         && zero.mnemonic() == Mnemonic::Xor
         && zero.op0_register() == Register::EAX
         && zero.op1_register() == Register::EAX
         && ret.mnemonic() == Mnemonic::Ret
         && jump.near_branch_target() == window.ip()
         && tests_field(window)
   })?;
   // Nothing before it gets past it, except to return.
   let guarded = code[..at].iter().all(|insn| {
      !insn.is_jcc_short_or_near()
         || insn.near_branch_target() <= code[at].ip()
         || code
            .iter()
            .any(|to| to.ip() == insn.near_branch_target() && to.mnemonic() == Mnemonic::Ret)
   });
   let tests = code[at..].iter().filter(|insn| tests_field(insn)).count();
   (answers && guarded && tests >= 3).then(|| code[at].next_ip() - 1)
}

/// `cmp byte [self + n], imm`.
fn tests_field(insn: &Instruction) -> bool {
   insn.mnemonic() == Mnemonic::Cmp
      && insn.op0_kind() == OpKind::Memory
      && insn.memory_size().size() == 1
      && insn.memory_base() == Register::RCX
}

/// Where the voice settings keep "pause my stream preview": the byte the
/// stream menu reads last before it loads the checkbox's label.
fn setting_offset(ix: &Index<'_>) -> Found<u64> {
   let func = ix.literal(PAUSE_SETTING).one("stream preview menu row")?;
   let code = code(ix, &func);
   let labels = ix
      .text(PAUSE_SETTING)
      .into_iter()
      .map(|at| at as u64)
      .collect::<Vec<u64>>();
   let label = code
      .iter()
      .position(|(_, insn)| {
         insn.mnemonic() == Mnemonic::Lea
            && insn.is_ip_rel_memory_operand()
            && labels.contains(&insn.ip_rel_memory_address())
      })
      .ok_or_else(|| format!("no label load decodes in {func:?}"))?;
   code[..label]
      .iter()
      .rev()
      .find_map(|(_, insn)| reads_byte(insn).filter(|_| insn.mnemonic() == Mnemonic::Mov))
      .ok_or_else(|| format!("no setting is read before the label in {func:?}"))
}

fn pip_pause(ix: &Index<'_>, setting: u64) -> Found<CodePatch> {
   let mut callees = ix
      .source("voice/video.rs")
      .iter()
      .flat_map(Func::calls)
      .collect::<Vec<usize>>();
   callees.sort_unstable();
   callees.dedup();
   let found = callees
      .into_iter()
      .filter_map(|callee| {
         let func = ix.func(callee).ok().filter(|func| func.start == callee)?;
         Some((callee, pip_masks(&code(ix, &func), setting)?))
      })
      .collect::<Vec<_>>();
   let [(func, masks)] = &found[..] else {
      return Err(format!(
         "{} picture-in-picture updates read the preview setting, expected one",
         found.len()
      ));
   };
   // Any one of the masks clears the flag, so the first that a thread can see
   // change whole will do.
   masks
      .iter()
      .find_map(|(at, clear)| CodePatch::whole(ix, *at, clear).ok())
      .ok_or_else(|| format!("every pause mask of {func:#x} straddles a word"))
}

/// Each `and paused, reg` after `paused` is read from the setting, with the
/// `xor paused, paused` of the same length.
fn pip_masks(code: &[(Step, Instruction)], setting: u64) -> Option<Vec<(usize, [u8; 3])>> {
   let read = code.iter().position(|(_, insn)| {
      insn.mnemonic() == Mnemonic::Mov && reads_byte(insn) == Some(setting)
   })?;
   let paused = code[read].1.op0_register();
   let masks = holding(code, read, paused)
      .into_iter()
      .map(|at| &code[at])
      .filter(|(step, insn)| step.len == 3 && masks(insn, paused))
      .filter_map(|(step, _)| Some((step.at, clear(paused)?)))
      .collect::<Vec<_>>();
   (!masks.is_empty()).then_some(masks)
}

/// `and paused, reg`.
fn masks(insn: &Instruction, paused: Register) -> bool {
   insn.mnemonic() == Mnemonic::And
      && insn.op0_kind() == OpKind::Register
      && insn.op0_register() == paused
      && insn.op1_kind() == OpKind::Register
}

/// Which of the [`TO_USE`] instructions behind `read` run while `paused` holds
/// what `read` put there, however masked. Other ways through the function that
/// meet these set it to something else first.
fn holding(code: &[(Step, Instruction)], read: usize, paused: Register) -> BTreeSet<usize> {
   /// rax, rcx, rdx and r8 to r11.
   const CALLS_LOSE: u32 = Isa::X86_64 { win64: true }.caller_saved();
   let bit = 1 << paused.full_register().number();
   let window = read + 1..code.len().min(read + 1 + TO_USE);
   let mut next = vec![read + 1];
   let mut seen = BTreeSet::new();
   while let Some(at) = next.pop() {
      if !window.contains(&at) || !seen.insert(at) {
         continue;
      }
      let (step, insn) = &code[at];
      let written = step.writes & bit != 0 && !masks(insn, paused);
      if written || insn.mnemonic() == Mnemonic::Call && CALLS_LOSE & bit != 0 {
         continue;
      }
      let jumps = insn.is_jmp_short_or_near();
      if jumps || is_conditional(insn) {
         let target = insn.near_branch_target();
         next.extend(code.iter().position(|(_, insn)| insn.ip() == target));
      }
      if !jumps && !matches!(insn.mnemonic(), Mnemonic::Ret | Mnemonic::Jmp) {
         next.push(at + 1);
      }
   }
   seen
}

/// `xor reg, reg` of a byte register, with the prefix that makes it three
/// bytes.
const fn clear(reg: Register) -> Option<[u8; 3]> {
   let number = match reg {
      Register::SPL | Register::BPL | Register::SIL | Register::DIL => {
         4 + (reg as u8 - Register::SPL as u8)
      },
      Register::R8L
      | Register::R9L
      | Register::R10L
      | Register::R11L
      | Register::R12L
      | Register::R13L
      | Register::R14L
      | Register::R15L => 8 + (reg as u8 - Register::R8L as u8),
      Register::AL | Register::CL | Register::DL | Register::BL => reg as u8 - Register::AL as u8,
      _ => return None,
   };
   let high = number >> 3;
   let low = number & 7;
   Some([0x40 | high << 2 | high, 0x30, 0xC0 | low << 3 | low])
}

fn tile_pause(ix: &Index<'_>, setting: u64) -> Found<CodePatch> {
   let pause = |code: &[(Step, Instruction)]| {
      let read = code.iter().position(|(_, insn)| {
         insn.mnemonic() == Mnemonic::Cmp
            && insn.op1_kind() == OpKind::Immediate8
            && insn.immediate8() == 0
            && reads_byte(insn) == Some(setting)
      })?;
      let asks = &code[read + 1..code.len().min(read + 1 + TO_USE)];
      let at = asks.windows(2).position(|pair| {
         let (test, jump) = (&pair[0].1, &pair[1].1);
         test.mnemonic() == Mnemonic::Test
            && test.op0_register() == Register::AL
            && test.op1_register() == Register::AL
            && jump.mnemonic() == Mnemonic::Jne
      })?;
      // The focus test is the last call before it.
      let call = asks[..at]
         .iter()
         .rfind(|(_, insn)| !matches!(insn.mnemonic(), Mnemonic::Nop))?;
      (call.1.mnemonic() == Mnemonic::Call).then_some(asks[at + 1].0)
   };
   let found = ix
      .source("voice/call_body.rs")
      .iter()
      .filter_map(|func| pause(&code(ix, func)))
      .collect::<Vec<Step>>();
   let [step] = &found[..] else {
      return Err(format!(
         "{} call tiles read the preview setting, expected one",
         found.len()
      ));
   };
   jump_always(ix, step)
}

fn code(ix: &Index<'_>, func: &Func<'_>) -> Vec<(Step, Instruction)> {
   func
      .steps()
      .into_iter()
      .filter_map(|step| decode(ix, &step).map(|insn| (step, insn)))
      .collect()
}

fn jump_always(ix: &Index<'_>, step: &Step) -> Found<CodePatch> {
   let bytes = ix
      .image
      .read(step.at, usize::from(step.len))
      .ok_or_else(|| format!("{:#x} is unmapped", step.at))?;
   let patched =
      always_taken(bytes).ok_or_else(|| format!("the jump at {:#x} is {bytes:x?}", step.at))?;
   CodePatch::whole(ix, step.at, patched)
}

/// The offset of the one byte `insn` reads of a struct behind a register that
/// is not the frame's.
fn reads_byte(insn: &Instruction) -> Option<u64> {
   ((0..insn.op_count()).any(|op| insn.op_kind(op) == OpKind::Memory)
      && insn.op_kind(0) != OpKind::Memory
      || insn.mnemonic() == Mnemonic::Cmp && insn.op0_kind() == OpKind::Memory)
      .then_some(insn)
      .filter(|insn| {
         insn.memory_size().size() == 1
            && !matches!(
               insn.memory_base(),
               Register::None | Register::RBP | Register::RSP | Register::RIP
            )
            && insn.memory_index() == Register::None
      })
      .map(Instruction::memory_displacement64)
      .filter(|offset| *offset >= SETTINGS_MIN)
}

const fn is_conditional(insn: &Instruction) -> bool {
   insn.is_jcc_short_or_near()
}

#[cfg(test)]
mod tests {
   use super::*;

   /// The leaf of 2.0.102113, with its first test's stack argument.
   const LEAF: &[u8] = &[
      0x4C, 0x8B, 0x54, 0x24, 0x28, // mov r10, [rsp+28h]
      0x45, 0x84, 0xC9, // test r9b, r9b
      0x74, 0x03, // je +3
      0x31, 0xC0, 0xC3, // xor eax, eax; ret
      0x80, 0x79, 0x18, 0x00, // cmp byte [rcx+18h], 0
      0x75, 0x0C, // jne
      0x80, 0x79, 0x19, 0x00, // cmp byte [rcx+19h], 0
      0x75, 0x06, // jne
      0x80, 0x79, 0x1A, 0x00, // cmp byte [rcx+1Ah], 0
      0x74, 0x03, // je
      0x31, 0xC0, 0xC3, // xor eax, eax; ret
      0x8A, 0x81, 0x39, 0x01, 0x00, 0x00, // mov al, [rcx+139h]
      0x34, 0x01, // xor al, 1
      0xC3, // ret
      0xCC, 0xCC,
   ];

   #[test]
   fn the_leafs_first_jump_is_what_gets_patched() {
      let code = leaf(LEAF, 0x1000).unwrap();
      assert_eq!(code.last().unwrap().ip(), 0x1000 + LEAF.len() as u64 - 3);
      assert_eq!(never_hidden(&code), Some(0x1009));
      let mut patched = LEAF.to_vec();
      patched[9] = 0;
      let code = leaf(&patched, 0x1000).unwrap();
      assert_eq!(code[2].near_branch_target(), code[3].ip());
      assert_eq!(never_hidden(&code), None);
   }

   #[test]
   fn a_leaf_with_fewer_tests_is_another_function() {
      assert_eq!(never_hidden(&leaf(&LEAF[19..], 0x1000).unwrap()), None);
   }

   #[test]
   fn a_function_with_calls_is_no_leaf() {
      assert!(leaf(&[0xE8, 0, 0, 0, 0, 0xC3], 0x1000).is_none());
      assert!(leaf(&[0x56, 0x5E, 0xC3], 0x1000).is_none());
   }

   #[test]
   fn clearing_a_byte_register_decodes_back() {
      for reg in [
         Register::AL,
         Register::BL,
         Register::SIL,
         Register::DIL,
         Register::R8L,
         Register::R15L,
      ] {
         let bytes = clear(reg).unwrap();
         let insn = Decoder::with_ip(64, &bytes, 0, DecoderOptions::NONE).decode();
         assert_eq!(
            (
               insn.mnemonic(),
               insn.len(),
               insn.op0_register(),
               insn.op1_register()
            ),
            (Mnemonic::Xor, 3, reg, reg)
         );
      }
      assert_eq!(clear(Register::AH), None);
      assert_eq!(clear(Register::EAX), None);
   }

   /// The masks in `bytes`, with 430h for the setting.
   fn masked(bytes: &[u8]) -> Option<Vec<usize>> {
      const BASE: usize = crate::index::test_image::BASE;
      let isa = Isa::X86_64 { win64: true };
      let image = crate::index::test_image::image(Format::Pe, bytes.to_vec());
      let code = crate::index::op::decode(&image, isa, BASE, BASE + bytes.len())
         .into_iter()
         .map(|step| {
            let from = &bytes[step.at - BASE..];
            let insn = Decoder::with_ip(64, from, step.at as u64, DecoderOptions::NONE).decode();
            (step, insn)
         })
         .collect::<Vec<_>>();
      pip_masks(&code, 0x430).map(|found| found.iter().map(|(at, _)| at - BASE).collect())
   }

   #[test]
   fn only_what_was_read_is_masked() {
      // mov r10b, [rsi+430h]
      const READ: [u8; 7] = [0x44, 0x8A, 0x96, 0x30, 4, 0, 0];
      // and r10b, al
      const MASK: [u8; 3] = [0x41, 0x20, 0xC2];
      let run = |between: &[u8]| masked(&[&READ, between, &MASK, &MASK, &[0xC3]].concat());
      assert_eq!(run(&[]), Some(vec![7, 10]));
      // mov r10d, eax
      assert_eq!(run(&[0x41, 0x89, 0xC2]), None);
      // call, which r10 does not outlive
      assert_eq!(run(&[0xE8, 0, 0, 0, 0]), None);
   }

   /// The masks of 2.0.102113, which other ways reach with the flag set.
   #[test]
   fn a_way_around_the_setting_leaves_its_masks() {
      let code = [
         &[0x40, 0x8A, 0xBF, 0x30, 4, 0, 0][..], // mov dil, [rdi+430h]
         &[0xEB, 0x03],                          // jmp +3
         &[0x40, 0xB7, 0x01],                    // mov dil, 1
         &[0xE8, 0, 0, 0, 0],                    // call
         &[0x48, 0x85, 0xC0],                    // test rax, rax
         &[0x74, 0x04],                          // je +4
         &[0x31, 0xFF],                          // xor edi, edi
         &[0xEB, 0x06],                          // jmp past the masks
         &[0x44, 0x20, 0xFF],                    // and dil, r15b
         &[0x40, 0x20, 0xC7],                    // and dil, al
         &[0xC3],
      ]
      .concat();
      assert_eq!(masked(&code), Some(vec![26, 29]));
   }

   #[test]
   fn only_a_large_struct_offset_is_a_setting() {
      let one = |bytes: &[u8]| Decoder::with_ip(64, bytes, 0, DecoderOptions::NONE).decode();
      // mov dil, [rdi+430h]
      assert_eq!(
         reads_byte(&one(&[0x40, 0x8A, 0xBF, 0x30, 4, 0, 0])),
         Some(0x430)
      );
      // cmp byte [rdi+430h], 0
      assert_eq!(
         reads_byte(&one(&[0x80, 0xBF, 0x30, 4, 0, 0, 0])),
         Some(0x430)
      );
      // mov [rdi+430h], al
      assert_eq!(reads_byte(&one(&[0x88, 0x87, 0x30, 4, 0, 0])), None);
      // mov al, [rbp+430h]
      assert_eq!(reads_byte(&one(&[0x8A, 0x85, 0x30, 4, 0, 0])), None);
      // mov al, [rax+39h]
      assert_eq!(reads_byte(&one(&[0x8A, 0x40, 0x39])), None);
   }
}
