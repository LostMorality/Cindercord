//! The server channel list's "Suggested" section, which the
//! `remove-channel-suggestions` tweak leaves out, as Equicord's `EquiTweaks`
//! does with Remove Channel Suggestions on.
//!
//! The channel list's entry builder
//! (`discord-desktop-channel-list-view/src/entries.rs`) gets the sorted
//! channels with the suggested ones as a range `start..end` in the middle. It
//! walks `0..start`, then `end..len`, and once it reaches `start` it calls the
//! one function loading `suggested-header`, which pushes the header row, every
//! row in `start..end` and `divider-suggested`. A flag keeps that to once, and
//! starts true when the range is empty:
//!
//! ```text
//! mov  rax, [rcx]        ; start
//! mov  r15, [rcx + 8]    ; end
//! cmp  r15, rax
//! sete flag              ; nothing suggested
//! ..
//! mov  flag, 1           ; right before each call to the section
//! call suggested_section
//! ..
//! test flag, 1           ; after the walk, when `start` was never reached
//! jne  done
//! call suggested_section
//! ```
//!
//! The patch turns `sete` (`0F 94`) into `setno` (`0F 91`). `cmp` of two
//! indices below `isize::MAX` never overflows, so the flag always starts true:
//! the builder skips the section and its rows the same way it does for a
//! server with nothing suggested. Only the opcode byte changes, which a thread
//! runs old or new whole.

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
      Index,
      Isa,
      Op,
      Step,
   },
   locate::CodePatch,
};

/// The id only the suggested section loads.
const HEADER: &[u8] = b"suggested-header";
/// The divider id only the suggested section loads.
const DIVIDER: &[u8] = b"divider-suggested";
/// The most steps between `mov flag, 1` and the call to the section.
const TO_CALL: usize = 6;
/// The most steps between `test flag, 1` and the call to the section.
const TEST_TO_CALL: usize = 24;

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   suggested_flag(ix).map(|patches| format!("{patches:x?}"))
}

/// The patch that makes the channel list skip its suggested section.
pub fn suggested_flag(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the channel list's suggested section is only located on x86-64".into());
   }
   let section = ix.literal(HEADER).one("suggested channels section")?;
   let divider = ix.literal(DIVIDER).one("suggested channels divider")?;
   if divider.start != section.start {
      return Err(format!(
         "the suggested header loads in {section:?} but its divider in {divider:?}"
      ));
   }
   let sites = ix.call_sites(section.start);
   let builders = ix.funcs(sites.iter().copied());
   let builder = builders.one("channel list entry builder")?;
   let [_, _] = sites[..] else {
      return Err(format!(
         "{} calls to the suggested section {section:?}, expected the walk's and the tail's",
         sites.len()
      ));
   };
   let steps = builder.steps();
   let calls = steps
      .iter()
      .enumerate()
      .filter(|(_, step)| matches!(step.op, Op::Call(target) if target == section.start))
      .map(|(at, _)| at)
      .collect::<Vec<usize>>();
   let [first, last] = calls[..] else {
      return Err(format!(
         "{} calls to {section:?} decode in {builder:?}",
         calls.len()
      ));
   };
   let flag = steps[first.saturating_sub(TO_CALL)..first]
      .iter()
      .filter_map(|step| decode(ix, step))
      .find_map(set_one)
      .ok_or_else(|| {
         format!(
            "no `mov reg8, 1` before the section call at {:#x}",
            steps[first].at
         )
      })?;
   let tested = steps[last.saturating_sub(TEST_TO_CALL)..last]
      .iter()
      .filter_map(|step| decode(ix, step))
      .any(|insn| is_test_one(&insn, flag));
   if !tested {
      return Err(format!(
         "no `test {flag:?}, 1` before the tail's section call at {:#x}",
         steps[last].at
      ));
   }
   let flag_sets = steps[..first]
      .iter()
      .enumerate()
      .filter(|(_, step)| {
         decode(ix, step)
            .is_some_and(|insn| insn.mnemonic() == Mnemonic::Sete && insn.op0_register() == flag)
      })
      .map(|(at, _)| at)
      .collect::<Vec<usize>>();
   let [sete] = flag_sets[..] else {
      return Err(format!(
         "{} `sete {flag:?}` in {builder:?}, expected one",
         flag_sets.len()
      ));
   };
   let compares_indices = sete
      .checked_sub(1)
      .and_then(|at| decode(ix, &steps[at]))
      .is_some_and(|insn| {
         insn.mnemonic() == Mnemonic::Cmp
            && insn.op0_kind() == OpKind::Register
            && insn.op1_kind() == OpKind::Register
            && insn.op0_register().size() == 8
      });
   if !compares_indices {
      return Err(format!(
         "`sete {flag:?}` at {:#x} does not follow a `cmp r64, r64`",
         steps[sete].at
      ));
   }
   let at = steps[sete].at;
   let bytes = ix
      .image
      .read(at, usize::from(steps[sete].len))
      .ok_or_else(|| format!("{at:#x} is unmapped"))?;
   let opcode = setno_site(bytes).ok_or_else(|| format!("`sete` at {at:#x} is {bytes:x?}"))?;
   Ok(vec![CodePatch::at(ix, at + opcode, &[SETNO])?])
}

/// The second opcode byte of `setno`.
const SETNO: u8 = 0x91;

/// Where in `sete r8`'s bytes the `94` opcode byte sits: after an optional
/// REX prefix and the `0F` escape, before a register `ModRM`.
fn setno_site(bytes: &[u8]) -> Option<usize> {
   match bytes {
      [0x0F, 0x94, modrm] if modrm >> 6 == 3 => Some(1),
      [rex, 0x0F, 0x94, modrm] if rex & 0xF0 == 0x40 && modrm >> 6 == 3 => Some(2),
      _ => None,
   }
}

/// The 8-bit register `insn` sets to 1, if it is `mov reg8, 1`.
fn set_one(insn: Instruction) -> Option<Register> {
   (insn.mnemonic() == Mnemonic::Mov
      && insn.op0_kind() == OpKind::Register
      && insn.op0_register().size() == 1
      && matches!(insn.op1_kind(), OpKind::Immediate8)
      && insn.immediate(1) == 1)
      .then(|| insn.op0_register())
}

/// Whether `insn` is `test reg, 1`.
fn is_test_one(insn: &Instruction, reg: Register) -> bool {
   insn.mnemonic() == Mnemonic::Test
      && insn.op0_kind() == OpKind::Register
      && insn.op0_register() == reg
      && insn.op1_kind() == OpKind::Immediate8
      && insn.immediate(1) == 1
}

/// Decodes the one instruction at `step`.
fn decode(ix: &Index<'_>, step: &Step) -> Option<Instruction> {
   let code = ix.image.read(step.at, usize::from(step.len))?;
   Some(Decoder::with_ip(64, code, step.at as u64, DecoderOptions::NONE).decode())
}

#[cfg(test)]
mod tests {
   use super::setno_site;

   #[test]
   fn finds_the_sete_opcode_byte() {
      assert_eq!(setno_site(&[0x40, 0x0F, 0x94, 0xC6]), Some(2));
      assert_eq!(setno_site(&[0x0F, 0x94, 0xC0]), Some(1));
      assert_eq!(setno_site(&[0x0F, 0x94, 0x45]), None);
      assert_eq!(setno_site(&[0x40, 0x0F, 0x95, 0xC6]), None);
   }
}

#[cfg(all(test, feature = "file"))]
mod build_tests {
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
   fn locates_the_suggested_flag_on_the_build() {
      let Ok(path) = std::env::var("SUNBIRD_DISCORD_EXE") else {
         return;
      };
      let data = std::fs::read(&path).unwrap();
      let parsed = BinaryFile::parse(&path, &data).unwrap();
      let ix = Index::new(parsed.image(), Isa::X86_64 { win64: true });
      let found = super::suggested_flag(&ix).unwrap();
      println!("{found:x?}");
      assert_eq!(found.len(), 1);
      assert_eq!(found[0].shipped[..1], [0x94]);
   }
}
