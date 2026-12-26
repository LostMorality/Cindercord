//! Reads the time typed in the dialog and says how long is left.

use crate::sunbird::plugin::host::local_offset;

const MINUTE: u64 = 60_000;
const DAY: u64 = 1440 * MINUTE;

fn digits(text: &str) -> Option<u64> {
   text
      .bytes()
      .all(|byte| byte.is_ascii_digit())
      .then(|| text.parse().ok())
      .flatten()
}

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

/// Milliseconds past midnight for `13:37` or `1:37 PM`.
fn clock(time: &str) -> Option<u64> {
   let lower = time.trim().to_ascii_lowercase();
   let (clock, afternoon) = if let Some(clock) = lower.strip_suffix("am") {
      (clock.trim_end(), Some(false))
   } else if let Some(clock) = lower.strip_suffix("pm") {
      (clock.trim_end(), Some(true))
   } else {
      (lower.as_str(), None)
   };
   let (hour, minute) = clock.split_once(':')?;
   if !(1..=2).contains(&hour.len()) || minute.len() != 2 {
      return None;
   }
   let (hour, minute) = (digits(hour)?, digits(minute)?);
   let hour = match afternoon {
      Some(afternoon) if (1..=12).contains(&hour) => hour % 12 + if afternoon { 12 } else { 0 },
      None if hour < 24 => hour,
      _ => return None,
   };
   (minute < 60).then_some((hour * 60 + minute) * MINUTE)
}

/// Days from the epoch to a date, none for one the calendar lacks.
fn days(year: u64, month: u64, day: u64) -> Option<u64> {
   let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
   let length = match month {
      2 if leap => 29,
      2 => 28,
      4 | 6 | 9 | 11 => 30,
      1..=12 => 31,
      _ => return None,
   };
   if !(1970..=9999).contains(&year) || !(1..=length).contains(&day) {
      return None;
   }
   // Counted from March, so a leap day ends its year.
   let year = if month > 2 { year } else { year - 1 };
   let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
   (year * 365 + year / 4 - year / 100 + year / 400 + of_year).checked_sub(719_468)
}

/// The moment the local clock shows `local`, by the offset at that time so
/// that a daylight saving change is counted.
fn utc(local: u64) -> Option<u64> {
   let guess = local.checked_add_signed(-i64::from(local_offset(local)?) * 1000)?;
   local.checked_add_signed(-i64::from(local_offset(guess)?) * 1000)
}

/// The moment in `12/24/2026, 1:37 PM` or `2026-12-24 13:37`.
pub fn moment(text: &str) -> Option<u64> {
   let (day, time) = text
      .trim()
      .split_once(|letter: char| matches!(letter, ',' | ' ' | 'T'))?;
   let parts = |by| {
      let mut parts = day.split(by).map(digits);
      let found = (parts.next()??, parts.next()??, parts.next()??);
      parts.next().is_none().then_some(found)
   };
   let days = if let Some((year, month, day)) = parts('-') {
      days(year, month, day)
   } else {
      let (month, day, year) = parts('/')?;
      days(year, month, day)
   }?;
   utc(days * DAY + clock(time)?)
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
