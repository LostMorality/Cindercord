//! The site the `spotify-premium` tweak patches. The client takes the linked
//! Spotify account as Premium, so Listen Along works on a free one.
//!
//! The account sync reads the profile's `product` and stores
//! `product == "premium"` as the account's Premium flag:
//!
//! ```text
//! lea  r8, ["premium"]
//! push 7 / pop r9
//! call str_eq
//! jmp  +2            ; EB 02, keeps the comparison in al
//! xor  eax, eax      ; 31 C0, where a missing `product` lands
//! mov  [flag], al
//! ```
//!
//! The patch turns the `xor` into `mov al, 1` and then the `jmp` into a
//! `jmp +0` that falls onto it, so the flag is always set. Either patch alone
//! still stores a valid bool.
//!
//! From 2.0.101652 on the comparison is inline, the text checked as two
//! overlapping words:
//!
//! ```text
//! mov  ecx, "prem"
//! xor  ecx, [rax]
//! mov  edx, "mium"
//! xor  edx, [rax + 3]
//! or   edx, ecx
//! sete al
//! jmp  store
//! ..
//! jmp  +2            ; EB 02, where a missing `product` lands
//! xor  eax, eax      ; 31 C0, where a product of another length lands
//! store:
//! mov  [flag], al
//! ```
//!
//! The same two patches cover both failure paths, and `sete` becomes `setno`,
//! always true after `or`, for a product of seven other letters.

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

const PREMIUM: &[u8] = b"premium";
const PRODUCT: &[u8] = b"product";
/// `jmp short +2` and the `xor eax, eax` it skips.
const SKIP_AND_CLEAR: [u8; 4] = [0xEB, 0x02, 0x31, 0xC0];
/// The steps between the `"premium"` load and the comparison's call.
const REACH: usize = 4;
/// `"prem"` and `"mium"` as little-endian words, `"premium"` at 0 and 3.
const PREM: [u8; 4] = *b"prem";
const MIUM: [u8; 4] = *b"mium";
/// `sete al`.
const SETE_AL: [u8; 3] = [0x0F, 0x94, 0xC0];
/// The second opcode byte of `setno`.
const SETNO: u8 = 0x91;
/// The most steps from the `"prem"` load to `sete`.
const INLINE_REACH: usize = 6;

/// The comparison's patches, the `xor` first.
pub fn premium_check(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the Spotify premium check is only located on x86-64".into());
   }
   let mut found = called(ix)?;
   for hit in ix.text(PRODUCT) {
      for (site, _) in ix.loads_of(hit..hit + 1) {
         let Some(func) = ix.function(site) else {
            continue;
         };
         found.extend(inline(ix, &func.steps()));
      }
   }
   found.sort_unstable();
   found.dedup();
   let (skip, sete) = crate::one("Spotify premium check", &found)?;
   let clear = skip + 2;
   // `write_code` swaps whole words, so the two-byte `mov` lands at once only
   // inside one.
   if clear / 8 != (clear + 1) / 8 {
      return Err(format!("Spotify premium check {clear:#x} straddles a word"));
   }
   let mut patches = vec![
      CodePatch::at(ix, clear, &[0xB0, 0x01])?,
      CodePatch::at(ix, skip + 1, &[0x00])?,
   ];
   if let Some(sete) = sete {
      patches.push(CodePatch::at(ix, sete + 1, &[SETNO])?);
   }
   Ok(patches)
}

/// The `jmp +2` after each call comparing `"premium"` in a function that loads
/// `product`.
fn called(ix: &Index<'_>) -> Found<Vec<(usize, Option<usize>)>> {
   let len = ix.isa.arg(3).ok_or("no fourth argument register")?;
   let products = ix.text(PRODUCT);
   let mut found = Vec::new();
   for hit in ix.text(PREMIUM) {
      for (site, _) in ix.loads_of(hit..hit + 1) {
         let Some(func) = ix.function(site) else {
            continue;
         };
         if !func.loads().iter().any(|load| products.contains(load)) {
            continue;
         }
         let steps = func.steps();
         let Some(at) = steps.iter().position(|step| step.at == site) else {
            continue;
         };
         let near = &steps[at + 1..(at + 1 + REACH).min(steps.len())];
         let Some(call) = near.iter().position(|step| matches!(step.op, Op::Call(_))) else {
            continue;
         };
         let sized = near[..call]
            .iter()
            .any(|step| matches!(step.op, Op::Imm { reg, value } if reg == len && value == 7));
         let next = near[call].at + usize::from(near[call].len);
         if sized && ix.image.read(next, 4) == Some(&SKIP_AND_CLEAR[..]) {
            found.push((next, None));
         }
      }
   }
   Ok(found)
}

/// The `jmp +2` and `sete` of each inline comparison in `steps`: `"prem"` and
/// `"mium"` loaded, `or`ed into `sete al`, and a `jmp` to the store that
/// directly follows `jmp +2; xor eax, eax`.
fn inline(ix: &Index<'_>, steps: &[Step]) -> Vec<(usize, Option<usize>)> {
   let bytes = |step: &Step| ix.image.read(step.at, usize::from(step.len)).unwrap_or_default();
   let mut found = Vec::new();
   for (at, step) in steps.iter().enumerate() {
      if mov_imm32(bytes(step)) != Some(PREM) {
         continue;
      }
      let near = &steps[at + 1..(at + 1 + INLINE_REACH).min(steps.len())];
      if !near.iter().any(|step| mov_imm32(bytes(step)) == Some(MIUM)) {
         continue;
      }
      let Some(sete) = near.iter().position(|step| bytes(step) == SETE_AL) else {
         continue;
      };
      let ored = sete
         .checked_sub(1)
         .is_some_and(|or| matches!(bytes(&near[or]), [0x09 | 0x0B, modrm] if *modrm >= 0xC0));
      let Some(Step { op: Op::Jump(store), .. }) = steps.get(at + sete + 2) else {
         continue;
      };
      let skip = store.wrapping_sub(SKIP_AND_CLEAR.len());
      if ored && ix.image.read(skip, SKIP_AND_CLEAR.len()) == Some(&SKIP_AND_CLEAR[..]) {
         found.push((skip, Some(near[sete].at)));
      }
   }
   found
}

/// The immediate of a `mov r32, imm32`.
fn mov_imm32(insn: &[u8]) -> Option<[u8; 4]> {
   match insn {
      [0xB8..=0xBF, imm @ ..] | [0x41, 0xB8..=0xBF, imm @ ..] => imm.try_into().ok(),
      _ => None,
   }
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   premium_check(ix).map(|patches| format!("{patches:x?}"))
}
