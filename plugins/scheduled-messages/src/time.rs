//! Reads the time typed in the dialog and says how long is left.

use crate::sunbird::plugin::host::{
   local_offset,
   now,
};

const MINUTE: u64 = 60_000;

/// The whole number `text` starts with, at least 1.
pub fn delay(text: &str) -> Option<u64> {
   let text = text.trim_start();
   let end = text
      .find(|letter: char| !letter.is_ascii_digit())
      .unwrap_or(text.len());
   text[..end]
      .parse::<u64>()
      .ok()
      .filter(|minutes| *minutes >= 1)?
      .checked_mul(MINUTE)
}

/// The moment the local clock shows `local`, by the offset at that time so
/// that a daylight saving change is counted.
pub fn utc(local: u64) -> Option<u64> {
   let guess = local.checked_add_signed(-i64::from(local_offset(local)?) * 1000)?;
   local.checked_add_signed(-i64::from(local_offset(guess)?) * 1000)
}

/// What the local clock shows now.
pub fn local_now() -> u64 {
   let now = now();
   let offset = local_offset(now).unwrap_or(0);
   now.saturating_add_signed(i64::from(offset) * 1000)
}

/// How long is left until `at`, empty once it has passed.
pub fn left(at: u64, now: u64) -> String {
   let Some(left) = at.checked_sub(now).filter(|left| *left > 0) else {
      return String::new();
   };
   let minutes = left / MINUTE;
   let hours = minutes / 60;
   let days = hours / 24;
   if days > 0 {
      format!(" ({days}d {}h remaining)", hours % 24)
   } else if hours > 0 {
      format!(" ({hours}h {}m remaining)", minutes % 60)
   } else {
      format!(" ({minutes}m remaining)")
   }
}

/// `at` as Discord writes it in the user's language, date and time.
pub fn stamp(at: u64) -> String {
   format!("<t:{}:S>", at / 1000)
}
