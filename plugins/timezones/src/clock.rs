//! Times in words, as `Intl.DateTimeFormat` writes them in English.

const DAY: i64 = 86_400_000;
const WEEKDAYS: [&str; 7] = [
   "Thursday",
   "Friday",
   "Saturday",
   "Sunday",
   "Monday",
   "Tuesday",
   "Wednesday",
];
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

/// Milliseconds since 1970 on a clock `offset` minutes east of UTC.
const fn local(ms: u64, offset: i64) -> i64 {
   ms as i64 + offset * 60_000
}

/// `9:04 AM`, or `09:04` out of 24 hours.
pub fn short(ms: u64, offset: i64, day_of_24: bool) -> String {
   let minutes = local(ms, offset).rem_euclid(DAY) / 60_000;
   let (hour, minute) = (minutes / 60, minutes % 60);
   if day_of_24 {
      return format!("{hour:02}:{minute:02}");
   }
   let half = if hour < 12 { "AM" } else { "PM" };
   format!("{}:{minute:02} {half}", (hour + 11) % 12 + 1)
}

/// `Thursday, December 25, 2025 at 9:04 AM`.
pub fn long(ms: u64, offset: i64, day_of_24: bool) -> String {
   let days = local(ms, offset).div_euclid(DAY);
   // Counted from March of year 0, so a leap day ends its year.
   let from_march = days + 719_468;
   let era = from_march.div_euclid(146_097);
   let of_era = from_march.rem_euclid(146_097);
   let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
   let of_year = of_era - (365 * year + year / 4 - year / 100);
   let month = (5 * of_year + 2) / 153;
   let day = of_year - (153 * month + 2) / 5 + 1;
   let year = era * 400 + year + i64::from(month >= 10);
   format!(
      "{}, {} {day}, {year} at {}",
      WEEKDAYS[days.rem_euclid(7) as usize],
      MONTHS[((month + 2) % 12) as usize],
      short(ms, offset, day_of_24)
   )
}
