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

use crate::{
   Found,
   index::{
      Index,
      Isa,
      Op,
   },
   locate::CodePatch,
};

const PREMIUM: &[u8] = b"premium";
const PRODUCT: &[u8] = b"product";
/// `jmp short +2` and the `xor eax, eax` it skips.
const SKIP_AND_CLEAR: [u8; 4] = [0xEB, 0x02, 0x31, 0xC0];
/// The steps between the `"premium"` load and the comparison's call.
const REACH: usize = 4;

/// The comparison's two patches, the `xor` first.
pub fn premium_check(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the Spotify premium check is only located on x86-64".into());
   }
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
            found.push(next);
         }
      }
   }
   found.sort_unstable();
   found.dedup();
   let skip = crate::one("Spotify premium check", &found)?;
   let clear = skip + 2;
   // `write_code` swaps whole words, so the two-byte `mov` lands at once only
   // inside one.
   if clear / 8 != (clear + 1) / 8 {
      return Err(format!("Spotify premium check {clear:#x} straddles a word"));
   }
   Ok(vec![
      CodePatch::at(ix, clear, &[0xB0, 0x01])?,
      CodePatch::at(ix, skip + 1, &[0x00])?,
   ])
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   premium_check(ix).map(|patches| format!("{patches:x?}"))
}
