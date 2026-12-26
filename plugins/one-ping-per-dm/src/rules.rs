//! Which messages Discord notifies about, from the account's notification
//! settings.

use std::collections::HashMap;

/// Discord's levels: every message, only mentions, nothing. Another number
/// takes the level of what it is in.
pub const ALL: u64 = 0;
pub const MENTIONS: u64 = 1;
pub const NOTHING: u64 = 2;

/// Settings of one channel, category or thread in a server.
#[derive(Clone, Copy, Default)]
pub struct Override {
   /// When its mute ends, in milliseconds since 1970, 0 without one.
   pub muted_until: u64,
   pub level:       Option<u64>,
}

/// Settings of a server, or of every private channel.
#[derive(Clone, Default)]
pub struct Rules {
   pub muted_until:       u64,
   pub level:             Option<u64>,
   /// What the server gives members who picked no level, none while unknown.
   pub default:           Option<u64>,
   pub suppress_everyone: bool,
   pub suppress_roles:    bool,
   pub overrides:         HashMap<u64, Override>,
}

/// How a message mentions the account.
#[derive(Clone, Copy, Default)]
pub struct Mentioned {
   pub user:     bool,
   pub everyone: bool,
   pub role:     bool,
}

impl Rules {
   fn mentioned(&self, by: Mentioned) -> bool {
      by.user || by.everyone && !self.suppress_everyone || by.role && !self.suppress_roles
   }

   /// Whether the server, the channel or the category it is in is muted.
   pub fn muted(&self, channel: u64, parent: Option<u64>, now: u64) -> bool {
      self.muted_until > now
         || [Some(channel), parent]
            .into_iter()
            .flatten()
            .filter_map(|id| self.overrides.get(&id))
            .any(|found| found.muted_until > now)
   }

   fn level(&self, channel: u64, parent: Option<u64>) -> u64 {
      [Some(channel), parent]
         .into_iter()
         .flatten()
         .filter_map(|id| self.overrides.get(&id)?.level)
         .chain(self.level)
         .find(|level| *level <= NOTHING)
         .or(self.default)
         .unwrap_or(MENTIONS)
   }

   /// Whether any channel could notify for a message with `by`, which settles
   /// most messages of a large server without looking up their channel.
   pub fn could_notify(&self, by: Mentioned, now: u64) -> bool {
      self.muted_until <= now
         && (self.mentioned(by)
            || self.level(0, None) == ALL
            || self
               .overrides
               .values()
               .any(|found| found.level == Some(ALL)))
   }

   /// Whether a message with `by` notifies. A thread only does for a mention,
   /// unless its `own` settings say otherwise.
   pub fn notifies(
      &self,
      channel: u64,
      parent: Option<u64>,
      thread: bool,
      own: Override,
      by: Mentioned,
      now: u64,
   ) -> bool {
      if self.muted(channel, parent, now) || own.muted_until > now {
         return false;
      }
      match own.level.unwrap_or_else(|| self.level(channel, parent)) {
         ALL if !thread || own.level.is_some() => true,
         NOTHING => false,
         _ => self.mentioned(by),
      }
   }
}

/// The UTC time `text` names, like `2026-01-01T00:00:00.000000+00:00`, in
/// milliseconds since 1970.
pub fn time(text: &str) -> Option<u64> {
   let part = |from: usize, to: usize| text.get(from..to)?.parse::<u64>().ok();
   let (year, month, day) = (part(0, 4)?, part(5, 7)?, part(8, 10)?);
   let (hour, minute, second) = (part(11, 13)?, part(14, 16)?, part(17, 19)?);
   if year < 1970 || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
      return None;
   }
   // Counted from March, so a leap day ends its year.
   let (year, month) = if month > 2 {
      (year, month - 3)
   } else {
      (year - 1, month + 9)
   };
   let days =
      year * 365 + year / 4 - year / 100 + year / 400 + (153 * month + 2) / 5 + day - 1 - 719_468;
   Some((((days * 24 + hour) * 60 + minute) * 60 + second) * 1000)
}

#[cfg(test)]
mod tests {
   use super::*;

   const NOW: u64 = 1_000;
   const NONE: Mentioned = Mentioned {
      user:     false,
      everyone: false,
      role:     false,
   };
   const UNSET: Override = Override {
      muted_until: 0,
      level:       None,
   };

   fn rules(level: Option<u64>, overrides: &[(u64, u64, Option<u64>)]) -> Rules {
      Rules {
         level,
         default: Some(MENTIONS),
         overrides: overrides
            .iter()
            .map(|&(id, muted_until, level)| (id, Override { muted_until, level }))
            .collect(),
         ..Rules::default()
      }
   }

   #[test]
   fn the_closest_level_wins() {
      let set = rules(Some(MENTIONS), &[
         (1, 0, Some(ALL)),
         (2, 0, Some(NOTHING)),
         (3, 0, Some(3)),
      ]);
      let notifies = |channel, parent| set.notifies(channel, parent, false, UNSET, NONE, NOW);
      assert!(
         notifies(1, Some(2)),
         "the channel's own level is before its category's"
      );
      assert!(notifies(3, Some(1)), "3 takes the category's level");
      assert!(!notifies(4, None), "the server's level is mentions");
      let user = Mentioned { user: true, ..NONE };
      assert!(
         !set.notifies(2, None, false, UNSET, user, NOW),
         "nothing means mentions too"
      );
      assert!(set.notifies(4, None, false, UNSET, user, NOW));
   }

   #[test]
   fn a_server_without_a_picked_level_uses_its_default() {
      let mut set = rules(None, &[]);
      assert!(!set.notifies(1, None, false, UNSET, NONE, NOW));
      set.default = None;
      assert!(
         !set.notifies(1, None, false, UNSET, NONE, NOW),
         "unknown counts as mentions"
      );
      set.default = Some(ALL);
      assert!(set.notifies(1, None, false, UNSET, NONE, NOW));
      set.level = Some(3);
      assert!(set.notifies(1, None, false, UNSET, NONE, NOW));
      assert!(
         !set.notifies(1, None, true, UNSET, NONE, NOW),
         "a thread needs a mention"
      );
   }

   #[test]
   fn a_thread_goes_by_its_own_settings() {
      let user = Mentioned { user: true, ..NONE };
      let own = |level| {
         Override {
            level: Some(level),
            ..UNSET
         }
      };
      let set = rules(Some(MENTIONS), &[(2, 0, Some(NOTHING))]);
      assert!(set.notifies(1, Some(2), true, own(ALL), NONE, NOW));
      assert!(!set.notifies(1, Some(2), true, own(MENTIONS), NONE, NOW));
      assert!(set.notifies(1, Some(2), true, own(MENTIONS), user, NOW));
      assert!(!set.notifies(1, None, true, own(NOTHING), user, NOW));
      let muted = Override {
         muted_until: NOW + 1,
         ..own(ALL)
      };
      assert!(!set.notifies(1, None, true, muted, user, NOW));
   }

   #[test]
   fn mutes_cover_the_channel_and_its_category_until_they_end() {
      let set = rules(Some(ALL), &[(1, NOW + 1, None), (2, NOW, None)]);
      assert!(set.muted(1, None, NOW));
      assert!(set.muted(5, Some(1), NOW));
      assert!(!set.muted(2, None, NOW), "a mute that ended is over");
      assert!(!set.muted(5, Some(2), NOW));
   }

   #[test]
   fn suppressed_mentions_do_not_count() {
      let mut set = rules(Some(MENTIONS), &[]);
      let (everyone, role) = (
         Mentioned {
            everyone: true,
            ..NONE
         },
         Mentioned { role: true, ..NONE },
      );
      assert!(set.could_notify(everyone, NOW) && set.could_notify(role, NOW));
      set.suppress_everyone = true;
      set.suppress_roles = true;
      assert!(!set.could_notify(everyone, NOW) && !set.could_notify(role, NOW));
   }

   #[test]
   fn one_loud_channel_keeps_a_quiet_server_in_question() {
      assert!(!rules(Some(MENTIONS), &[(1, 0, Some(MENTIONS))]).could_notify(NONE, NOW));
      assert!(rules(Some(MENTIONS), &[(1, 0, Some(ALL))]).could_notify(NONE, NOW));
      let mut muted = rules(Some(ALL), &[]);
      muted.muted_until = u64::MAX;
      assert!(!muted.could_notify(NONE, NOW));
   }

   #[test]
   fn times_are_read() {
      assert_eq!(time("1970-01-01T00:00:00+00:00"), Some(0));
      assert_eq!(
         time("2000-02-29T12:30:15.250000+00:00"),
         Some(951_827_415_000)
      );
      assert_eq!(time("2026-01-01T00:00:00Z"), Some(1_767_225_600_000));
      assert_eq!(time("soon"), None);
      assert_eq!(time("2026-13-01T00:00:00Z"), None);
   }
}
