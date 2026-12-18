//! The sites the `more-user-tags` tweak patches: the APP tag's text, which the
//! original's "Replaces app for bot" switch turns back into BOT.
//!
//! Each place that draws the APP tag looks its text up by key and falls back
//! to the English text when the key is missing:
//!
//! ```text
//! lea  rax, ["APP"]          ; the fallback, three bytes long
//! ...
//! lea  rdx, ["APP_TAG"]      ; the key
//! push 7 / pop r8            ; its length
//! mov  r9, 8A260E53786413F5h ; its hash
//! call lookup
//! ```
//!
//! The literal pool keeps the fallback right before the key, `APPAPP_TAG`, and
//! the key's hash in `r9` is what marks the load as this lookup.
//! Each site gets two patches: the fallback `lea` points at a `BOT` already in
//! the image, and one byte of the hash changes so the lookup misses and the
//! fallback is drawn. Either alone still draws APP: a moved fallback is unused
//! while the lookup hits, and a missed lookup with the old fallback shows APP.
//!
//! The fallback is loaded before the hash, so the hash patches come after
//! every fallback patch: [`crate::locate::apply_all`] writes them in that order
//! and restores them in reverse, and a fallback whose `disp32` straddles two
//! words is never read half written by a lookup that misses.

use crate::{
   Found,
   index::{
      Index,
      Isa,
      Native,
      Op,
      Step,
   },
   locate::CodePatch,
};

/// The fallback text and key, side by side in the literal pool.
const POOLED: &[u8] = b"APPAPP_TAG";
/// The fallback's length in [`POOLED`].
const FALLBACK: usize = 3;
/// The key's hash, passed in `r9`. Pooled literals run together with no
/// terminator, so a load of `APP_TAG` may be a longer key's; the hash tells
/// them apart.
const HASH: u64 = 0x8A26_0E53_7864_13F5;
/// The text the fallback is pointed at.
const BOT: &[u8] = b"BOT";
/// The most steps between the key's `lea` and the lookup call.
const TO_CALL: usize = 12;
/// The most bytes between the fallback's `lea` and the key's.
const TO_FALLBACK: usize = 0x100;

/// One APP tag lookup.
#[derive(Clone, Copy, Debug)]
pub struct AppTag {
   /// The `lea` of the key.
   pub key_site:      usize,
   /// The `lea` of the fallback text.
   pub fallback_site: usize,
   /// The `mov r9, imm64` of the hash.
   pub hash_site:     usize,
   /// The lookup it calls.
   pub lookup:        usize,
}

/// Every APP tag lookup, each checked to call the same lookup.
pub fn app_tags(ix: &Index<'_>) -> Found<Vec<AppTag>> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the APP tag is only located on x86-64".into());
   }
   let keys = ix
      .text(POOLED)
      .into_iter()
      .map(|hit| hit + FALLBACK)
      .collect::<Vec<_>>();
   if keys.is_empty() {
      return Err("no APP_TAG key behind its APP fallback".into());
   }
   let mut tags = Vec::new();
   let mut skipped = Vec::new();
   for key in keys {
      for (site, _) in ix.loads_of(key..key + 1) {
         match app_tag(ix, site, key) {
            Some(tag) => tags.push(tag),
            None => skipped.push(site),
         }
      }
   }
   if tags.is_empty() {
      return Err(format!(
         "no APP tag lookup among the key's loads {skipped:#x?}"
      ));
   }
   let lookup = tags[0].lookup;
   if let Some(odd) = tags.iter().find(|tag| tag.lookup != lookup) {
      return Err(format!(
         "APP tag lookups call {lookup:#x} and {:#x} at {:#x}",
         odd.lookup, odd.key_site
      ));
   }
   tags.sort_by_key(|tag| tag.key_site);
   Ok(tags)
}

/// The lookup whose key `lea` sits at `site`, with its fallback and hash.
fn app_tag(ix: &Index<'_>, site: usize, key: usize) -> Option<AppTag> {
   let steps = ix.function(site)?.steps();
   let at = steps.iter().position(|step| step.at == site)?;
   let mut hash_site = None;
   let mut lookup = None;
   for step in steps.iter().skip(at + 1).take(TO_CALL) {
      match step.op {
         Op::Imm { value: HASH, .. } if step.len == 10 => hash_site = Some(step.at),
         Op::Call(target) => {
            lookup = Some(target);
            break;
         },
         _ => {},
      }
   }
   let (hash_site, lookup) = (hash_site?, lookup?);
   let fallback = steps[..at]
      .iter()
      .rev()
      .take_while(|step| site - step.at <= TO_FALLBACK)
      .find(|step| is_lea_of(step, key - FALLBACK))?;
   Some(AppTag {
      key_site: site,
      fallback_site: fallback.at,
      hash_site,
      lookup,
   })
}

/// Whether `step` is a 7-byte `lea reg, [rip + disp32]` of `target`.
const fn is_lea_of(step: &Step, target: usize) -> bool {
   step.len == 7
      && matches!(step.native, Native::X86(iced_x86::Mnemonic::Lea))
      && matches!(step.op, Op::Addr { target: at, .. } if at == target)
}

/// The patches that draw BOT where the APP tag is, the fallbacks' first.
///
/// - Each fallback's `disp32`, the `lea`'s last four bytes, points at a `BOT`
///   in the image.
/// - Each hash's top byte, the `mov`'s last, gets its top bit flipped, so no
///   key matches it.
pub fn bot_tags(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   let tags = app_tags(ix)?;
   let bot = *ix.text(BOT).first().ok_or("no BOT text in the image")?;
   let mut patches = Vec::with_capacity(tags.len() * 2);
   for tag in &tags {
      let disp_at = tag.fallback_site + 3;
      let end = tag.fallback_site + 7;
      let disp = i32::try_from(bot.cast_signed() - end.cast_signed()).map_err(|_| {
         format!(
            "BOT at {bot:#x} is out of reach of {:#x}",
            tag.fallback_site
         )
      })?;
      patches.push(CodePatch::at(ix, disp_at, &disp.to_le_bytes())?);
   }
   for tag in &tags {
      let top = tag.hash_site + 9;
      let byte = ix
         .image
         .read(top, 1)
         .ok_or_else(|| format!("{top:#x} is unmapped"))?[0];
      if u64::from(byte) != HASH >> 56 {
         return Err(format!("the hash at {:#x} is not {HASH:#x}", tag.hash_site));
      }
      patches.push(CodePatch::at(ix, top, &[byte ^ 0x80])?);
   }
   Ok(patches)
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   let tags = app_tags(ix)?;
   let patches = bot_tags(ix)?;
   Ok(format!(
      "{} APP tag lookups calling {:#x}: {:#x?}; {} patches",
      tags.len(),
      tags[0].lookup,
      tags.iter().map(|tag| tag.key_site).collect::<Vec<_>>(),
      patches.len()
   ))
}
