//! Which messages start a group, so show their author and time.

use std::{
   collections::{
      BTreeMap,
      HashMap,
   },
   ops::Bound::{
      Excluded,
      Unbounded,
   },
};

/// Discord starts a new group this long after the message before.
const GROUP_MS: u64 = 7 * 60_000;
/// Messages kept per channel, and channels.
const KEPT: usize = 512;
const CHANNELS: usize = 16;

struct Seen {
   author: u64,
   /// Has a header whatever is above it, as a reply has.
   alone:  bool,
}

/// The messages drawn, by channel and id.
#[derive(Default)]
pub struct Drawn(HashMap<u64, BTreeMap<u64, Seen>>);

pub const fn sent_at(message: u64) -> u64 {
   (message >> 22) + 1_420_070_400_000
}

impl Drawn {
   /// Takes in `message`, and gives the one after it when that is to be drawn
   /// again.
   pub fn add(&mut self, channel: u64, message: u64, author: u64, alone: bool) -> Option<u64> {
      if self.0.len() >= CHANNELS && !self.0.contains_key(&channel) {
         self.0.clear();
      }
      let known = self.0.entry(channel).or_default();
      let new = known.insert(message, Seen { author, alone }).is_none();
      if known.len() > KEPT {
         known.pop_first();
      }
      let (&next, seen) = known.range((Excluded(message), Unbounded)).next()?;
      (new && seen.author == author && !seen.alone).then_some(next)
   }

   /// Forgets a deleted `message`, and gives the one after it, which may now
   /// start the group.
   pub fn remove(&mut self, channel: u64, message: u64) -> Option<u64> {
      let known = self.0.get_mut(&channel)?;
      known.remove(&message)?;
      known.range(message..).next().map(|(&next, _)| next)
   }

   /// Whether `message` goes on the group of the one before.
   pub fn grouped(&self, channel: u64, message: u64) -> bool {
      let Some(known) = self.0.get(&channel) else {
         return false;
      };
      let (Some(seen), Some((&before, last))) =
         (known.get(&message), known.range(..message).next_back())
      else {
         return false;
      };
      !seen.alone && last.author == seen.author && sent_at(message) - sent_at(before) < GROUP_MS
   }
}
