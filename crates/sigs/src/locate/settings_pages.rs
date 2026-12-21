//! The settings view's open animation and delay, which `BetterSettings` removes
//! with its `disableFade` setting, for the `no-settings-animation` tweak.
//!
//! The settings layer host loads `settings-layer` and
//! `standard-sidebar-view-fade`. It animates the settings card through a
//! helper only it calls, which builds the card's open and close springs on the
//! stack, both tagged `8` (`Spring`) from one `push 8; pop rax`, and keeps a
//! closed layer mounted until 300 ms have passed, a `cmp` of the elapsed
//! nanoseconds with `300_000_000`: the same shape as the workspace modal card
//! ([`super::no_modal_animation`]). Tag `0xA` is the variant mana-gpui's
//! `animate` runs for reduced motion, which lands on the target at once.
//!
//! The sidebar's own fade runs only when a check before it answers true
//! (`test al, al; je skip`), and the skipped path uses full opacity, so the
//! `je` becomes a `jmp`.

use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
      Op,
      Step,
   },
   locate::CodePatch,
   one,
};

const LAYER: &[u8] = b"settings-layer";
const SIDEBAR_FADE: &[u8] = b"standard-sidebar-view-fade";
/// `push 8`, the spring tag, popped into the register both configs store.
const SPRING: [u8; 2] = [0x6A, 0x08];
/// `pop rax`, which follows [`SPRING`].
const POP_RAX: [u8; 1] = [0x58];
/// The animation config tag that runs no transition.
const INSTANT: u8 = 0x0A;
/// `cmp edx, 300_000_000`, the closed layer's keep-alive.
const KEEP_ALIVE: [u8; 6] = [0x81, 0xFA, 0x00, 0xA3, 0xE1, 0x11];
/// `test al, al`, the fade check's answer.
const TEST_AL: [u8; 2] = [0x84, 0xC0];
/// The opcodes of `je rel8` and `jmp rel8`, which share the displacement.
const JE_SHORT: u8 = 0x74;
const JMP_SHORT: u8 = 0xEB;

/// The patches dropping the settings view's open and close animation:
///
/// - The `push 8` tag of the card's springs becomes `push 0xA`, so the card
///   appears and goes at once.
/// - The keep-alive's 300 ms becomes 0, so closed settings unmount on their
///   next frame.
/// - The sidebar fade's `je` becomes `jmp`, so the sidebar shows at full
///   opacity at once.
///
/// Each patch is a single byte or one aligned immediate and is safe alone.
pub fn settings_animation(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the settings layer is only located on x86-64".into());
   }
   let host = ix.literal(LAYER).one("settings layer")?;
   let fade = ix.literal(SIDEBAR_FADE).one("settings sidebar fade")?;
   if fade.start != host.start {
      return Err(format!(
         "settings layer {:#x} and sidebar fade {:#x} are in different functions",
         host.start, fade.start
      ));
   }
   let (tag, keep_alive) = card(ix, &host)?;
   let host_steps = host.steps();
   let fades = ix.text(SIDEBAR_FADE);
   let skip = fade_skip(&insns(ix, &host_steps), |step| {
      matches!(step.op, Op::Addr { target, .. } if fades.contains(&target))
   })?;
   Ok(vec![
      CodePatch::at(ix, tag, &[INSTANT])?,
      CodePatch::whole(ix, keep_alive, &[0; 4])?,
      CodePatch::at(ix, skip, &[JMP_SHORT])?,
   ])
}

/// The card helper's spring tag and keep-alive immediate: the one function
/// the host calls, called by nothing else, that holds exactly one of each.
fn card(ix: &Index<'_>, host: &Func<'_>) -> Found<(usize, usize)> {
   let mut callees = host.calls();
   callees.sort_unstable();
   callees.dedup();
   let mut found = Vec::new();
   for callee in callees {
      let Ok(func) = ix.func(callee) else {
         continue;
      };
      let steps = func.steps();
      let list = insns(ix, &steps);
      let (tags, alives) = (spring_tags(&list), keep_alives(&list));
      if tags.len() != 1 || alives.len() != 1 {
         continue;
      }
      if func.callers().iter().any(|caller| caller.start != host.start) {
         continue;
      }
      found.push((tags[0], alives[0]));
   }
   let (tag, site) = one("settings card helper", &found)?;
   if !aligned(site) {
      return Err(format!(
         "settings keep-alive {site:#x} straddles an aligned word"
      ));
   }
   Ok((tag, site))
}

/// Each step with its bytes, skipping any unmapped one.
fn insns<'a>(ix: &'a Index<'_>, steps: &'a [Step]) -> Vec<(&'a Step, &'a [u8])> {
   steps
      .iter()
      .filter_map(|step| Some((step, ix.image.read(step.at, usize::from(step.len))?)))
      .collect()
}

/// The tag byte of every `push 8` directly followed by `pop rax`.
fn spring_tags(list: &[(&Step, &[u8])]) -> Vec<usize> {
   list
      .windows(2)
      .filter(|pair| pair[0].1 == SPRING && pair[1].1 == POP_RAX)
      .map(|pair| pair[0].0.at + 1)
      .collect()
}

/// The immediate of every `cmp edx, 300_000_000`.
fn keep_alives(list: &[(&Step, &[u8])]) -> Vec<usize> {
   list
      .iter()
      .filter(|(_, bytes)| *bytes == KEEP_ALIVE)
      .map(|(step, _)| step.at + 2)
      .collect()
}

/// The `je` of the one `test al, al; je rel8` directly before a step `loads`
/// picks, which loads the sidebar fade's id.
fn fade_skip(list: &[(&Step, &[u8])], loads: impl Fn(&Step) -> bool) -> Found<usize> {
   let sites = list
      .windows(3)
      .filter(|three| {
         three[0].1 == TEST_AL
            && three[1].1.len() == 2
            && three[1].1[0] == JE_SHORT
            && loads(three[2].0)
      })
      .map(|three| three[1].0.at)
      .collect::<Vec<_>>();
   one("settings sidebar fade skip", &sites)
}

/// A 4-byte immediate at `site` sits in one aligned 8-byte word.
const fn aligned(site: usize) -> bool {
   site / 8 == (site + 3) / 8
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   settings_animation(ix).map(|patches| format!("{patches:x?}"))
}

#[cfg(test)]
mod tests {
   use super::*;
   use crate::index::Native;

   fn step(at: usize, len: u8, op: Op) -> Step {
      Step {
         at,
         len,
         op,
         writeback: None,
         writes: 0,
         indexed_store: None,
         native: Native::Thumb(0),
      }
   }

   fn other(at: usize, len: u8) -> Step {
      step(at, len, Op::Other)
   }

   #[test]
   fn a_spring_tag_needs_its_pop() {
      let steps = [other(0x10, 2), other(0x12, 1), other(0x13, 2), other(0x15, 2)];
      let list = [
         (&steps[0], &SPRING[..]),
         (&steps[1], &POP_RAX[..]),
         (&steps[2], &SPRING[..]),
         (&steps[3], &[0x59u8][..]),
      ];
      assert_eq!(spring_tags(&list), [0x11]);
   }

   #[test]
   fn the_keep_alive_points_at_its_immediate() {
      let steps = [other(0x7E, 6), other(0x84, 6)];
      let list = [
         (&steps[0], &KEEP_ALIVE[..]),
         (&steps[1], &[0x81u8, 0xFA, 0, 0, 0, 0][..]),
      ];
      assert_eq!(keep_alives(&list), [0x80]);
      assert!(aligned(0x80));
      assert!(aligned(0x84));
      assert!(!aligned(0x85));
   }

   #[test]
   fn the_fade_skip_is_the_je_before_the_fade_load() {
      const FADE: usize = 0x5000;
      let load = |target| {
         step(
            0,
            7,
            Op::Addr {
               reg: 0,
               target,
            },
         )
      };
      let steps = [
         other(0xC8, 2),
         step(0xCA, 2, Op::Branch(0x131)),
         Step { at: 0xCC, ..load(FADE) },
         other(0xD3, 2),
         step(0xD5, 2, Op::Branch(0x200)),
         Step { at: 0xD7, ..load(0x6000) },
      ];
      let list = [
         (&steps[0], &TEST_AL[..]),
         (&steps[1], &[JE_SHORT, 0x65][..]),
         (&steps[2], &[0x48u8, 0x8D, 0x15, 0, 0, 0, 0][..]),
         (&steps[3], &TEST_AL[..]),
         (&steps[4], &[JE_SHORT, 0x10][..]),
         (&steps[5], &[0x48u8, 0x8D, 0x15, 0, 0, 0, 0][..]),
      ];
      let picks = |step: &Step| matches!(step.op, Op::Addr { target, .. } if target == FADE);
      assert_eq!(fade_skip(&list, picks), Ok(0xCA));
      assert!(fade_skip(&list[..2], picks).is_err());
   }
}
