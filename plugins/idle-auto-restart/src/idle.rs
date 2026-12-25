//! When the last input was, from what Discord's presence updates say, and
//! when that is long enough ago.

/// Discord goes idle after this long without input.
const DISCORD_IDLE_MS: u64 = 10 * 60_000;
/// Anything earlier is no time in milliseconds since the Unix epoch.
const EARLIEST_MS: u64 = 1_420_070_400_000;

/// The last input before a presence update at `now` that went idle, saying it
/// has been since `since`. Input counts from `started` at the earliest.
pub fn last_input(since: Option<u64>, now: u64, started: u64) -> u64 {
   let since = since
      .filter(|since| (EARLIEST_MS..=now).contains(since))
      .unwrap_or(now);
   // A time this recent is when Discord went idle, not when input stopped.
   let last = if now - since < DISCORD_IDLE_MS - 60_000 {
      since.saturating_sub(DISCORD_IDLE_MS)
   } else {
      since
   };
   last.max(started)
}

/// How long until `minutes` have passed since `last`, zero once they have.
#[expect(
   clippy::cast_possible_truncation,
   clippy::cast_sign_loss,
   reason = "the setting is between 5 and 120 minutes"
)]
pub fn left(last: u64, minutes: f64, now: u64) -> u64 {
   (last + (minutes * 60_000.0) as u64).saturating_sub(now)
}

#[cfg(test)]
mod tests {
   use super::{
      last_input,
      left,
   };

   const NOW: u64 = 1_800_000_000_000;
   const MINUTE: u64 = 60_000;

   #[test]
   fn takes_a_time_long_ago_as_the_last_input() {
      assert_eq!(last_input(Some(NOW - 10 * MINUTE), NOW, 0), NOW - 10 * MINUTE);
      assert_eq!(last_input(Some(NOW - 45 * MINUTE), NOW, 0), NOW - 45 * MINUTE);
   }

   #[test]
   fn takes_a_recent_or_missing_time_as_going_idle() {
      for since in [Some(NOW), None, Some(1000), Some(NOW + MINUTE)] {
         assert_eq!(last_input(since, NOW, 0), NOW - 10 * MINUTE, "{since:?}");
      }
   }

   #[test]
   fn never_counts_from_before_the_start() {
      let started = NOW - MINUTE;
      assert_eq!(last_input(Some(NOW - 45 * MINUTE), NOW, started), started);
      assert_eq!(left(started, 30.0, NOW), 29 * MINUTE);
   }

   #[test]
   fn runs_out_once_the_minutes_passed() {
      assert_eq!(left(NOW - 10 * MINUTE, 30.0, NOW), 20 * MINUTE);
      assert_eq!(left(NOW - 10 * MINUTE, 10.5, NOW), MINUTE / 2);
      assert_eq!(left(NOW - 30 * MINUTE, 30.0, NOW), 0);
      assert_eq!(left(NOW - 90 * MINUTE, 30.0, NOW), 0);
   }
}
