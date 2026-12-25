//! What a timestamp says in each of Discord's formats, on the local clock.

use crate::sunbird::plugin::host::{
   local_offset,
   now,
};

const DAY: u64 = 86_400;
const MONTHS: [&str; 12] = [
   "January",
   "February",
   "March",
   "April",
   "May",
   "June",
   "July",
   "August",
   "September",
   "October",
   "November",
   "December",
];
const WEEKDAYS: [&str; 7] = [
   "Thursday",
   "Friday",
   "Saturday",
   "Sunday",
   "Monday",
   "Tuesday",
   "Wednesday",
];
/// The letters a line of a format's button has room for.
const LINE: usize = 20;

/// The year, month and day `days` after the epoch.
const fn civil(days: u64) -> (u64, u64, u64) {
   // Counted from March, so a leap day ends its year.
   let days = days + 719_468;
   let era = days / 146_097;
   let of_era = days % 146_097;
   let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
   let of_year = of_era - (365 * year + year / 4 - year / 100);
   let shifted = (5 * of_year + 2) / 153;
   let month = if shifted < 10 {
      shifted + 3
   } else {
      shifted - 9
   };
   let year = year + era * 400 + if month <= 2 { 1 } else { 0 };
   (year, month, of_year - (153 * shifted + 2) / 5 + 1)
}

/// How long ago or away `seconds` is, in the words Discord uses.
fn relative(seconds: u64) -> String {
   let now = now() / 1000;
   let away = now.abs_diff(seconds);
   let rounded = |unit: u64| (away + unit / 2) / unit;
   let some = |count: u64, unit: &str| {
      if count <= 1 {
         format!("{} {unit}", if unit == "hour" { "an" } else { "a" })
      } else {
         format!("{count} {unit}s")
      }
   };
   let span = if away < 45 {
      "a few seconds".to_owned()
   } else if rounded(60) < 45 {
      some(rounded(60), "minute")
   } else if rounded(3600) < 22 {
      some(rounded(3600), "hour")
   } else if rounded(DAY) < 26 {
      some(rounded(DAY), "day")
   } else if rounded(DAY) < 320 {
      some(rounded(DAY * 146_097 / 4800), "month")
   } else {
      some(rounded(DAY * 146_097 / 400), "year")
   };
   if seconds > now {
      format!("in {span}")
   } else {
      format!("{span} ago")
   }
}

/// `seconds` since the epoch as the format `letter` shows them.
pub fn shown(seconds: u64, letter: char) -> String {
   if letter == 'R' {
      return relative(seconds);
   }
   let local = local_offset(seconds * 1000)
      .and_then(|offset| seconds.checked_add_signed(offset.into()))
      .unwrap_or(seconds);
   let (days, clock) = (local / DAY, local % DAY);
   let (year, month, day) = civil(days);
   let (hour, minute, second) = (clock / 3600, clock / 60 % 60, clock % 60);
   let half = if hour < 12 { "AM" } else { "PM" };
   let hour = (hour + 11) % 12 + 1;
   let named = |names: &[&'static str], at: u64| {
      usize::try_from(at)
         .ok()
         .and_then(|at| names.get(at).copied())
         .unwrap_or_default()
   };
   let time = format!("{hour}:{minute:02} {half}");
   let exact = format!("{hour}:{minute:02}:{second:02} {half}");
   let short = format!("{month}/{day}/{year}");
   let long = format!("{} {day}, {year}", named(&MONTHS, month - 1));
   match letter {
      't' => time,
      'T' => exact,
      'd' => short,
      's' => format!("{short}, {time}"),
      'S' => format!("{short}, {exact}"),
      'D' => long,
      'F' => format!("{}, {long} at {time}", named(&WEEKDAYS, days % 7)),
      _ => format!("{long} at {time}"),
   }
}

/// `text` in the lines a format's button wraps it to.
pub fn lines(text: &str) -> Vec<String> {
   let mut lines: Vec<String> = Vec::new();
   for word in text.split(' ') {
      match lines.last_mut() {
         Some(line) if line.len() + 1 + word.len() <= LINE => {
            line.push(' ');
            line.push_str(word);
         },
         _ => lines.push(word.to_owned()),
      }
   }
   lines
}
