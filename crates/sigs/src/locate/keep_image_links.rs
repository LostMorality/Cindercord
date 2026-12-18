//! The message renderer's rule that hides a message's text when it is one
//! link whose only embed is an inline image or GIF, which the
//! `keep-image-links` tweak turns off.
//!
//! The rule is a small test the content builder asks before it renders the
//! text: `(nodes, node_count, embeds, embed_count, ..) -> bool`. It holds when
//! there is exactly one embed, its type is `"image"` or `"gifv"`, the embed
//! helper calls it inline, and the parsed text is a single link node. The
//! builder then stores `None` for the content and skips the markdown render.
//! The patch makes the test's embed count compare jump to its `return false`
//! whatever the count, the same as the web plugin replacing the type and
//! inline checks with `false`. From 2.0.101321 three builders call the test
//! (the content builder's two copies and the message snapshot's), so the
//! test is patched rather than any one caller's branch on its result.

use iced_x86::{
   Decoder,
   DecoderOptions,
   Instruction,
   Mnemonic,
   Register,
};
use phoenix_hook::pattern::Pattern;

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

/// `"gifv"` and `"imag"` read as little-endian words, the type tests' operands.
const GIFV: u64 = 0x7666_6967;
const IMAG: u64 = 0x6761_6D69;

/// The test that hides a lone image link's text.
///
/// It compares the embed count with 1, the embed type with `"gifv"` and
/// `"image"` (the 5-byte compare split into `"imag"` and `'e'`), and makes one
/// call, the embed's inline check.
pub fn hide_test<'ix>(ix: &'ix Index<'ix>) -> Found<Func<'ix>> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("keep image links has an x86-64 locator only".to_owned());
   }
   let count = ix.isa.arg(3).ok_or("no fourth argument register")?;
   let mut starts = ix
      .image
      .scan(Pattern::new("67 69 66 76"))
      .into_iter()
      .filter_map(|site| ix.function(site))
      .filter(|func| {
         let steps = func.steps();
         let has = |word: u64| {
            steps.iter().any(|step| {
               matches!(step.op,
                  Op::Imm { value, .. } | Op::Cmp { value, .. } | Op::CmpMem { value, .. }
                     if value & 0xFFFF_FFFF == word)
            })
         };
         has(GIFV)
            && has(IMAG)
            && steps.iter().any(|step| {
               step.op
                  == Op::Cmp {
                     reg:   count,
                     value: 1,
                  }
            })
            && func.calls().len() == 1
      })
      .map(|func| func.start)
      .collect::<Vec<_>>();
   starts.sort_unstable();
   starts.dedup();
   ix.func(crate::one("lone image link test", &starts)?)
}

/// The patch that makes the lone image link test answer `false`: the `jne`
/// after its `cmp count, 1` becomes `jmp`, to the `xor eax, eax` that
/// returns `false`.
pub fn keep_links(ix: &Index<'_>) -> Found<CodePatch> {
   let test = hide_test(ix)?;
   let count = ix.isa.arg(3).ok_or("no fourth argument register")?;
   let steps = test.steps();
   let at = steps
      .iter()
      .position(|step| {
         step.op
            == Op::Cmp {
               reg:   count,
               value: 1,
            }
      })
      .ok_or_else(|| format!("{test:?} does not compare its embed count with 1"))?;
   let branch = steps
      .get(at + 1)
      .filter(|step| matches!(step.op, Op::Branch(_)))
      .ok_or_else(|| format!("{test:?} does not branch on its embed count"))?;
   let insn = decode(ix, branch).ok_or_else(|| format!("{:#x} is unmapped", branch.at))?;
   let Op::Branch(target) = branch.op else {
      unreachable!("filtered to a branch");
   };
   // The count test fails into `xor eax, eax`, the `false` return.
   if !returns_false(ix, test.start, target) {
      return Err(format!(
         "the embed count branch at {:#x} does not return false",
         branch.at
      ));
   }
   // `jne` takes the `false` return when the count is not 1. A short one
   // becomes `jmp rel8`; a near `0F 85 rel32` becomes `nop; jmp rel32`,
   // whose displacement still ends where the `jne`'s did.
   let patched: &[u8] = match (insn.mnemonic(), branch.len) {
      (Mnemonic::Jne, 2) => &[0xEB],
      // Both bytes in one aligned word, so a thread runs the old or the new
      // jump whole.
      (Mnemonic::Jne, 6) => &[0x90, 0xE9],
      (mnemonic, len) => {
         return Err(format!(
            "the embed count branch at {:#x} is a {len}-byte {mnemonic:?}",
            branch.at
         ));
      },
   };
   CodePatch::whole(ix, branch.at, patched)
}

/// Whether the code at `target`, inside the function at `start`, is
/// `xor eax, eax` and the function's epilogue up to its `ret`.
fn returns_false(ix: &Index<'_>, start: usize, target: usize) -> bool {
   let Some(func) = ix.function(start) else {
      return false;
   };
   let steps = func.steps();
   let Some(at) = steps.iter().position(|step| step.at == target) else {
      return false;
   };
   let zeroes = decode(ix, &steps[at]).is_some_and(|insn| {
      insn.mnemonic() == Mnemonic::Xor
         && insn.op0_register() == Register::EAX
         && insn.op1_register() == Register::EAX
   });
   let Some(ret) = steps[at + 1..]
      .iter()
      .position(|step| matches!(step.op, Op::Ret))
   else {
      return false;
   };
   zeroes
      && steps[at + 1..at + 1 + ret].iter().all(|step| {
         decode(ix, step).is_some_and(|insn| {
            matches!(insn.mnemonic(), Mnemonic::Add | Mnemonic::Pop)
               && !matches!(insn.op0_register(), Register::EAX | Register::RAX)
         })
      })
}

fn decode(ix: &Index<'_>, step: &Step) -> Option<Instruction> {
   let code = ix.image.read(step.at, usize::from(step.len))?;
   Some(Decoder::with_ip(64, code, step.at as u64, DecoderOptions::NONE).decode())
}
