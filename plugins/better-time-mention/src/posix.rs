//! POSIX TZ strings like `CET-1CEST,M3.5.0,M10.5.0/3`, which carry a zone's
//! current offsets and daylight saving rule. Enough for times within a year or
//! so of now, which is all a mention offered from a typed time of day needs.

const DAY_SECS: i64 = 86_400;

/// The day a daylight saving change falls on in a year.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Day {
   /// `Jn`: day 1 to 365, never counting February 29.
   Julian(i64),
   /// `n`: day 0 to 365, counting February 29.
   Ordinal(i64),
   /// `Mm.w.d`: weekday `d` (0 is Sunday) of week `w` (5 is the last) of month
   /// `m`.
   Month {
      month:   i64,
      week:    i64,
      weekday: i64,
   },
}

/// A change, at `secs` past local midnight of `day`, in the time in force
/// before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Change {
   day:  Day,
   secs: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Dst {
   /// Seconds east of UTC.
   offset: i64,
   start:  Change,
   end:    Change,
}

/// A zone's rule: its standard offset and, if it keeps one, its daylight saving
/// time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rule {
   /// Seconds east of UTC.
   std: i64,
   dst: Option<Dst>,
}

/// Days since 1970-01-01 of a proleptic Gregorian date.
pub fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
   let year = if month <= 2 { year - 1 } else { year };
   let era = year.div_euclid(400);
   let yoe = year - era * 400;
   let mp = (month + 9) % 12;
   let doy = (153 * mp + 2) / 5 + day - 1;
   let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
   era * 146_097 + doe - 719_468
}

/// The year a count of days since 1970-01-01 falls in.
fn year_of(days: i64) -> i64 {
   let (year, ..) = crate::civil_from_days(days);
   year
}

fn is_leap(year: i64) -> bool {
   year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

fn month_days(year: i64, month: i64) -> i64 {
   match month {
      2 if is_leap(year) => 29,
      2 => 28,
      4 | 6 | 9 | 11 => 30,
      _ => 31,
   }
}

impl Day {
   /// Days since 1970-01-01 of this day in `year`.
   fn in_year(self, year: i64) -> i64 {
      let january_first = days_from_civil(year, 1, 1);
      match self {
         Self::Julian(day) => {
            let after_february = is_leap(year) && day >= 60;
            january_first + day - 1 + i64::from(after_february)
         },
         Self::Ordinal(day) => january_first + day,
         Self::Month {
            month,
            week,
            weekday,
         } => {
            let first = days_from_civil(year, month, 1);
            // 1970-01-01 was a Thursday.
            let first_weekday = (first + 4).rem_euclid(7);
            let mut day = 1 + (weekday - first_weekday).rem_euclid(7) + (week - 1) * 7;
            while day > month_days(year, month) {
               day -= 7;
            }
            first + day - 1
         },
      }
   }
}

impl Rule {
   /// Seconds east of UTC at `secs` since the epoch.
   pub fn offset(&self, secs: i64) -> i64 {
      let Some(dst) = self.dst else {
         return self.std;
      };
      let year = year_of((secs + self.std).div_euclid(DAY_SECS));
      let start = dst.start.day.in_year(year) * DAY_SECS + dst.start.secs - self.std;
      let end = dst.end.day.in_year(year) * DAY_SECS + dst.end.secs - dst.offset;
      let in_dst = if start < end {
         (start..end).contains(&secs)
      } else {
         !(end..start).contains(&secs)
      };
      if in_dst { dst.offset } else { self.std }
   }
}

/// Reads POSIX TZ strings, failing on anything malformed.
struct Reader<'a> {
   rest: &'a str,
}

impl Reader<'_> {
   fn eat(&mut self, byte: u8) -> bool {
      let ate = self.rest.as_bytes().first() == Some(&byte);
      if ate {
         self.rest = &self.rest[1..];
      }
      ate
   }

   fn number(&mut self) -> Option<i64> {
      let digits = self.rest.bytes().take_while(u8::is_ascii_digit).count();
      if digits == 0 {
         return None;
      }
      let (number, rest) = self.rest.split_at(digits);
      self.rest = rest;
      number.parse().ok()
   }

   /// `<+0330>` or a run of letters like `CEST`.
   fn name(&mut self) -> Option<()> {
      if self.eat(b'<') {
         let close = self.rest.find('>')?;
         self.rest = &self.rest[close + 1..];
         return Some(());
      }
      let letters = self
         .rest
         .bytes()
         .take_while(u8::is_ascii_alphabetic)
         .count();
      if letters < 3 {
         return None;
      }
      self.rest = &self.rest[letters..];
      Some(())
   }

   /// `[+-]hh[:mm[:ss]]`, in seconds.
   fn clock(&mut self) -> Option<i64> {
      let sign = if self.eat(b'-') {
         -1
      } else {
         self.eat(b'+');
         1
      };
      let mut secs = self.number()? * 3600;
      if self.eat(b':') {
         secs += self.number()? * 60;
         if self.eat(b':') {
            secs += self.number()?;
         }
      }
      Some(sign * secs)
   }

   fn change(&mut self) -> Option<Change> {
      let day = if self.eat(b'M') {
         let month = self.number()?;
         self.eat(b'.').then_some(())?;
         let week = self.number()?;
         self.eat(b'.').then_some(())?;
         let weekday = self.number()?;
         ((1..=12).contains(&month) && (1..=5).contains(&week) && (0..=6).contains(&weekday))
            .then_some(Day::Month {
               month,
               week,
               weekday,
            })?
      } else if self.eat(b'J') {
         let day = self.number()?;
         (1..=365).contains(&day).then_some(Day::Julian(day))?
      } else {
         let day = self.number()?;
         (0..=365).contains(&day).then_some(Day::Ordinal(day))?
      };
      let secs = if self.eat(b'/') {
         self.clock()?
      } else {
         2 * 3600
      };
      Some(Change { day, secs })
   }
}

/// Reads a rule like `EST5EDT,M3.2.0,M11.1.0` or `<+0545>-5:45`.
pub fn parse(text: &str) -> Option<Rule> {
   let mut reader = Reader { rest: text };
   reader.name()?;
   // POSIX offsets count west of UTC.
   let std = -reader.clock()?;
   if reader.rest.is_empty() {
      return Some(Rule { std, dst: None });
   }
   reader.name()?;
   let offset = if reader.rest.starts_with(',') {
      std + 3600
   } else {
      -reader.clock()?
   };
   reader.eat(b',').then_some(())?;
   let start = reader.change()?;
   reader.eat(b',').then_some(())?;
   let end = reader.change()?;
   reader.rest.is_empty().then_some(Rule {
      std,
      dst: Some(Dst { offset, start, end }),
   })
}

/// The rule of IANA zone `name`, like `Europe/Berlin` or
/// `America/Argentina/Buenos_Aires`, in any case.
pub fn zone(name: &str) -> Option<Rule> {
   let name = name.to_ascii_lowercase();
   let at = crate::zones::ZONES
      .binary_search_by(|(probe, _)| (*probe).cmp(name.as_str()))
      .ok()?;
   parse(crate::zones::ZONES[at].1)
}

#[cfg(test)]
mod tests {
   use super::*;

   fn utc(year: i64, month: i64, day: i64, hour: i64, minute: i64) -> i64 {
      days_from_civil(year, month, day) * DAY_SECS + hour * 3600 + minute * 60
   }

   #[test]
   fn days_round_trip() {
      assert_eq!(days_from_civil(1970, 1, 1), 0);
      assert_eq!(days_from_civil(2000, 3, 1), 11_017);
      for days in [-800_000, -1, 0, 59, 11_016, 20_000, 2_000_000] {
         let (year, month, day) = crate::civil_from_days(days);
         let month = i64::try_from(month).unwrap();
         assert_eq!(days_from_civil(year, month, day), days);
      }
   }

   #[test]
   fn every_zone_parses() {
      let mut last = "";
      for (name, rule) in crate::zones::ZONES {
         assert!(*name > last, "{name} out of order");
         last = name;
         assert!(parse(rule).is_some(), "{name}: {rule}");
      }
   }

   #[test]
   fn berlin_switches_on_the_last_sundays() {
      let berlin = zone("Europe/Berlin").unwrap();
      // 2026-03-29 01:00 UTC is 03:00 CEST; a minute earlier is 01:59 CET.
      assert_eq!(berlin.offset(utc(2026, 3, 29, 0, 59)), 3600);
      assert_eq!(berlin.offset(utc(2026, 3, 29, 1, 0)), 7200);
      assert_eq!(berlin.offset(utc(2026, 10, 25, 0, 59)), 7200);
      assert_eq!(berlin.offset(utc(2026, 10, 25, 1, 0)), 3600);
   }

   #[test]
   fn southern_and_odd_zones() {
      let sydney = zone("australia/sydney").unwrap();
      assert_eq!(sydney.offset(utc(2026, 1, 15, 0, 0)), 11 * 3600);
      assert_eq!(sydney.offset(utc(2026, 7, 15, 0, 0)), 10 * 3600);
      let kathmandu = zone("Asia/Kathmandu").unwrap();
      assert_eq!(kathmandu.offset(utc(2026, 7, 15, 0, 0)), 5 * 3600 + 45 * 60);
      // Dublin keeps "winter time" as its daylight saving time, a negative one.
      let dublin = zone("Europe/Dublin").unwrap();
      assert_eq!(dublin.offset(utc(2026, 1, 15, 0, 0)), 0);
      assert_eq!(dublin.offset(utc(2026, 7, 15, 0, 0)), 3600);
      let new_york = zone("US/Eastern").unwrap();
      assert_eq!(new_york.offset(utc(2026, 3, 8, 6, 59)), -5 * 3600);
      assert_eq!(new_york.offset(utc(2026, 3, 8, 7, 0)), -4 * 3600);
      assert_eq!(zone("Etc/GMT+5").unwrap().offset(0), -5 * 3600);
      assert!(zone("Europe/Nowhere").is_none());
   }
}
