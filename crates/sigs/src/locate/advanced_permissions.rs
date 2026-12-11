//! The site the `advanced-permissions` tweak patches. A channel's permission
//! page opens on its advanced view.
//!
//! The page keeps whether it shows the advanced view in its state, set when
//! the state is made from the saved `libdiscord.channel_permissions.
//! advanced_mode` setting: the setting's key is passed to a getter answering
//! `Option<bool>` (`2` for unset), and `and al, 1` turns its answer into the
//! flag. The page's toggle reads the same key to flip it, without the `and`.
//! Windows 2.0.100825 has the getter's `and al, 1` once, two steps after the
//! call.

use iced_x86::Mnemonic;

use crate::{
   Found,
   index::{
      Index,
      Isa,
      Native,
      Op,
   },
   locate::CodePatch,
};

const KEY: &[u8] = b"libdiscord.channel_permissions.advanced_mode";
/// The steps after the getter's call searched for its `and al, 1`.
const AFTER: usize = 3;

/// The state's `and al, 1` after the setting's getter, turned into `mov al,
/// 1` (`24 01` to `B0 01`), so a new page state starts in the advanced view.
/// The page's toggle still switches it back for that page.
pub fn advanced_mode(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("advanced permissions: x86-64 only".to_owned());
   }
   let keys = ix
      .text(KEY)
      .into_iter()
      .flat_map(|string| ix.image.pointers_to(string));
   let mut sites = Vec::new();
   for key in keys {
      if ix.image.read_usize(key + 8) != Some(KEY.len()) {
         continue;
      }
      for (load, _) in ix.loads_of(key..key + 0x18) {
         let Some(func) = ix.function(load) else {
            continue;
         };
         let steps = func.steps();
         let Some(call) = steps
            .iter()
            .position(|step| step.at > load && matches!(step.op, Op::Call(_)))
         else {
            continue;
         };
         sites.extend(
            steps[call + 1..]
               .iter()
               .take(AFTER)
               .filter(|step| {
                  matches!(step.native, Native::X86(Mnemonic::And))
                     && ix.image.read(step.at, 2) == Some(&[0x24, 0x01][..])
               })
               .map(|step| step.at),
         );
      }
   }
   sites.sort_unstable();
   sites.dedup();
   let [site] = sites[..] else {
      return Err(format!(
         "advanced permissions: {} state inits read the setting, expected 1",
         sites.len()
      ));
   };
   Ok(vec![CodePatch::at(ix, site, &[0xB0, 0x01])?])
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   advanced_mode(ix).map(|patches| format!("{patches:x?}"))
}
