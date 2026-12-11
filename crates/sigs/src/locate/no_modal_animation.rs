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
      Func,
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
/// The animation config tag that runs no transition.
const INSTANT: u8 = 0x0A;
/// `cmp edx, 300_000_000`, the closed layer's keep-alive.
const KEEP_ALIVE: [u8; 6] = [0x81, 0xFA, 0x00, 0xA3, 0xE1, 0x11];

/// The patches dropping the workspace modal card's animation:
///
/// - The `push 8` tag of the card's open and close springs becomes `push 0xA`,
///   so the card appears and goes at once.
/// - The keep-alive's 300 ms becomes 0, so a closed layer unmounts on its next
///   frame instead of 300 ms later.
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
   let tags = steps
      .windows(2)
      .filter(|pair| bytes(ix, &pair[0]) == Some(&SPRING[..]) && bytes(ix, &pair[1]) == Some(&POP_RAX[..]))
      .map(|pair| pair[0].at + 1)
      .collect::<Vec<_>>();
   let tag = one("modal spring tag", &tags)?;
   let keep_alive = keep_alive(ix, &host, &steps)?;
   Ok(vec![
      CodePatch::at(ix, tag, &[INSTANT])?,
      CodePatch::at(ix, keep_alive, &[0; 4])?,
   ])
}

/// The address of the keep-alive's 300 ms immediate, checked to sit in one
/// aligned 8-byte word so it is written whole.
fn keep_alive(ix: &Index<'_>, host: &Func<'_>, steps: &[Step]) -> Found<usize> {
   let cmps = steps
      .iter()
      .filter(|step| bytes(ix, step) == Some(&KEEP_ALIVE[..]))
      .map(|step| step.at + 2)
      .collect::<Vec<_>>();
   let site = one("modal keep-alive", &cmps)?;
   if site / 8 != (site + 3) / 8 {
      return Err(format!(
         "modal keep-alive {site:#x} in {:#x} straddles an aligned word",
         host.start
      ));
   }
   Ok(site)
}

fn bytes<'a>(ix: &'a Index<'_>, step: &Step) -> Option<&'a [u8]> {
   ix.image.read(step.at, usize::from(step.len))
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   modal_layer(ix).map(|patches| format!("{patches:x?}"))
}
