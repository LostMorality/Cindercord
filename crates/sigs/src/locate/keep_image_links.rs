//! The message renderer's rule that hides a message's text when it is one
//! link whose only embed is an inline image or GIF, which the
//! `keep-image-links` tweak turns off.
//!
//! The rule is a small test the content builder asks before it renders the
//! text: `(nodes, node_count, embeds, embed_count, ..) -> bool`. It holds when
//! there is exactly one embed, its type is `"image"` or `"gifv"`, the embed
//! helper calls it inline, and the parsed text is a single link node. The
//! builder then stores `None` for the content and skips the markdown render.
//! Its one call site branches on the result, `test al, al; je render`, and the
//! patch makes that branch unconditional so the text always renders, the
//! same as the web plugin replacing the type and inline checks with `false`.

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
      Native,
      Op,
      Step,
   },
   locate::CodePatch,
};

/// `"gifv"` and `"imag"` read as little-endian words, the type tests' operands.
const GIFV: u64 = 0x7666_6967;
const IMAG: u64 = 0x6761_6D69;

/// The most steps between the call and the branch on its result.
const NEAR: usize = 4;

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

/// The patch that makes the content builder render the text whatever the
/// test answers: its `je` past the hiding store becomes `jmp`.
pub fn keep_links(ix: &Index<'_>) -> Found<CodePatch> {
   let test = hide_test(ix)?;
   let site = crate::one(
      &format!("call to the lone image link test {test:?}"),
      &ix.call_sites(test.start),
   )?;
   let caller = ix
      .function(site)
      .ok_or_else(|| format!("{site:#x} is in no function"))?;
   let steps = caller.steps();
   let at = steps
      .iter()
      .position(|step| step.at == site)
      .ok_or_else(|| format!("no step at the call {site:#x}"))?;
   let after = &steps[at + 1..(at + 1 + NEAR).min(steps.len())];
   let tested = after
      .iter()
      .position(|step| tests_al(ix, step))
      .ok_or_else(|| format!("the result of {site:#x} is not tested"))?;
   let branch = after[tested + 1..]
      .iter()
      .find(|step| matches!(step.op, Op::Branch(_)))
      .ok_or_else(|| format!("the result of {site:#x} is not branched on"))?;
   let insn = decode(ix, branch).ok_or_else(|| format!("{:#x} is unmapped", branch.at))?;
   // `je` skips the hiding store when the test fails. A short one becomes
   // `jmp rel8`; a near `0F 84 rel32` becomes `nop; jmp rel32`, whose
   // displacement still ends where the `je`'s did.
   let patched: &[u8] = match (insn.mnemonic(), branch.len) {
      (Mnemonic::Je, 2) => &[0xEB],
      // Both bytes in one aligned word, so a thread runs the old or the new
      // jump whole.
      (Mnemonic::Je, 6) if branch.at % 8 != 7 => &[0x90, 0xE9],
      (Mnemonic::Je, 6) => {
         return Err(format!(
            "the lone image link branch at {:#x} straddles a word",
            branch.at
         ));
      },
      (mnemonic, len) => {
         return Err(format!(
            "the lone image link branch at {:#x} is a {len}-byte {mnemonic:?}",
            branch.at
         ));
      },
   };
   CodePatch::at(ix, branch.at, patched)
}

/// Whether `step` is `test al, al`, a bool result's test.
fn tests_al(ix: &Index<'_>, step: &Step) -> bool {
   matches!(step.native, Native::X86(Mnemonic::Test))
      && decode(ix, step).is_some_and(|insn| {
         insn.op0_register() == Register::AL && insn.op1_register() == Register::AL
      })
}

fn decode(ix: &Index<'_>, step: &Step) -> Option<Instruction> {
   let code = ix.image.read(step.at, usize::from(step.len))?;
   Some(Decoder::with_ip(64, code, step.at as u64, DecoderOptions::NONE).decode())
}
