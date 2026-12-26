//! Message timestamps in formats a plugin sets, in a subset of `moment.js`
//! tokens, which `CustomTimestamps` users already write theirs in.

use crate::markup::{
   DAYS,
   MONTHS,
   civil,
};

/// Longest first, so `MMMM` never reads as `MM` twice.
const TOKENS: [&str; 20] = [
   "YYYY", "MMMM", "dddd", "MMM", "ddd", "YY", "MM", "DD", "HH", "hh", "mm", "ss", "M", "D", "H",
   "h", "m", "s", "A", "a",
];

#[derive(Clone, Debug, PartialEq, Eq)]
enum Piece {
   Text(String),
   Token(&'static str),
   /// How long ago it was, like `4 hours ago`.
   Relative,
}

/// How a format names [`Piece::Relative`], where it may.
const RELATIVE: &str = "{relative}";


/// A parsed format, like `[Today at] HH:mm:ss`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pattern(Vec<Piece>);

impl Pattern {
   /// Characters a format may have. Every token writes at most nine bytes and
   /// [`RELATIVE`] not many more than it takes, so what one draws stays short.
   pub const MAX: usize = 128;

   /// `format`, or why it can't be one.
   pub fn parse(format: &str) -> Result<Self, String> {
      Self::read(format, false)
   }

   /// [`Self::parse`] with `{relative}` for how long ago it was.
   pub fn parse_live(format: &str) -> Result<Self, String> {
      Self::read(format, true)
   }

   fn read(format: &str, live: bool) -> Result<Self, String> {
      if format.chars().count() > Self::MAX {
         return Err(format!(
            "a timestamp format is over {} characters",
            Self::MAX
         ));
      }
      let mut pieces = Vec::new();
      let mut text = String::new();
      let mut rest = format;
      while let Some(c) = rest.chars().next() {
         if let Some(inside) = rest.strip_prefix('[') {
            let (literal, after) = inside
               .split_once(']')
               .ok_or_else(|| format!("unclosed [ in the timestamp format {format:?}"))?;
            text.push_str(literal);
            rest = after;
         } else if let Some(after) = rest.strip_prefix(RELATIVE).filter(|_| live) {
            if !text.is_empty() {
               pieces.push(Piece::Text(std::mem::take(&mut text)));
            }
            pieces.push(Piece::Relative);
            rest = after;
         } else if let Some(token) = TOKENS.into_iter().find(|token| rest.starts_with(token)) {
            if !text.is_empty() {
               pieces.push(Piece::Text(std::mem::take(&mut text)));
            }
            pieces.push(Piece::Token(token));
            rest = &rest[token.len()..];
         } else {
            text.push(c);
            rest = &rest[c.len_utf8()..];
         }
      }
      if !text.is_empty() {
         pieces.push(Piece::Text(text));
      }
      Ok(Self(pieces))
   }

   fn is_live(&self) -> bool {
      self.0.contains(&Piece::Relative)
   }

   /// `local`, seconds since the epoch already moved to local time, read
   /// `ago` seconds after it.
   fn render(&self, local: i64, ago: i64) -> String {
      let days = local.div_euclid(86_400);
      let of_day = local.rem_euclid(86_400);
      let (year, month, day) = civil(days);
      #[expect(clippy::cast_possible_truncation, reason = "0 to 6")]
      let weekday = DAYS[days.rem_euclid(7) as usize];
      let month_name = MONTHS[month - 1];
      let (hour, minute, second) = (of_day / 3600, of_day / 60 % 60, of_day % 60);
      let hour12 = if hour % 12 == 0 { 12 } else { hour % 12 };
      let half = if hour < 12 { "AM" } else { "PM" };
      self
         .0
         .iter()
         .map(|piece| {
            match piece {
               Piece::Text(text) => text.clone(),
               Piece::Relative => relative(ago),
               Piece::Token(token) => {
                  match *token {
                     "YYYY" => year.to_string(),
                     "YY" => format!("{:02}", year.rem_euclid(100)),
                     "MMMM" => month_name.to_owned(),
                     "MMM" => month_name[..3].to_owned(),
                     "MM" => format!("{month:02}"),
                     "M" => month.to_string(),
                     "DD" => format!("{day:02}"),
                     "D" => day.to_string(),
                     "dddd" => weekday.to_owned(),
                     "ddd" => weekday[..3].to_owned(),
                     "HH" => format!("{hour:02}"),
                     "H" => hour.to_string(),
                     "hh" => format!("{hour12:02}"),
                     "h" => hour12.to_string(),
                     "mm" => format!("{minute:02}"),
                     "m" => minute.to_string(),
                     "ss" => format!("{second:02}"),
                     "s" => second.to_string(),
                     "A" => half.to_owned(),
                     _ => half.to_lowercase(),
                  }
               },
            }
         })
         .collect()
   }
}

/// `moment.js`'s `fromNow` for a time `ago` seconds back, in English and with
/// seconds counted, as `CustomTimestamps` sets it.
fn relative(ago: i64) -> String {
   const DAY: f64 = 86_400.0;
   /// A month and a year as `moment.js` counts them, in days.
   const MONTH: f64 = 146_097.0 / 4800.0;
   const YEAR: f64 = 146_097.0 / 400.0;
   #[expect(clippy::cast_precision_loss, reason = "seconds of a message's age")]
   let away = ago.unsigned_abs() as f64;
   let rounded = |unit: f64| {
      #[expect(
         clippy::cast_possible_truncation,
         clippy::cast_sign_loss,
         reason = "a positive number far below the limit"
      )]
      let count = (away / unit).round() as u64;
      count
   };
   let some = |one: &str, count: u64, many: &str| {
      if count <= 1 {
         one.to_owned()
      } else {
         format!("{count} {many}")
      }
   };
   let span = if away < 60.0 {
      format!("{} seconds", ago.unsigned_abs())
   } else if rounded(60.0) < 60 {
      some("a minute", rounded(60.0), "minutes")
   } else if rounded(3600.0) < 22 {
      some("an hour", rounded(3600.0), "hours")
   } else if rounded(DAY) < 26 {
      some("a day", rounded(DAY), "days")
   } else if rounded(DAY * MONTH) < 11 {
      some("a month", rounded(DAY * MONTH), "months")
   } else {
      some("a year", rounded(DAY * YEAR), "years")
   };
   if ago < 0 {
      format!("in {span}")
   } else {
      format!("{span} ago")
   }
}

/// The seconds until [`relative`] next reads something else.
const fn until_change(ago: i64) -> i64 {
   // One still to come, as a clock that runs behind has them, counts down.
   if ago < 60 {
      return 1;
   }
   // It turns half a unit past each whole one, and half past a day or a longer
   // unit can be on the hour.
   if ago < 3570 {
      60 - (ago + 30) % 60
   } else if ago < 77_400 {
      3600 - (ago + 1800) % 3600
   } else {
      1800 - ago % 1800
   }
}

/// How a plugin writes message timestamps. `None` keeps Discord's own text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Timestamps {
   /// The header over a message sent today.
   pub same_day:  Option<Pattern>,
   pub last_day:  Option<Pattern>,
   /// Two to six days ago, read like `older` without one.
   pub last_week: Option<Pattern>,
   /// Any other day, later ones included.
   pub older:     Option<Pattern>,
   /// The full date on hovering the time.
   pub tooltip:   Option<Pattern>,
}

impl Timestamps {
   /// The header of a message sent at `secs`, read on `now`'s local day.
   /// `offset` gives seconds east of UTC at a moment, so daylight saving time
   /// counts on both days.
   #[must_use]
   pub fn header(&self, secs: i64, now: i64, offset: impl Fn(i64) -> i64) -> Option<String> {
      let local = secs.saturating_add(offset(secs));
      let today = now.saturating_add(offset(now)).div_euclid(86_400);
      let pattern = match today - local.div_euclid(86_400) {
         0 => &self.same_day,
         1 => &self.last_day,
         2..=6 if self.last_week.is_some() => &self.last_week,
         _ => &self.older,
      };
      Some(pattern.as_ref()?.render(local, now.saturating_sub(secs)))
   }

   #[must_use]
   pub fn tooltip(&self, secs: i64, now: i64, offset: impl Fn(i64) -> i64) -> Option<String> {
      Some(self.tooltip.as_ref()?.render(
         secs.saturating_add(offset(secs)),
         now.saturating_sub(secs),
      ))
   }

   /// The seconds from `now` until the text of a message sent at `secs` may
   /// read something else, midnight included.
   #[must_use]
   pub fn changes_in(&self, secs: i64, now: i64, offset: impl Fn(i64) -> i64) -> i64 {
      let midnight = 86_400 - now.saturating_add(offset(now)).rem_euclid(86_400);
      let live = [
         &self.same_day,
         &self.last_day,
         &self.last_week,
         &self.older,
         &self.tooltip,
      ]
      .into_iter()
      .flatten()
      .any(Pattern::is_live);
      if live {
         midnight.min(until_change(now.saturating_sub(secs)))
      } else {
         midnight
      }
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   /// 2025-12-06 05:46:40 UTC, a Saturday.
   const AT: i64 = 1_765_000_000;

   fn render(format: &str, secs: i64) -> String {
      Pattern::parse(format).unwrap().render(secs, 0)
   }

   #[test]
   fn ages_read_like_the_originals() {
      for (ago, shown) in [
         (0, "0 seconds ago"),
         (59, "59 seconds ago"),
         (60, "a minute ago"),
         (90, "2 minutes ago"),
         (-300, "in 5 minutes"),
         (3570, "an hour ago"),
         (4 * 3600, "4 hours ago"),
         (22 * 3600, "a day ago"),
         (25 * 86_400, "25 days ago"),
         (30 * 86_400, "a month ago"),
         (320 * 86_400, "a year ago"),
         (800 * 86_400, "2 years ago"),
      ] {
         assert_eq!(relative(ago), shown);
      }
   }

   #[test]
   fn an_age_is_written_again_when_it_changes() {
      for ago in (-9000..20 * 86_400).step_by(7) {
         let same = until_change(ago);
         assert!(same > 0);
         assert_eq!(relative(ago), relative(ago + same - 1), "from {ago}");
      }
      assert_eq!(until_change(60), 30);
      assert_eq!(until_change(3570), 1830);
   }

   #[test]
   fn only_live_formats_know_the_age() {
      assert_eq!(render("{relative}", AT), "{relamtive}");
      let live = Pattern::parse_live("HH:mm, {relative}").unwrap();
      assert_eq!(live.render(AT, 120), "05:46, 2 minutes ago");
      let plain = Timestamps {
         same_day: Some(Pattern::parse("HH").unwrap()),
         ..Timestamps::default()
      };
      assert_eq!(plain.changes_in(AT, AT, |_| 0), 86_400 - 20_800);
      let live = Timestamps {
         tooltip: Some(live),
         ..plain
      };
      assert_eq!(live.changes_in(AT, AT, |_| 0), 1);
   }

   #[test]
   fn tokens_write_the_date_and_time() {
      assert_eq!(
         render("dddd, MMMM D, YYYY h:mm:ss A", AT),
         "Saturday, December 6, 2025 5:46:40 AM"
      );
      assert_eq!(
         render("ddd DD.MM.YY HH:mm:ss a", AT),
         "Sat 06.12.25 05:46:40 am"
      );
      assert_eq!(
         render("MMM M H m s hh", AT + 12 * 3600),
         "Dec 12 17 46 40 05"
      );
      assert_eq!(render("h A", AT - 5 * 3600 - 2800), "12 AM");
   }

   #[test]
   fn brackets_and_other_characters_stay_as_written() {
      assert_eq!(render("[Today at] HH:mm", AT), "Today at 05:46");
      assert_eq!(render("[]x · ü", AT), "x · ü");
      assert!(Pattern::parse("[Today at HH:mm").is_err());
      assert!(Pattern::parse(&"Y".repeat(Pattern::MAX + 1)).is_err());
   }

   #[test]
   fn the_header_follows_the_local_day() {
      let times = Timestamps {
         same_day:  Some(Pattern::parse("[today] HH:mm:ss").unwrap()),
         last_day:  Some(Pattern::parse("[yesterday]").unwrap()),
         last_week: None,
         older:     None,
         tooltip:   Some(Pattern::parse("YYYY").unwrap()),
      };
      let utc = |_| 0;
      assert_eq!(
         times.header(AT, AT + 60, utc).as_deref(),
         Some("today 05:46:40")
      );
      assert_eq!(
         times.header(AT, AT + 86_400, utc).as_deref(),
         Some("yesterday")
      );
      assert_eq!(times.header(AT, AT + 3 * 86_400, utc), None);
      let week = Timestamps {
         last_week: Some(Pattern::parse("dddd").unwrap()),
         ..times.clone()
      };
      for (days, shown) in [(1, "yesterday"), (2, "Saturday"), (6, "Saturday")] {
         assert_eq!(
            week.header(AT, AT + days * 86_400, utc).as_deref(),
            Some(shown)
         );
      }
      assert_eq!(week.header(AT, AT + 7 * 86_400, utc), None);
      // Six hours west, 05:46 UTC is still the day before, until 06:00.
      let west = |_| -6 * 3600;
      assert_eq!(
         times.header(AT, AT + 60, west).as_deref(),
         Some("today 23:46:40")
      );
      assert_eq!(
         times.header(AT, AT + 3600, west).as_deref(),
         Some("yesterday")
      );
      assert_eq!(times.tooltip(AT, AT, utc).as_deref(), Some("2025"));
   }
}
