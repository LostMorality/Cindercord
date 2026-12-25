//! The typing dots' animation, which the `still-typing-dots` tweak stops, as
//! Equicord's `NoTypingAnimation` does.
//!
//! Three places draw typing dots, each with its own read-only copy of the
//! loop's settings, which some builds merge: how long one round takes, how
//! long it takes with reduced motion, and whether it rests while the window
//! isn't focused. The loop
//! answers no phase both while it rests and when a round takes no time, so a
//! copy with both durations at zero draws the dots as in a window that isn't
//! focused.
//!
//! The settings are data, read whole at each frame. Every mix of the shipped
//! and the zeroed words is a valid duration.

use std::time::Duration;

use crate::{
   Found,
   index::{
      Func,
      Funcs,
      Index,
   },
   locate::CodePatch,
   only,
};

/// The files that draw typing dots: the chat's typing bar and lists, an
/// avatar's status, and the call button of a chat.
const SOURCES: [&str; 3] = [
   "src/typing_dots_native.rs",
   "components/avatar_status.rs",
   "voice/call_chat_button.rs",
];

/// The loop's settings, a 64-byte block and what follows it.
const SETTINGS: usize = 80;
/// Where the two durations start, 12 bytes each: `u64` seconds, then `u32`
/// nanoseconds.
const ROUNDS: [usize; 2] = [0, 16];
/// How far what the patches change reaches.
const PATCHED: usize = ROUNDS[1] + 12;
/// Where the settings say that the loop rests while the window isn't focused.
const RESTS: usize = 72;
/// The longest round taken for one.
const LONGEST: Duration = Duration::from_secs(10);

/// What `sigscan` prints for this locator.
pub fn probe(ix: &Index<'_>) -> Found<String> {
   still(ix).map(|patches| format!("{patches:x?}"))
}

/// The patches that leave every typing dots loop without a duration.
pub fn still(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
   let funcs = SOURCES.map(|source| ix.source(source));
   let mut settings = funcs
      .iter()
      .zip(SOURCES)
      .map(|(funcs, source)| settings_of(ix, funcs, source))
      .collect::<Found<Vec<usize>>>()?;
   settings.sort_unstable();
   settings.dedup();
   for &at in &settings {
      for (site, _) in ix.loads_of(at..at + PATCHED) {
         let ours = ix
            .function(site)
            .is_some_and(|by| funcs.iter().any(|funcs| funcs.iter().any(|func| func.start == by.start)));
         if !ours {
            return Err(format!("{site:#x} reads the typing dots settings at {at:#x} too"));
         }
      }
   }
   settings
      .iter()
      .flat_map(|at| ROUNDS.iter().flat_map(move |round| [at + round, at + round + 8]))
      .map(|word| CodePatch::whole(ix, word, &[0; 4]))
      .collect()
}

/// The one copy of the settings that `funcs`, the functions of `source`, read.
fn settings_of(ix: &Index<'_>, funcs: &Funcs<'_>, source: &str) -> Found<usize> {
   let found = funcs
      .iter()
      .flat_map(Func::loads)
      .filter(|&at| ix.image.read(at, SETTINGS).is_some_and(is_settings))
      .collect::<Vec<_>>();
   only(found, &format!("typing dots settings of {source}"))
}

/// Whether `bytes` are a loop's settings with a round of its own, a longer one
/// for reduced motion, and a rest while the window isn't focused.
fn is_settings(bytes: &[u8]) -> bool {
   let round = |at: usize| {
      let secs = u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?);
      let nanos = u32::from_le_bytes(bytes.get(at + 8..at + 12)?.try_into().ok()?);
      (secs <= LONGEST.as_secs() && nanos < 1_000_000_000).then(|| Duration::new(secs, nanos))
   };
   let [Some(usual), Some(reduced)] = ROUNDS.map(round) else {
      return false;
   };
   !usual.is_zero()
      && reduced == usual * 2
      && bytes.get(RESTS..SETTINGS) == Some(&1u64.to_le_bytes()[..])
}

#[cfg(test)]
mod tests {
   use super::*;

   fn settings(usual: Duration, reduced: Duration, rests: u8) -> Vec<u8> {
      let mut bytes = vec![0; SETTINGS];
      for (at, round) in ROUNDS.into_iter().zip([usual, reduced]) {
         bytes[at..at + 8].copy_from_slice(&round.as_secs().to_le_bytes());
         bytes[at + 8..at + 12].copy_from_slice(&round.subsec_nanos().to_le_bytes());
      }
      bytes[RESTS] = rests;
      bytes
   }

   #[test]
   fn settings_are_two_rounds_and_a_rest() {
      let (usual, reduced) = (Duration::from_millis(1200), Duration::from_millis(2400));
      assert!(is_settings(&settings(usual, reduced, 1)));
      assert!(!is_settings(&settings(usual, reduced, 0)));
      assert!(!is_settings(&settings(reduced, usual, 1)));
      assert!(!is_settings(&settings(Duration::ZERO, Duration::ZERO, 1)));
      assert!(!is_settings(&settings(usual, reduced, 1)[..RESTS]));
   }

   #[test]
   fn nanoseconds_past_a_second_are_no_round() {
      let mut bytes = settings(Duration::from_secs(1), Duration::from_secs(2), 1);
      bytes[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
      assert!(!is_settings(&bytes));
   }
}
