//! The chat typing bar's custom typing style.
//!
//! Discord's own Nitro "Custom
//! Typing Indicator" (three emoji, an animation, a word), which the
//! `plain-typing-dots` tweak turns off so everyone shows the plain dots, as
//! Equicord's `OfficialCustomTypingIndicator` does with Show Others off.
//!
//! The typing bar's render (`discord-desktop-chat/src/chat/typing.rs`) keeps
//! the sole typer's style as an `Option<Arc<TypingIndicatorStyle>>` in its
//! state and checks it twice: once to read the style's word for the "is
//! typing" text (`None` loads `0xFF`, no word) and once before calling the
//! glyph builder that loads `custom-typing-glyph` (`None` builds the dots).
//! Both checks are `mov r, [state + slot]; test r, r; je none`.
//!
//! `test` clears the carry flag, so turning each `je` into `jae` always takes
//! the `None` branch. That is one condition byte, `74` to `73` short or
//! `0F 84` to `0F 83` near, which a thread runs old or new whole.
//!
//! 2.0.101966 calls the glyph builder through a wrapper, and also opens a
//! card about the style when the lone typer has one: `cmp [state + slot], 0;
//! setne r`. `cmp` with 0 clears the carry flag too, so `setb` answers no.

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

/// The id only the custom glyph builder loads.
const GLYPH: &[u8] = b"custom-typing-glyph";
/// The typing bar's source file.
const SOURCE: &str = "discord-desktop-chat/src/chat/typing.rs";
/// The style checks in the render: the word and the glyph.
const CHECKS: usize = 2;
/// The most steps between the glyph check's `je` and the glyph call.
const NEAR: usize = 160;
/// The most steps between a `test` and its `je`, plain `mov`s in between.
const TO_BRANCH: usize = 3;

/// `jae rel8` and the second byte of `jae rel32`.
const JAE_SHORT: u8 = 0x73;
const JAE_NEAR: u8 = 0x83;
/// The second byte of `setb r8`.
const SETB: u8 = 0x92;

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   style_checks(ix).map(|patches| format!("{patches:x?}"))
}

/// The patches that make every style check find no style.
pub fn style_checks(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the typing bar's style checks are only located on x86-64".into());
   }
   let builders = ix.literal(GLYPH);
   if builders.is_empty() {
      return Err("nothing loads the custom typing glyph id".into());
   }
   let mut glyphs = builders
      .iter()
      .chain(builders.callers().iter())
      .map(|func| func.start)
      .collect::<Vec<usize>>();
   glyphs.sort_unstable();
   glyphs.dedup();
   let mut renders = Vec::new();
   for func in ix.source(SOURCE) {
      for (site, callee) in func.calls_at() {
         if glyphs.contains(&callee) {
            renders.push((func.start, site));
         }
      }
   }
   renders.sort_unstable();
   renders.dedup();
   let mut guarded = Vec::new();
   for &(render, call) in &renders {
      let steps = ix.func(render)?.steps();
      let at = steps
         .iter()
         .position(|step| step.at == call)
         .ok_or_else(|| format!("{call:#x} is not a step of {render:#x}"))?;
      let checks = null_checks(ix, &steps);
      // The typers' list draws every typer's own style, which no state slot
      // guards.
      let Some(slot) = checks
         .iter()
         .filter(|check| check.branch < at && at - check.branch <= NEAR)
         .max_by_key(|check| check.branch)
         .map(|check| check.offset)
      else {
         continue;
      };
      guarded.push((render, slot, steps, checks));
   }
   let [(render, slot, steps, checks)] = &guarded[..] else {
      return Err(format!(
         "{} of {} typing bar calls to the custom glyph builder check a style",
         guarded.len(),
         renders.len()
      ));
   };
   let same = checks
      .iter()
      .filter(|check| check.offset == *slot)
      .collect::<Vec<&NullCheck>>();
   if same.len() != CHECKS {
      return Err(format!(
         "{} style checks on state slot {slot:#x} in {render:#x}, expected {CHECKS}",
         same.len(),
      ));
   }
   same
      .iter()
      .map(|check| always_none(ix, &steps[check.branch]))
      .chain(card_gates(ix, steps, *slot))
      .collect()
}

/// The patches answering no to each `cmp [state + slot], 0; setne r`.
fn card_gates(ix: &Index<'_>, steps: &[Step], slot: u64) -> Vec<Found<CodePatch>> {
   steps
      .windows(2)
      .filter_map(|pair| {
         let test = decode(ix, &pair[0])?;
         let set = decode(ix, &pair[1])?;
         (test.mnemonic() == Mnemonic::Cmp
            && test.op0_kind() == OpKind::Memory
            && in_state(&test)
            && test.memory_displacement64() == slot
            && test.op1_kind() == OpKind::Immediate8to64
            && test.immediate8to64() == 0
            && set.mnemonic() == Mnemonic::Setne
            && set.op0_kind() == OpKind::Register)
            .then(|| {
               let site = pair[1].at + usize::from(pair[1].len) - 2;
               CodePatch::at(ix, site, &[SETB])
            })
      })
      .collect()
}

/// Whether `insn` reads a plain field of a structure off the frame.
fn in_state(insn: &Instruction) -> bool {
   insn.memory_index() == Register::None
      && insn.memory_base().is_gpr64()
      && !matches!(insn.memory_base(), Register::RSP | Register::RBP)
}

/// `mov r, [base + offset]; test r, r; je`, with the `je`'s step index. The
/// base's register changes over the render.
struct NullCheck {
   offset: u64,
   branch: usize,
}

fn null_checks(ix: &Index<'_>, steps: &[Step]) -> Vec<NullCheck> {
   let mut found = Vec::new();
   for (index, step) in steps.iter().enumerate() {
      let Op::Load { size: 8, .. } = step.op else {
         continue;
      };
      let Some(load) = decode(ix, step) else {
         continue;
      };
      let reg = load.op0_register();
      if load.mnemonic() != Mnemonic::Mov
         || !reg.is_gpr64()
         || !in_state(&load)
      {
         continue;
      }
      let Some(test) = steps.get(index + 1).and_then(|next| decode(ix, next)) else {
         continue;
      };
      if test.mnemonic() != Mnemonic::Test
         || test.op0_register() != reg
         || test.op1_register() != reg
      {
         continue;
      }
      let branch = steps
         .iter()
         .enumerate()
         .skip(index + 2)
         .take(TO_BRANCH)
         .map(|(at, step)| (at, step, decode(ix, step)))
         .take_while(|(_, _, insn)| {
            insn
               .as_ref()
               .is_some_and(|insn| matches!(insn.mnemonic(), Mnemonic::Mov | Mnemonic::Je))
         })
         .find(|(_, step, insn)| {
            insn.as_ref().is_some_and(|insn| insn.mnemonic() == Mnemonic::Je)
               && matches!(step.op, Op::Branch(target) if target > step.at)
         })
         .map(|(at, ..)| at);
      // Dropping the old value checks the slot as well, to release it.
      let drops = |branch: usize| {
         steps
            .get(branch + 1)
            .and_then(|next| decode(ix, next))
            .is_some_and(|insn| insn.mnemonic() == Mnemonic::Dec)
      };
      if let Some(branch) = branch.filter(|&branch| !drops(branch)) {
         found.push(NullCheck {
            offset: load.memory_displacement64(),
            branch,
         });
      }
   }
   found
}

/// The one-byte patch turning the check's `je` into an always-taken `jae`.
fn always_none(ix: &Index<'_>, branch: &Step) -> Found<CodePatch> {
   let (site, patched) = match (ix.image.read(branch.at, 2), branch.len) {
      (Some([0x74, _]), 2) => (branch.at, JAE_SHORT),
      (Some([0x0F, 0x84]), 6) => (branch.at + 1, JAE_NEAR),
      (bytes, len) => {
         return Err(format!(
            "the style check at {:#x} is {len} bytes {bytes:x?}, not a `je`",
            branch.at
         ));
      },
   };
   CodePatch::at(ix, site, &[patched])
}

fn decode(ix: &Index<'_>, step: &Step) -> Option<Instruction> {
   let code = ix.image.read(step.at, usize::from(step.len))?;
   Some(Decoder::with_ip(64, code, step.at as u64, DecoderOptions::NONE).decode())
}
