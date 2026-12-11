//! The voice activity permission test the `no-push-to-talk` tweak skips.
//!
//! `ops/voice/vad_permission.rs` recomputes whether the user may speak by
//! voice activity whenever the voice channel or its permissions change, caches
//! the answer in the store and logs `"voice: voice activity permission"` when
//! it flips. The answer is `true` outside a guild voice channel, in DMs and
//! group calls, with `USE_VAD` (`1 << 25`) in the channel's permissions, or
//! with a voice state that lifts the rule. Otherwise the client forces push to
//! talk and shows the "Push to Talk Required" notice.

use iced_x86::Mnemonic;
use phoenix_hook::arm64::Insn;

use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
      Native,
      Op,
      Step,
   },
   locate::{
      CodePatch,
      arm64_b,
   },
   one,
};

/// The `USE_VAD` permission bit.
const USE_VAD: u32 = 1 << 25;

/// The branch taken when the channel grants `USE_VAD`, and the patch taking
/// it always, so the permission test answers `true` everywhere.
///
/// The test sits in the function that logs `"voice: voice activity
/// permission"` or in the one it calls to compute the answer (Windows
/// 2.0.100825 keeps it out of line, one caller). Every other path through
/// that computation already answers `true`, so the cached answer becomes
/// `true` in every channel:
///
/// - x86-64 computes `test eax, 0x2000000; jne allowed`. A short `jne` (`75`)
///   becomes `jmp` (`EB`) with the same displacement, a near one (`0F 85`)
///   `nop; jmp` (`90 E9`), both opcode bytes in one word.
/// - arm64 computes `tbnz wN, #25, allowed`, which becomes `b allowed`.
pub fn use_vad_gate(ix: &Index<'_>) -> Found<CodePatch> {
   let op = ix
      .literal(b"voice: voice activity permission")
      .one("voice activity permission")?;
   let mut funcs = vec![op];
   for callee in op.calls() {
      if callee != op.start
         && !funcs.iter().any(|func| func.start == callee)
         && let Ok(func) = ix.func(callee)
      {
         funcs.push(func);
      }
   }
   let sites = funcs
      .iter()
      .flat_map(|func| gates(ix, func))
      .collect::<Vec<_>>();
   let (site, target) = one("USE_VAD permission test", &sites)?;
   patch(ix, site, target)
}

/// The branches in `func` taken when `USE_VAD` is set, `(site, target)`.
fn gates(ix: &Index<'_>, func: &Func<'_>) -> Vec<(usize, usize)> {
   let steps = func.steps();
   match ix.isa {
      Isa::X86_64 { .. } => {
         steps
            .windows(2)
            .filter(|pair| tests_use_vad(ix, &pair[0]))
            .filter_map(|pair| {
               match pair[1].op {
                  Op::Branch(target) if is_jne(ix, pair[1].at) => Some((pair[1].at, target)),
                  _ => None,
               }
            })
            .collect()
      },
      Isa::Aarch64 => {
         steps
            .iter()
            .filter_map(|step| {
               match step.native {
                  Native::Arm64(Insn::Tbz {
                     bit: 25,
                     nonzero: true,
                     target,
                     ..
                  }) => Some((step.at, target)),
                  _ => None,
               }
            })
            .collect()
      },
      Isa::Thumb2 => Vec::new(),
   }
}

/// Whether `step` is `test r32, 0x2000000`, `A9 imm32` on `eax` or
/// `F7 /0 imm32` on any other register.
fn tests_use_vad(ix: &Index<'_>, step: &Step) -> bool {
   if !matches!(step.native, Native::X86(Mnemonic::Test)) {
      return false;
   }
   let len = usize::from(step.len);
   let Some(bytes) = ix.image.read(step.at, len) else {
      return false;
   };
   let register_form = match bytes {
      [0xA9, ..] => len == 5,
      [0xF7, modrm, ..] => len == 6 && modrm & 0xF8 == 0xC0,
      [0x41, 0xF7, modrm, ..] => len == 7 && modrm & 0xF8 == 0xC0,
      _ => false,
   };
   register_form && bytes[len - 4..] == USE_VAD.to_le_bytes()
}

/// Whether the branch at `site` is a short or near `jne`.
fn is_jne(ix: &Index<'_>, site: usize) -> bool {
   matches!(ix.image.read(site, 2), Some([0x75, _] | [0x0F, 0x85]))
}

/// The patch making the branch at `site` to `target` unconditional.
fn patch(ix: &Index<'_>, site: usize, target: usize) -> Found<CodePatch> {
   match ix.isa {
      Isa::X86_64 { .. } => {
         match ix.image.read(site, 2) {
            Some([0x75, _]) => CodePatch::at(ix, site, &[0xEB]),
            Some([0x0F, 0x85]) if site % 8 != 7 => CodePatch::at(ix, site, &[0x90, 0xE9]),
            _ => {
               Err(format!(
                  "the USE_VAD branch at {site:#x} is no patchable jne"
               ))
            },
         }
      },
      Isa::Aarch64 => CodePatch::at(ix, site, &arm64_b(site, target)?.to_le_bytes()),
      Isa::Thumb2 => Err("no USE_VAD patch for Thumb-2".into()),
   }
}
