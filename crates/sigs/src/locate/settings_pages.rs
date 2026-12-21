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
//! (`test al, al; je skip`), and the skipped path uses full opacity, the
//! constant the fade clamps to, so the `je` becomes a `jmp`.

use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
      Op,
      Step,
   },
   locate::{
      CodePatch,
      no_modal_animation::{
         drop_keep_alive,
         loads_spring,
      },
   },
   one,
};

const LAYER: &[u8] = b"settings-layer";
const SIDEBAR_FADE: &[u8] = b"standard-sidebar-view-fade";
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
/// - The `push 8` or `mov r32, 8` tag of the card's springs becomes `0xA`, so
///   the card appears and goes at once.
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
      keep_alive,
      CodePatch::at(ix, skip, &[JMP_SHORT])?,
   ])
}

/// The card helper's spring tag and keep-alive patch: the one function the
/// host calls, called by nothing else, that holds exactly one of each.
fn card(ix: &Index<'_>, host: &Func<'_>) -> Found<(usize, CodePatch)> {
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
      found.push((tags[0], drop_keep_alive(ix, &list, alives[0])));
   }
   match found.pop() {
      Some((tag, patch)) if found.is_empty() => Ok((tag, patch?)),
      _ => Err(format!("settings card helper matched {} times", found.len() + 1)),
   }
}

/// Each step with its bytes, skipping any unmapped one.
fn insns<'a>(ix: &'a Index<'_>, steps: &'a [Step]) -> Vec<(&'a Step, &'a [u8])> {
   steps
      .iter()
      .filter_map(|step| Some((step, ix.image.read(step.at, usize::from(step.len))?)))
      .collect()
}

/// The tag byte of every spring tag load.
fn spring_tags(list: &[(&Step, &[u8])]) -> Vec<usize> {
   list
      .windows(2)
      .filter(|pair| loads_spring(pair[0].1, pair[1].1))
      .map(|pair| pair[0].0.at + 1)
      .collect()
}

/// The index of every `cmp edx, 300_000_000`.
fn keep_alives(list: &[(&Step, &[u8])]) -> Vec<usize> {
   list
      .iter()
      .enumerate()
      .filter(|(_, (_, bytes))| *bytes == KEEP_ALIVE)
      .map(|(at, _)| at)
      .collect()
}

/// The `je` of the one `test al, al; je rel8` that skips the sidebar fade:
/// it jumps to a `movss` of the constant the fade clamps the same register to,
/// and the fade load `loads` picks sits between it and where that path
/// rejoins. A build compiled for speed puts more code before the load, and
/// the skip path out of line.
fn fade_skip(list: &[(&Step, &[u8])], loads: impl Fn(&Step) -> bool) -> Found<usize> {
   let fades = list
      .iter()
      .enumerate()
      .filter(|(_, (step, _))| loads(step))
      .map(|(at, _)| at)
      .collect::<Vec<_>>();
   let fade = one("settings sidebar fade load", &fades)?;
   let index = |addr: usize| list.iter().position(|(step, _)| step.at == addr);
   let sites = list
      .windows(2)
      .enumerate()
      .take(fade)
      .filter_map(|(at, pair)| {
         let (je, insn) = pair[1];
         let ([JE_SHORT, _], Op::Branch(target)) = (insn, je.op) else {
            return None;
         };
         if pair[0].1 != TEST_AL {
            return None;
         }
         let skip = index(target)?;
         let clamp = movss_constant(list[skip])?;
         let rejoin = match list.get(skip + 1)?.0 {
            Step { op: Op::Jump(back), .. } => *back,
            next => next.at,
         };
         // The fade path runs from the fade load to the rejoin, around the
         // skip's own `movss`.
         let path = list[fade..]
            .iter()
            .take_while(|(step, _)| step.at < rejoin)
            .filter(|(step, _)| step.at != target);
         (at + 1 < fade && list[fade].0.at < rejoin)
            .then_some(je.at)
            .filter(|_| path.clone().any(|&item| movss_constant(item) == Some(clamp)))
      })
      .collect::<Vec<_>>();
   one("settings sidebar fade skip", &sites)
}

/// The register and constant's address of a `movss xmm, [rip + disp32]`.
const fn movss_constant((step, insn): (&Step, &[u8])) -> Option<(u8, usize)> {
   let (rex, rest) = match insn {
      [0xF3, rex @ 0x40..=0x4F, rest @ ..] => (*rex, rest),
      [0xF3, rest @ ..] => (0x40, rest),
      _ => return None,
   };
   let [0x0F, 0x10, modrm, d0, d1, d2, d3] = *rest else {
      return None;
   };
   if modrm & 0xC7 != 0x05 {
      return None;
   }
   let reg = ((rex & 4) << 1) | ((modrm >> 3) & 7);
   let disp = i32::from_le_bytes([d0, d1, d2, d3]) as isize;
   Some((reg, (step.at + insn.len()).wrapping_add_signed(disp)))
}

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   settings_animation(ix).map(|patches| format!("{patches:x?}"))
}

#[cfg(test)]
mod tests {
   use super::*;
   use crate::index::Native;

   const SPRING: [u8; 2] = [0x6A, 0x08];
   const POP_RAX: [u8; 1] = [0x58];

   fn step(at: usize, len: u8, op: Op) -> Step {
      Step {
         at,
         len,
         op,
         writeback: None,
         writes: 0,
         untraced: 0,
         untraced_load: None,
         moves_sp: false,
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
      let list = [
         (&steps[0], &[0xB9u8, 8, 0, 0, 0][..]),
         (&steps[1], &[0xB9u8, 8, 1, 0, 0][..]),
         (&steps[2], &[0x90u8][..]),
      ];
      assert_eq!(spring_tags(&list), [0x11]);
   }

   #[test]
   fn the_keep_alive_is_found_by_its_bytes() {
      let steps = [other(0x7E, 6), other(0x84, 6)];
      let list = [
         (&steps[0], &[0x81u8, 0xFA, 0, 0, 0, 0][..]),
         (&steps[1], &KEEP_ALIVE[..]),
      ];
      assert_eq!(keep_alives(&list), [1]);
   }

   #[test]
   fn the_fade_skip_jumps_to_the_fade_clamp() {
      const FADE: usize = 0x5000;
      let load = step(0xCC, 7, Op::Addr { reg: 0, target: FADE });
      let steps = [
         other(0xC8, 2),
         step(0xCA, 2, Op::Branch(0xDE)),
         load,
         other(0xD3, 9),
         step(0xDC, 2, Op::Jump(0xE7)),
         other(0xDE, 9),
         other(0xE7, 2),
      ];
      let movss = |disp: u32| {
         let mut insn = vec![0xF3u8, 0x44, 0x0F, 0x10, 0x05];
         insn.extend(disp.to_le_bytes());
         insn
      };
      let (clamp, skip, other_constant) = (movss(0xF24), movss(0xF19), movss(0xF1D));
      let mut list = vec![
         (&steps[0], &TEST_AL[..]),
         (&steps[1], &[JE_SHORT, 0x12][..]),
         (&steps[2], &[0x48u8, 0x8D, 0x15, 0, 0, 0, 0][..]),
         (&steps[3], &clamp[..]),
         (&steps[4], &[JMP_SHORT, 0x09][..]),
         (&steps[5], &skip[..]),
         (&steps[6], &[0x90u8, 0x90][..]),
      ];
      let picks = |step: &Step| matches!(step.op, Op::Addr { target, .. } if target == FADE);
      assert_eq!(movss_constant(list[3]), Some((8, 0x1000)));
      assert_eq!(fade_skip(&list, picks), Ok(0xCA));
      list[5].1 = &other_constant[..];
      assert!(fade_skip(&list, picks).is_err());
   }
}
