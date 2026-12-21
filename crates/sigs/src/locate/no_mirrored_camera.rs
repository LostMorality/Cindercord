//! The flip the camera preview adds to your own video, which the
//! `no-mirrored-camera` tweak leaves out, as Equicord's `EquiTweaks` does
//! with No Mirrored Camera on.
//!
//! Every video tile draws a frame with the turn its `FrameMeta` carries: a
//! `mirrored` byte and the quarter turns right after it. One small function
//! (`turn` here) reads both and composes them with an extra mirror:
//!
//! ```text
//! turn(frame, flip):
//!    mov r8d, edx                 ; flip
//!    mov al, [rcx + mirrored]
//!    mov dl, [rcx + mirrored + 1] ; quarter turns
//!    mov ecx, eax
//!    jmp compose                  ; mirrored ^= flip, turns = -turns when flip
//! ```
//!
//! The tile for other people's video passes `xor edx, edx`. The camera
//! preview path, the one function logging `video: camera previews fall back
//! to the RGBA path`, passes whether the tile is your own camera:
//!
//! ```text
//! call own_camera_flip           ; al
//! cmp  al, 2
//! jne  draw
//! ..
//! draw: ..
//! mov  edx, eax
//! call turn
//! ```
//!
//! The patch turns that `mov edx, eax` (`89 C2`) into `xor edx, edx`
//! (`31 D2`), so your preview gets the turn the frame carries, the one
//! everyone else sees. `xor` sets flags `call` ignores, `turn` reads none,
//! and both bytes share a word, so a thread runs the old or new pair whole.
//!
//! From 2.0.101652 on `turn` is inlined and the preview calls `compose`
//! itself:
//!
//! ```text
//! mov  cl, [frame + mirrored]
//! mov  dl, [frame + mirrored + 1]
//! ..   stores
//! mov  r8d, eax                  ; 41 89 C0, the flip
//! call compose
//! ```
//!
//! and the `mov r8d, eax` becomes `xor r8d, r8d` (`45 31 C0`), in one word too.
//! Where that `mov`'s first byte ends a word, its other two become
//! `B0 00`, which makes it `mov r8b, 0`: `compose` reads the flip's byte alone.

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
      Index,
      Isa,
      Op,
   },
   locate::CodePatch,
};

/// The log line only the camera preview path loads.
const PREVIEW: &[u8] = b"video: camera previews fall back to the RGBA path";
/// `mov edx, eax`.
const PASS_FLIP: [u8; 2] = [0x89, 0xC2];
/// `xor edx, edx`.
const NO_FLIP: [u8; 2] = [0x31, 0xD2];
/// `mov r8d, eax` and `xor r8d, r8d`, the flip passed to an inlined `turn`.
const PASS_FLIP_R8: [u8; 3] = [0x41, 0x89, 0xC0];
const NO_FLIP_R8: [u8; 3] = [0x45, 0x31, 0xC0];
/// What follows the prefix of `mov r8d, eax` in `mov r8b, 0`.
const NO_FLIP_R8B: [u8; 2] = [0xB0, 0x00];
/// The most steps before `compose`'s call that load the turn.
const INLINE_REACH: usize = 4;
/// The most instructions `compose` may take to reach its `xor al, r8b`.
const COMPOSE_STEPS: usize = 8;

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   preview_flip(ix).map(|patches| format!("{patches:x?}"))
}

/// The patch that stops the camera preview mirroring your own video.
pub fn preview_flip(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the camera preview's flip is only located on x86-64".into());
   }
   let preview = ix.literal(PREVIEW).one("camera preview path")?;
   let steps = preview.steps();
   let decoded = steps
      .iter()
      .map(|step| decode_run(ix, step.at as u64, 1).first().copied())
      .collect::<Vec<_>>();
   let sites = steps
      .iter()
      .enumerate()
      .filter_map(|(at, step)| {
         match step.op {
            Op::Call(target) if is_turn(ix, target) => Some((at, false)),
            Op::Call(target)
               if loads_turn(&decoded[at.saturating_sub(INLINE_REACH)..at])
                  && reaches_compose(ix, target as u64) =>
            {
               Some((at, true))
            },
            _ => None,
         }
      })
      .collect::<Vec<_>>();
   let [(call, inline)] = sites[..] else {
      return Err(format!(
         "{} calls to a frame turn in {preview:?}, expected one",
         sites.len()
      ));
   };
   let mov = call
      .checked_sub(1)
      .map(|at| &steps[at])
      .ok_or_else(|| format!("the frame turn call opens {preview:?}"))?;
   let (pass, none) = if inline {
      (&PASS_FLIP_R8[..], &NO_FLIP_R8[..])
   } else {
      (&PASS_FLIP[..], &NO_FLIP[..])
   };
   let shipped = ix.image.read(mov.at, usize::from(mov.len));
   if shipped != Some(pass) {
      return Err(format!(
         "{:#x} before the frame turn call is {shipped:x?}, not {pass:x?}",
         mov.at
      ));
   }
   let patch = CodePatch::whole(ix, mov.at, none).or_else(|err| {
      if inline {
         CodePatch::whole(ix, mov.at + 1, &NO_FLIP_R8B)
      } else {
         Err(err)
      }
   })?;
   Ok(vec![patch])
}

/// Whether `before`, the instructions before a call, end in `mov r8d, eax`
/// after loading the mirrored byte to `cl` and the turns after it to `dl`
/// from one base, with only stores to memory between.
fn loads_turn(before: &[Option<Instruction>]) -> bool {
   let Some((Some(flip), rest)) = before.split_last() else {
      return false;
   };
   let passes = flip.mnemonic() == Mnemonic::Mov
      && flip.op0_register() == Register::R8D
      && flip.op1_register() == Register::EAX;
   let mut loads = rest.iter().flatten().filter(|insn| insn.op0_kind() == OpKind::Register);
   let (Some(mirrored), Some(turns), None) = (loads.next(), loads.next(), loads.next()) else {
      return false;
   };
   passes
      && is_byte_load(mirrored, Register::CL)
      && is_byte_load(turns, Register::DL)
      && mirrored.memory_base() == turns.memory_base()
      && turns.memory_displacement64() == mirrored.memory_displacement64() + 1
      && rest.iter().flatten().all(|insn| {
         insn.op0_kind() == OpKind::Register || insn.mnemonic() == Mnemonic::Mov
      })
}

/// Whether `addr` is `turn`: it moves the flip to `r8d`, loads the mirrored
/// byte and the turns after it from one base, and goes on to `compose`.
fn is_turn(ix: &Index<'_>, addr: usize) -> bool {
   let head = decode_run(ix, addr as u64, 5);
   let [flip, mirrored, turns, arg, next] = &head[..] else {
      return false;
   };
   let moves_flip = flip.mnemonic() == Mnemonic::Mov
      && flip.op0_register() == Register::R8D
      && flip.op1_register() == Register::EDX;
   let reads_turn = is_byte_load(mirrored, Register::AL)
      && is_byte_load(turns, Register::DL)
      && mirrored.memory_base() == turns.memory_base()
      && turns.memory_displacement64() == mirrored.memory_displacement64() + 1;
   let passes = arg.mnemonic() == Mnemonic::Mov
      && arg.op0_register() == Register::ECX
      && arg.op1_register() == Register::EAX;
   let compose = match next.flow_control() {
      FlowControl::UnconditionalBranch | FlowControl::Call
         if next.op0_kind() == OpKind::NearBranch64 =>
      {
         next.near_branch_target()
      },
      _ => return false,
   };
   moves_flip && reads_turn && passes && reaches_compose(ix, compose)
}

/// Whether the code at `addr`, through one more jump or call, flips the
/// mirrored byte with `xor al, r8b` within a few instructions.
fn reaches_compose(ix: &Index<'_>, addr: u64) -> bool {
   let run = decode_run(ix, addr, COMPOSE_STEPS);
   let flips = |insns: &[Instruction]| {
      insns.iter().any(|insn| {
         insn.mnemonic() == Mnemonic::Xor
            && insn.op0_register() == Register::AL
            && insn.op1_register() == Register::R8L
      })
   };
   if flips(&run) {
      return true;
   }
   run.iter()
      .find(|insn| {
         insn.flow_control() == FlowControl::Call && insn.op0_kind() == OpKind::NearBranch64
      })
      .is_some_and(|insn| flips(&decode_run(ix, insn.near_branch_target(), COMPOSE_STEPS)))
}

/// `mov reg8, byte [base + disp]`.
fn is_byte_load(insn: &Instruction, reg: Register) -> bool {
   insn.mnemonic() == Mnemonic::Mov
      && insn.op0_register() == reg
      && insn.op1_kind() == OpKind::Memory
      && insn.memory_index() == Register::None
      && insn.memory_base() != Register::RIP
      && insn.memory_size().size() == 1
}

/// Up to `count` instructions from `addr` in order, following unconditional
/// jumps but stopping at a return.
fn decode_run(ix: &Index<'_>, addr: u64, count: usize) -> Vec<Instruction> {
   let mut run = Vec::with_capacity(count);
   let mut at = addr;
   while run.len() < count {
      let Some(code) = usize::try_from(at)
         .ok()
         .and_then(|at| ix.image.read(at, 15))
      else {
         break;
      };
      let insn = Decoder::with_ip(64, code, at, DecoderOptions::NONE).decode();
      if insn.is_invalid() {
         break;
      }
      run.push(insn);
      match insn.flow_control() {
         FlowControl::Return => break,
         FlowControl::UnconditionalBranch if insn.op0_kind() == OpKind::NearBranch64 => {
            at = insn.near_branch_target();
         },
         _ => at = insn.next_ip(),
      }
   }
   run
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
   fn locates_the_preview_flip_on_the_build() {
      let Ok(path) = std::env::var("SUNBIRD_DISCORD_EXE") else {
         return;
      };
      let data = std::fs::read(&path).unwrap();
      let parsed = BinaryFile::parse(&path, &data).unwrap();
      let ix = Index::new(parsed.image(), Isa::X86_64 { win64: true });
      let found = super::preview_flip(&ix).unwrap();
      println!("{found:x?}");
      assert_eq!(found.len(), 1);
      assert_eq!(found[0].shipped[..2], super::PASS_FLIP);
      assert_eq!(found[0].patched[..2], super::NO_FLIP);
   }
}
