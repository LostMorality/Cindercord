//! The site the `hide-simplified-permissions` tweak hooks. A channel's
//! permission page draws its simplified card (the roles and members summary)
//! above the advanced list.
//!
//! The card is rendered by the one function that loads the element id
//! `csp-simple-view`, which writes a 32-byte `AnyElement` through `rcx`. The
//! page builder calls it once, moves that element into a temporary and hands
//! it by address in `r8` to its builder's child adder, which moves the element
//! into the builder's children (through an identity `into_any_element`) and
//! copies the 0x88-byte builder out. Windows 2.0.101321 makes that add the
//! first call to such an adder after the card's render.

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
};

/// The card's element id.
const VIEW_ID: &[u8] = b"csp-simple-view";
/// The steps after the card's render searched for its add.
const NEAR: usize = 48;
/// The size of the page's child builder, copied out by the adder.
const BUILDER_SIZE: u64 = 0x88;
/// The adder is a short leaf wrapper, well under this.
const ADDER_MAX: usize = 0x100;
/// `AnyElement`'s `into_any_element`: moves the 32-byte element from `rdx` to
/// `rcx` and returns `rcx`.
const ANY_MOVE: [u8; 18] = [
   0x48, 0x89, 0xC8, // mov rax, rcx
   0x0F, 0x10, 0x02, // movups xmm0, [rdx]
   0x0F, 0x10, 0x4A, 0x10, // movups xmm1, [rdx + 0x10]
   0x0F, 0x11, 0x49, 0x10, // movups [rcx + 0x10], xmm1
   0x0F, 0x11, 0x01, // movups [rcx], xmm0
   0xC3, // ret
];

/// Where the simplified card joins the permission page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SimpleView {
   /// The `call rel32` to the child adder whose `r8` points at the card's
   /// `AnyElement`.
   pub add:   usize,
   /// The adder that call reaches: `fn(out, builder, child) -> out`.
   pub adder: usize,
}

/// The page builder's call that adds the simplified card.
pub fn simple_view(ix: &Index<'_>) -> Found<SimpleView> {
   if !matches!(ix.isa, Isa::X86_64 { win64: true }) {
      return Err("simplified permissions: Windows x86-64 only".to_owned());
   }
   let render = ix
      .literal(VIEW_ID)
      .one("simplified permissions: card render")?;
   let [render_call] = ix.call_sites(render.start)[..] else {
      return Err(format!(
         "simplified permissions: card render has {} callers, expected 1",
         ix.call_sites(render.start).len()
      ));
   };
   let page = ix
      .function(render_call)
      .ok_or("simplified permissions: no page builder")?;
   let steps = page.steps();
   let at = steps
      .iter()
      .position(|step| step.at == render_call)
      .ok_or("simplified permissions: render call not decoded")?;
   let slot = sret_slot(ix, &steps[..at])
      .ok_or("simplified permissions: card render takes no frame slot in rcx")?;

   let mut read = false;
   let mut child = false;
   for step in steps[at + 1..].iter().take(NEAR) {
      let Some(insn) = insn(ix, step) else {
         continue;
      };
      if reads_frame(&insn, slot) {
         read = true;
      }
      if is_lea_frame(&insn, Register::R8) {
         child = true;
      }
      let Op::Call(target) = step.op else {
         continue;
      };
      if insn.mnemonic() != Mnemonic::Call || insn.op0_kind() != OpKind::NearBranch64 {
         continue;
      }
      if !is_adder(ix, target) {
         // A call that writes `r8` drops what the `lea` set up.
         child = false;
         continue;
      }
      if !read || !child {
         return Err(format!(
            "simplified permissions: first adder call @ {:#x} does not take the card",
            step.at
         ));
      }
      return Ok(SimpleView {
         add:   step.at,
         adder: target,
      });
   }
   Err("simplified permissions: no child adder after the card's render".to_owned())
}

/// The frame offset `rcx` was pointed at last before the call `steps` end on.
fn sret_slot(ix: &Index<'_>, steps: &[Step]) -> Option<u64> {
   for step in steps.iter().rev().take(16) {
      let insn = insn(ix, step)?;
      if insn.op_count() == 0 || insn.op0_kind() != OpKind::Register {
         continue;
      }
      if insn.op0_register().full_register() != Register::RCX {
         continue;
      }
      if is_lea_frame(&insn, Register::RCX) {
         return Some(insn.memory_displacement64());
      }
      return None;
   }
   None
}

/// `lea reg, [rbp + disp]`.
fn is_lea_frame(insn: &Instruction, reg: Register) -> bool {
   insn.mnemonic() == Mnemonic::Lea
      && insn.op0_register() == reg
      && insn.memory_base() == Register::RBP
      && insn.memory_index() == Register::None
}

/// A 16-byte load from `[rbp + slot]`.
fn reads_frame(insn: &Instruction, slot: u64) -> bool {
   matches!(insn.mnemonic(), Mnemonic::Movups | Mnemonic::Movaps)
      && insn.op_count() == 2
      && insn.op1_kind() == OpKind::Memory
      && insn.memory_base() == Register::RBP
      && insn.memory_index() == Register::None
      && insn.memory_displacement64() == slot
}

/// A child adder: `mov rdx, r8` into a call to [`ANY_MOVE`], then a copy of
/// [`BUILDER_SIZE`] bytes out, three calls in all.
fn is_adder(ix: &Index<'_>, target: usize) -> bool {
   let Some(func) = ix.function(target) else {
      return false;
   };
   if func.start != target || func.end.saturating_sub(func.start) > ADDER_MAX {
      return false;
   }
   let steps = func.steps();
   let calls: Vec<(usize, usize)> = steps
      .iter()
      .filter_map(|step| {
         if let Op::Call(callee) = step.op { Some((step.at, callee)) } else { None }
      })
      .collect();
   let [(first_at, first), _, (_, _)] = calls[..] else {
      return false;
   };
   if ix.image.read(first, ANY_MOVE.len()) != Some(&ANY_MOVE[..]) {
      return false;
   }
   let decoded: Vec<Instruction> = steps.iter().filter_map(|step| insn(ix, step)).collect();
   let moves_child = steps
      .iter()
      .zip(&decoded)
      .take_while(|(step, _)| step.at < first_at)
      .any(|(_, insn)| {
         insn.mnemonic() == Mnemonic::Mov
            && insn.op0_register() == Register::RDX
            && insn.op1_kind() == OpKind::Register
            && insn.op1_register() == Register::R8
      });
   let copies_out = decoded.iter().any(|insn| {
      insn.mnemonic() == Mnemonic::Mov
         && insn.op0_register() == Register::R8D
         && insn.op1_kind() == OpKind::Immediate32
         && insn.immediate32() == u32::try_from(BUILDER_SIZE).unwrap_or(0)
   });
   moves_child && copies_out
}

fn insn(ix: &Index<'_>, step: &Step) -> Option<Instruction> {
   let code = ix.image.read(step.at, usize::from(step.len))?;
   Some(Decoder::with_ip(64, code, step.at as u64, DecoderOptions::NONE).decode())
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   simple_view(ix).map(|found| format!("{found:x?}"))
}

#[cfg(test)]
mod tests {
   /// Refuses arm64, whose calls do not pass the card in `r8`.
   #[test]
   fn refuses_other_isas() {
      crate::index::test_image::arm64(&[0xD65F_03C0], |ix| {
         assert!(super::simple_view(ix).is_err());
      });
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
   fn locates_the_card_add_on_the_build() {
      let Ok(path) = std::env::var("SUNBIRD_DISCORD_EXE") else {
         return;
      };
      let data = std::fs::read(&path).unwrap();
      let parsed = BinaryFile::parse(&path, &data).unwrap();
      let ix = Index::new(parsed.image(), Isa::X86_64 { win64: true });
      let found = super::simple_view(&ix).unwrap();
      println!("{found:x?}");
      assert_eq!(ix.image.read(found.add, 1), Some(&[0xE8][..]));
   }
}
