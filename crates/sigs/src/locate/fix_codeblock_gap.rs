//! The site the `fix-codeblock-gap` tweak hooks. A code block followed by
//! more text sits right on top of that text, with no empty line between.
//!
//! libdiscord's `discord-markdown` parses a fenced code block in one small
//! rule with no panic location of its own. It eats the opening fence, an
//! optional language, everything up to the closing fence and the closing
//! fence, and stops there:
//!
//! ```text
//! lea  r8, ["```"]
//! mov  r9d, 3
//! call tag           ; opening fence
//! call language
//! lea  r8, ["```"]
//! mov  r9d, 3
//! call take_until    ; the code
//! lea  r8, ["```"]
//! mov  r9d, 3
//! call tag           ; closing fence
//! ```
//!
//! The newline after the closing fence stays in the input, and the next rule
//! turns it into a line break under the block, the same gap the web client's
//! `codeBlock` rule leaves. The rule has one caller. The runtime hooks that
//! call and, after a block parsed, eats one newline the way `tag` eats its
//! fence: through the input's own advance, which `tag` and `take_until` both
//! end in.
//!
//! A second, lossless copy of the rule serves the composer's highlighting.
//! It reads the input's position before its opening fence, to record the
//! block's span, and is left alone: the message view parses with the first.

use crate::{
   Found,
   index::{
      Index,
      Isa,
      Op,
      Step,
   },
};

/// The fence both ends of a code block share.
const FENCE: &[u8] = b"```";
/// The steps before a fence call that set up its arguments.
const SETUP: usize = 4;

/// What the hook needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CodeBlockRule {
   /// The one `call rel32` to the code block rule.
   pub site:    usize,
   /// `fn(input: &mut Input, n: usize) -> &str`, which moves the input `n`
   /// bytes on.
   pub advance: usize,
}

/// The code block rule's one call site and the input's advance.
pub fn code_block_rule(ix: &Index<'_>) -> Found<CodeBlockRule> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the code block rule is only located on x86-64".into());
   }
   let needle = ix.isa.arg(2).ok_or("no third argument register")?;
   let needle_len = ix.isa.arg(3).ok_or("no fourth argument register")?;
   let input = ix.isa.arg(1).ok_or("no second argument register")?;
   let fences = ix
      .text(FENCE)
      .into_iter()
      .filter(|&at| ix.image.read(at, FENCE.len()) == Some(FENCE))
      .collect::<Vec<_>>();
   let mut sites = fences
      .iter()
      .flat_map(|&at| ix.loads_of(at..at + 1))
      .map(|(site, _)| site)
      .collect::<Vec<_>>();
   sites.sort_unstable();
   sites.dedup();
   let mut found = ix
      .funcs(sites)
      .into_iter()
      .filter_map(|func| {
         let steps = func.steps();
         let calls = steps
            .iter()
            .enumerate()
            .filter_map(|(at, step)| {
               let Op::Call(callee) = step.op else {
                  return None;
               };
               let setup = &steps[at.saturating_sub(SETUP)..at];
               let fence = setup.iter().any(|step| {
                  matches!(step.op, Op::Addr { reg, target } if reg == needle && fences.contains(&target))
               });
               let three = setup.iter().any(|step| {
                  matches!(step.op, Op::Imm { reg, value: 3 } if reg == needle_len)
               });
               (fence && three).then_some((at, callee))
            })
            .collect::<Vec<_>>();
         // The lossless copy reads the input's position before the opening
         // fence.
         let opening = calls.first().map_or(0, |&(at, _)| at);
         let spans = steps[..opening]
            .iter()
            .any(|step| matches!(step.op, Op::Load { base, .. } if base == input));
         if spans {
            return None;
         }
         let calls = calls.into_iter().map(|(_, callee)| callee).collect::<Vec<_>>();
         match calls[..] {
            [tag, take_until, closing] if tag == closing && tag != take_until => {
               Some((func.start, tag, take_until))
            },
            _ => None,
         }
      })
      .collect::<Vec<_>>();
   found.sort_unstable();
   found.dedup();
   let [(rule, tag, take_until)] = found[..] else {
      return Err(format!("{} code block rules, {found:x?}", found.len()));
   };
   let advance = ends_in_advance(ix, tag)?;
   if ends_in_advance(ix, take_until)? != advance {
      return Err(format!("code block rule {rule:#x}: tag and take_until advance apart"));
   }
   let site = crate::one("code block rule call", &ix.call_sites(rule))?;
   // `call rel32`, which the call-site hook rewrites.
   if ix.image.read(site, 1) != Some(&[0xE8][..]) {
      return Err(format!("code block rule call {site:#x} is not a direct call"));
   }
   Ok(CodeBlockRule { site, advance })
}

/// The advance a fence combinator at `func` ends in: its last call, with the
/// combinator's input (its second argument) handed on as the first.
fn ends_in_advance(ix: &Index<'_>, func: usize) -> Found<usize> {
   let first = ix.isa.arg(0).ok_or("no first argument register")?;
   let input = ix.isa.arg(1).ok_or("no second argument register")?;
   let func = ix.func(func)?;
   let steps = func.steps();
   let calls = steps
      .iter()
      .enumerate()
      .filter_map(|(at, step)| match step.op {
         Op::Call(callee) => Some((at, callee)),
         _ => None,
      })
      .collect::<Vec<_>>();
   let [_, (at, advance)] = calls[..] else {
      return Err(format!("fence combinator {:#x} makes {} calls", func.start, calls.len()));
   };
   // The input is saved in a register and handed back as the first argument.
   let saved = saved_from(&steps, input);
   let hands_input = steps[..at].iter().rev().take(SETUP).any(|step| {
      matches!(step.op, Op::Move { dst, src } if dst == first && Some(src) == saved)
   });
   if !hands_input {
      return Err(format!("fence combinator {:#x} advances something else", func.start));
   }
   Ok(advance)
}

/// The register `reg` is first copied into.
fn saved_from(steps: &[Step], reg: u8) -> Option<u8> {
   steps.iter().find_map(|step| match step.op {
      Op::Move { dst, src } if src == reg => Some(dst),
      _ => None,
   })
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   code_block_rule(ix).map(|rule| format!("{:#x} advance {:#x}", rule.site, rule.advance))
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
   fn locates_the_code_block_rule_on_the_build() {
      let Ok(path) = std::env::var("SUNBIRD_DISCORD_EXE") else {
         return;
      };
      let data = std::fs::read(&path).unwrap();
      let parsed = BinaryFile::parse(&path, &data).unwrap();
      let ix = Index::new(parsed.image(), Isa::X86_64 { win64: true });
      let found = super::code_block_rule(&ix).unwrap();
      println!("{found:x?}");
      assert_eq!(parsed.image().read(found.site, 1), Some(&[0xE8][..]));
      assert_ne!(found.advance, 0);
   }
}
