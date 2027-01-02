//! The buttons of an activity card, which the `own-activity-buttons` tweak
//! draws on the user's own card too, as Equicord's `EquiTweaks` does with
//! Show Your Own Activity Buttons on.
//!
//! The card's one builder asks whose card it draws before it picks the
//! buttons, and leaves them out for the user themselves:
//!
//! ```text
//! cmp  dword [state + n], 2       ; nobody is signed in
//! je   others
//! mov  rax, [state + n + 28h]     ; the user's own id
//! cmp  rax, [card's user]
//! jne  others
//! ```
//!
//! Making either branch jump always draws every card as someone else's.

use iced_x86::{
   Decoder,
   DecoderOptions,
   Instruction,
   Mnemonic,
   OpKind,
};

use crate::{
   Found,
   index::{
      Index,
      Isa,
   },
   locate::CodePatch,
};

/// Ids of two buttons only the card's builder gives.
const CONNECT: &[u8] = b"activity-connect-account";
const SYNC: &[u8] = b"activity-spotify-sync-wrap";
/// The tag of the account in the app's state that says there is none.
const NOBODY: u64 = 2;
/// From that tag to the account's user id.
const TO_ID: u64 = 0x28;

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Ok("x86-64 only".to_owned());
   }
   own_card_branch(ix).map(|patches| format!("{patches:x?}"))
}

/// The patch that has the builder take every card for someone else's.
pub fn own_card_branch(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the activity card's buttons are only located on x86-64".into());
   }
   let card = ix
      .literal(CONNECT)
      .and(&ix.literal(SYNC))
      .one("activity card builder")?;
   let code = ix
      .image
      .read(card.start, card.size())
      .ok_or("the activity card builder is unmapped")?;
   let insns = Decoder::with_ip(64, code, card.start as u64, DecoderOptions::NONE)
      .into_iter()
      .collect::<Vec<_>>();
   let found = insns
      .windows(5)
      .filter_map(own_check)
      .collect::<Vec<_>>();
   let [branches] = found[..] else {
      return Err(format!(
         "the activity card builder asks {} times whose it is, expected 1",
         found.len()
      ));
   };
   let mut refused = String::new();
   for branch in branches {
      let site = usize::try_from(branch.ip()).map_err(|err| err.to_string())?;
      // A near branch keeps its distance behind a one-byte `nop` and `jmp`.
      let always: &[u8] = if branch.len() == 2 { &[0xEB] } else { &[0x90, 0xE9] };
      match CodePatch::whole(ix, site, always) {
         Ok(patch) => return Ok(vec![patch]),
         Err(err) => refused = err,
      }
   }
   Err(refused)
}

/// The two branches of the check this module describes, the last first.
fn own_check(insns: &[Instruction]) -> Option<[Instruction; 2]> {
   let &[tag, signed_out, load, same, other] = insns else {
      return None;
   };
   let state = tag.memory_base();
   let fits = tag.mnemonic() == Mnemonic::Cmp
      && tag.op0_kind() == OpKind::Memory
      && tag.memory_size().size() == 4
      && tag.op1_kind() != OpKind::Register
      && tag.immediate(1) == NOBODY
      && signed_out.mnemonic() == Mnemonic::Je
      && load.mnemonic() == Mnemonic::Mov
      && load.op0_kind() == OpKind::Register
      && load.op0_register().is_gpr64()
      && load.op1_kind() == OpKind::Memory
      && load.memory_base() == state
      && load.memory_displacement64() == tag.memory_displacement64().wrapping_add(TO_ID)
      && same.mnemonic() == Mnemonic::Cmp
      && same.op_kinds().any(|kind| kind == OpKind::Memory)
      && same.op_kinds().zip(0..).any(|(kind, at)| {
         kind == OpKind::Register && same.op_register(at) == load.op0_register()
      })
      && other.mnemonic() == Mnemonic::Jne
      && other.near_branch_target() == signed_out.near_branch_target()
      && [signed_out, other]
         .iter()
         .all(|branch| matches!(branch.len(), 2 | 6));
   fits.then_some([other, signed_out])
}

#[cfg(test)]
mod tests {
   use super::*;

   fn check(code: &[u8]) -> Option<usize> {
      let insns = Decoder::with_ip(64, code, 0x1000, DecoderOptions::NONE)
         .into_iter()
         .collect::<Vec<_>>();
      own_check(&insns).map(|[last, _]| last.len())
   }

   #[test]
   fn reads_the_check_and_nothing_near_it() {
      // cmp dword [rax+2820h], 2; je +15h; mov rax, [rax+2848h];
      // cmp rax, [rbp+10h]; jne +6
      let mut code = vec![
         0x83, 0xB8, 0x20, 0x28, 0, 0, 2, 0x74, 0x13, 0x48, 0x8B, 0x80, 0x48, 0x28, 0, 0, 0x48,
         0x3B, 0x45, 0x10, 0x75, 0x06,
      ];
      assert_eq!(check(&code), Some(2));
      code[21] = 5;
      assert_eq!(check(&code), None);
      code[21] = 6;
      code[12] = 0x50;
      assert_eq!(check(&code), None);
      // The same with the tag at [rax-10h] and the id at [rax+18h].
      let mut behind = code.clone();
      behind[2..6].copy_from_slice(&(-0x10_i32).to_le_bytes());
      behind[12..16].copy_from_slice(&0x18_i32.to_le_bytes());
      assert_eq!(check(&behind), Some(2));
   }
}
