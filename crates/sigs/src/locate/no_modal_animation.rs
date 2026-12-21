//! The workspace modal layer's animation, which the `no-modal-animation` tweak
//! turns off. Dialogs open and close without their 300 ms animation.
//!
//! The layer host in `discord-desktop-workspace` `nav/layer_host.rs` loads
//! `modal-layer-card` and `modal-layer-closed`. It builds the card's open and
//! close springs on the stack, both tagged `8` (`Spring`) from one register,
//! and hands them to mana-gpui's `animate`. Tag `0xA` is the variant `animate`
//! runs for reduced motion: it starts no transition and lands on the target
//! at once. A closed layer then stays mounted until the time since it closed
//! reaches 300 ms, a `cmp` of the elapsed nanoseconds with `300_000_000`.

use crate::{
   Found,
   index::{
      Index,
      Isa,
      Step,
   },
   locate::CodePatch,
   one,
};

const CARD: &[u8] = b"modal-layer-card";
const CLOSED: &[u8] = b"modal-layer-closed";
/// `push 8`, the spring tag, popped into the register both configs store.
const SPRING: [u8; 2] = [0x6A, 0x08];
/// `pop rax`, which follows [`SPRING`].
const POP_RAX: [u8; 1] = [0x58];
/// The immediate of `mov r32, 8`, the same tag in a build compiled for speed.
const SPRING_IMM: [u8; 4] = [0x08, 0, 0, 0];
/// The second opcode bytes of `cmovae` and `cmovno`.
const CMOVAE: u8 = 0x43;
const CMOVNO: u8 = 0x41;
/// How many flag-preserving moves may sit between the keep-alive and its
/// `cmovae`.
const MOVES_BEFORE_CMOV: usize = 2;
/// The animation config tag that runs no transition.
const INSTANT: u8 = 0x0A;
/// `cmp edx, 300_000_000`, the closed layer's keep-alive.
const KEEP_ALIVE: [u8; 6] = [0x81, 0xFA, 0x00, 0xA3, 0xE1, 0x11];

/// The patches dropping the workspace modal card's animation:
///
/// - The `push 8` or `mov r32, 8` tag of the card's open and close springs
///   becomes `0xA`,
///   so the card appears and goes at once.
/// - The keep-alive's 300 ms becomes 0, so a closed layer unmounts on its next
///   frame instead of 300 ms later. See [`drop_keep_alive`] for a build where
///   the immediate straddles a word.
///
/// Either patch alone is safe: an instant card is kept mounted unseen for 300
/// ms, and an animated one is cut off when it closes.
pub fn modal_layer(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the modal layer is only located on x86-64".into());
   }
   let host = ix.literal(CARD).one("modal layer card")?;
   let closed = ix.literal(CLOSED).one("modal layer closed")?;
   if closed.start != host.start {
      return Err(format!(
         "modal layer card {:#x} and closed {:#x} are in different functions",
         host.start, closed.start
      ));
   }
   let steps = host.steps();
   let list = steps
      .iter()
      .filter_map(|step| Some((step, bytes(ix, step)?)))
      .collect::<Vec<_>>();
   let tags = list
      .windows(2)
      .filter(|pair| loads_spring(pair[0].1, pair[1].1))
      .map(|pair| pair[0].0.at + 1)
      .collect::<Vec<_>>();
   let tag = one("modal spring tag", &tags)?;
   let cmps = list
      .iter()
      .enumerate()
      .filter(|(_, (_, insn))| *insn == KEEP_ALIVE)
      .map(|(at, _)| at)
      .collect::<Vec<_>>();
   let at = one("modal keep-alive", &cmps)?;
   Ok(vec![CodePatch::at(ix, tag, &[INSTANT])?, drop_keep_alive(ix, &list, at)?])
}

/// Whether the instruction bytes `load`, with `next` after them, put the
/// spring tag in a register. The tag is the second byte either way.
pub(super) fn loads_spring(load: &[u8], next: &[u8]) -> bool {
   match load {
      [0xB8..=0xBF, imm @ ..] => *imm == SPRING_IMM,
      _ => *load == SPRING && *next == POP_RAX,
   }
}

/// The patch dropping the keep-alive `cmp` at `list[at]`: its 300 ms immediate
/// becomes 0 when it sits in one aligned word, else the `cmovae` acting on it
/// becomes `cmovno`. Elapsed nanoseconds stay below one second, so that `cmp`
/// never overflows and `cmovno` always moves, as it would against 0.
pub(super) fn drop_keep_alive(
   ix: &Index<'_>,
   list: &[(&Step, &[u8])],
   at: usize,
) -> Found<CodePatch> {
   let (cmp, _) = list.get(at).ok_or("the keep-alive is out of range")?;
   let site = cmp.at + 2;
   if site / 8 == (site + 3) / 8 {
      return CodePatch::whole(ix, site, &[0; 4]);
   }
   for (step, insn) in list.iter().skip(at + 1).take(MOVES_BEFORE_CMOV + 1) {
      if let Some(opcode) = cmovae_opcode(insn) {
         return CodePatch::at(ix, step.at + opcode, &[CMOVNO]);
      }
      if !register_move(insn) {
         break;
      }
   }
   Err(format!(
      "keep-alive {site:#x} straddles an aligned word and no cmovae follows it"
   ))
}

/// The offset of the second opcode byte of a register `cmovae`.
fn cmovae_opcode(insn: &[u8]) -> Option<usize> {
   let rex = usize::from(matches!(insn.first(), Some(0x40..=0x4F)));
   match insn.get(rex..)? {
      [0x0F, CMOVAE, modrm] if *modrm >= 0xC0 => Some(rex + 1),
      _ => None,
   }
}

/// Whether `insn` is a register `mov` or `movzx`, which leave the flags alone.
fn register_move(insn: &[u8]) -> bool {
   let rex = usize::from(matches!(insn.first(), Some(0x40..=0x4F)));
   match insn.get(rex..) {
      Some([0x89 | 0x8B, modrm] | [0x0F, 0xB6 | 0xB7, modrm]) => *modrm >= 0xC0,
      _ => false,
   }
}

fn bytes<'a>(ix: &'a Index<'_>, step: &Step) -> Option<&'a [u8]> {
   ix.image.read(step.at, usize::from(step.len))
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   modal_layer(ix).map(|patches| format!("{patches:x?}"))
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn only_a_register_cmovae_is_patched() {
      assert_eq!(cmovae_opcode(&[0x44, 0x0F, 0x43, 0xF9]), Some(2));
      assert_eq!(cmovae_opcode(&[0x0F, 0x43, 0xC1]), Some(1));
      assert_eq!(cmovae_opcode(&[0x0F, 0x43, 0x01]), None);
      assert_eq!(cmovae_opcode(&[0x0F, 0x42, 0xC1]), None);
   }

   #[test]
   fn only_register_moves_sit_before_the_cmov() {
      assert!(register_move(&[0x45, 0x0F, 0xB6, 0xFF]));
      assert!(register_move(&[0x89, 0xC8]));
      assert!(!register_move(&[0x31, 0xC9]));
      assert!(!register_move(&[0x8B, 0x01]));
   }
}
