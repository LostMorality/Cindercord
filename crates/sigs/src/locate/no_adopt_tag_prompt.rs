//! The user panel's server tag coachmark.
//!
//! The popover that offers a tag a
//! server just made available ("You can now wear a tag from ..") or changed
//! ("{guild} has updated its Server Tag"), which the `no-adopt-tag-prompt`
//! tweak turns off.
//!
//! One builder makes both coachmarks: it loads the
//! `GUILD_TAG_AVAILABLE_COACHMARK_HEADER` and `..._UPDATED_..` strings and
//! takes the kind as a bool. The user panel calls it twice, once per kind,
//! and each call sits behind `cmp qword [slot], -1; je none`, the test that
//! there is a tag to offer. The `je` stores `None` for that coachmark. The
//! patch makes both branches always taken, so the panel never builds either
//! popover, the same as the web plugin returning `null` from the coachmark.

use iced_x86::{
   Decoder,
   DecoderOptions,
   Instruction,
   Mnemonic,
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

/// The string only the coachmark builder loads.
const HEADER: &[u8] = b"GUILD_TAG_AVAILABLE_COACHMARK_HEADER";

/// The coachmark kinds the panel builds, available and updated.
const KINDS: usize = 2;

/// `jbe rel8` and the second byte of `jbe rel32`.
const JBE_SHORT: u8 = 0x76;
const JBE_NEAR: u8 = 0x86;

/// The most steps between a guard's `je` and the builder call it skips.
const NEAR: usize = 48;

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   let patches = coachmarks(ix)?;
   Ok(
      patches
         .iter()
         .map(|patch| format!("{:#x}", patch.site))
         .collect::<Vec<_>>()
         .join(", "),
   )
}

/// The patches that skip both coachmark builds: each guard's `je` to the
/// `None` store becomes an always-taken `jbe`.
pub fn coachmarks(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("adopt tag prompt has an x86-64 locator only".to_owned());
   }
   let builder = ix.literal(HEADER).one("server tag coachmark builder")?;
   let mut sites = ix.call_sites(builder.start);
   sites.sort_unstable();
   sites.dedup();
   if sites.len() != KINDS {
      return Err(format!(
         "the server tag coachmark builder {:#x} has {} call sites, expected {KINDS}",
         builder.start,
         sites.len()
      ));
   }
   let caller = ix
      .function(sites[0])
      .ok_or_else(|| format!("{:#x} is in no function", sites[0]))?;
   if ix.function(sites[1]).map(|func| func.start) != Some(caller.start) {
      return Err("the server tag coachmarks are built in two functions".to_owned());
   }
   let steps = caller.steps();
   sites
      .iter()
      .map(|&site| guard(ix, &steps, site))
      .collect()
}

/// The `je` that skips the builder call at `site` when the panel has no tag to
/// offer, patched to be always taken.
fn guard(ix: &Index<'_>, steps: &[Step], site: usize) -> Found<CodePatch> {
   let at = steps
      .iter()
      .position(|step| step.at == site)
      .ok_or_else(|| format!("no step at the coachmark call {site:#x}"))?;
   let window = &steps[at.saturating_sub(NEAR)..at];
   let branch = window
      .iter()
      .enumerate()
      .rev()
      .find(|(index, step)| {
         matches!(step.op, Op::Branch(target) if target > site)
            && *index > 0
            && is_none_test(&window[index - 1].op)
      })
      .map(|(_, step)| step)
      .ok_or_else(|| format!("no tag test guards the coachmark call {site:#x}"))?;
   let insn = decode(ix, branch).ok_or_else(|| format!("{:#x} is unmapped", branch.at))?;
   // After `cmp x, -1` the unsigned test `x <= u64::MAX` always holds, so
   // turning `je` into `jbe` takes the branch every time. That is one
   // condition byte, `74` to `76` short or `0F 84` to `0F 86` near, which a
   // thread runs old or new whole wherever the branch sits.
   let site = match (insn.mnemonic(), branch.len) {
      (Mnemonic::Je, 2) => branch.at,
      (Mnemonic::Je, 6) => branch.at + 1,
      (mnemonic, len) => {
         return Err(format!(
            "the coachmark guard at {:#x} is a {len}-byte {mnemonic:?}",
            branch.at
         ));
      },
   };
   let patched = if branch.len == 2 { JBE_SHORT } else { JBE_NEAR };
   CodePatch::at(ix, site, &[patched])
}

/// Whether `op` is `cmp qword [slot], -1`, the empty tag slot's test.
const fn is_none_test(op: &Op) -> bool {
   matches!(*op, Op::CmpMem { size: 8, value, .. } if value == u64::MAX)
}

fn decode(ix: &Index<'_>, step: &Step) -> Option<Instruction> {
   let code = ix.image.read(step.at, usize::from(step.len))?;
   Some(Decoder::with_ip(64, code, step.at as u64, DecoderOptions::NONE).decode())
}
