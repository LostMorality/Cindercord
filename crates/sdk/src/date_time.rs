//! A field for a date and a time, like `<input type="datetime-local">`.
//!
//! Its parts are typed one after the other, and a month and columns of hours
//! and minutes open from it. This is what it holds and does, which the plugin
//! draws.
//!
//! Times are milliseconds on the local clock since 1970 began on it.

pub const MINUTE_MS: u64 = 60_000;
pub const DAY_MS: u64 = 1440 * MINUTE_MS;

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

/// The days of the week as the month is headed.
pub const WEEK: [&str; 7] = ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"];

/// How long a press on the field right after one outside its popup is the same
/// press.
const SAME_PRESS_MS: u64 = 300;

/// Days before 1970 since the start of March of year 0. Years are counted from
/// March, so a leap day ends its year.
const EPOCH: u64 = 719_468;

fn digits(text: &str) -> Option<u64> {
   text
      .bytes()
      .all(|byte| byte.is_ascii_digit())
      .then(|| text.parse().ok())
      .flatten()
}

/// How long month `month` of `year` is, 0 for no month.
#[must_use]
pub const fn month_length(year: u64, month: u64) -> u64 {
   let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
   match month {
      2 if leap => 29,
      2 => 28,
      4 | 6 | 9 | 11 => 30,
      1..=12 => 31,
      _ => 0,
   }
}

/// Days from the start of 1970 to a date, none for one the calendar lacks.
#[must_use]
pub fn days(year: u64, month: u64, day: u64) -> Option<u64> {
   if !(1970..=9999).contains(&year) || !(1..=month_length(year, month)).contains(&day) {
      return None;
   }
   let year = if month > 2 { year } else { year - 1 };
   let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
   (year * 365 + year / 4 - year / 100 + year / 400 + of_year).checked_sub(EPOCH)
}

/// The year, month and day `days` after the start of 1970.
#[must_use]
pub const fn date(days: u64) -> (u64, u64, u64) {
   let days = days + EPOCH;
   let (era, of_era) = (days / 146_097, days % 146_097);
   let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
   let of_year = of_era - (365 * year + year / 4 - year / 100);
   let from_march = (5 * of_year + 2) / 153;
   let day = of_year - (153 * from_march + 2) / 5 + 1;
   let month = (from_march + 2) % 12 + 1;
   let year = year + era * 400;
   (if month > 2 { year } else { year + 1 }, month, day)
}

/// Milliseconds past midnight for `13:37` or `1:37 PM`.
fn clock(time: &str) -> Option<u64> {
   let lower = time.trim().to_ascii_lowercase();
   let (clock, afternoon) = [("am", false), ("pm", true)]
      .into_iter()
      .find_map(|(half, afternoon)| {
         Some((lower.strip_suffix(half)?.trim_end(), Some(afternoon)))
      })
      .unwrap_or((lower.as_str(), None));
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
   (minute < 60).then_some((hour * 60 + minute) * MINUTE_MS)
}

/// The time in `12/24/2026, 1:37 PM` or `2026-12-24 13:37`.
#[must_use]
pub fn parse(text: &str) -> Option<u64> {
   let (day, time) = text.trim().split_once([',', ' ', 'T'])?;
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
   Some(days * DAY_MS + clock(time)?)
}

/// A part of the field, in the order they are typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
   Month,
   Day,
   Year,
   Hour,
   Minute,
   Half,
}

impl Part {
   pub const ALL: [Self; 6] = [
      Self::Month,
      Self::Day,
      Self::Year,
      Self::Hour,
      Self::Minute,
      Self::Half,
   ];

   /// What stands between this part and the next.
   #[must_use]
   pub const fn after(self) -> &'static str {
      match self {
         Self::Month | Self::Day => "/",
         Self::Year => ", ",
         Self::Hour => ":",
         Self::Minute => " ",
         Self::Half => "",
      }
   }

   fn next(self) -> Self {
      let at = Self::ALL.iter().position(|part| *part == self);
      at.and_then(|at| Self::ALL.get(at + 1)).copied().unwrap_or(self)
   }

   /// The most digits it takes and its least and highest value.
   const fn takes(self) -> (usize, u64, u64) {
      match self {
         Self::Month | Self::Hour => (2, 1, 12),
         Self::Day => (2, 1, 31),
         Self::Year => (4, 1, 9999),
         Self::Minute => (2, 0, 59),
         Self::Half => (0, 0, 1),
      }
   }
}

/// A day in the month that is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "each is its own look of a day")]
pub struct Day {
   /// Days since the start of 1970.
   pub at:     u64,
   pub day:    u64,
   /// Of the month shown rather than the ones beside it.
   pub inside: bool,
   /// Before the earliest time the field takes.
   pub past:   bool,
   pub picked: bool,
   pub today:  bool,
}

/// What a press on something of the popup or the field does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
   /// The button that opens and closes the popup.
   Open,
   /// Outside the popup.
   Outside,
   Part(Part),
   Earlier,
   Later,
   /// Days since the start of 1970.
   Day(u64),
   Hour(u64),
   Minute(u64),
   Afternoon(bool),
   Clear,
   Today,
}

#[derive(Clone, Debug, Default)]
pub struct DateTimePicker {
   /// By [`Part::ALL`], the last one 1 for PM.
   parts:  [Option<u64>; 6],
   active: Option<Part>,
   /// The digits typed into the active part so far.
   typed:  String,
   /// The text of the box that takes the keys, as of the last key.
   seen:   String,
   open:   bool,
   /// When a press outside closed the popup, which may be on its button.
   shut:   Option<u64>,
   /// The year and month shown.
   month:  (u64, u64),
   /// The first hour, minute and half of the columns.
   first:  (u64, u64, u64),
}

impl DateTimePicker {
   /// What the box that takes the keys holds while nothing is typed, so that
   /// taking it away can be told.
   pub const EMPTY: &'static str = " ";

   #[must_use]
   pub const fn is_open(&self) -> bool {
      self.open
   }

   #[must_use]
   pub const fn active(&self) -> Option<Part> {
      self.active
   }

   const fn get(&self, part: Part) -> Option<u64> {
      self.parts[part as usize]
   }

   const fn put(&mut self, part: Part, value: Option<u64>) {
      self.parts[part as usize] = value;
   }

   /// The local time in the field, none while a part is missing or the
   /// calendar lacks it.
   #[must_use]
   pub fn local(&self) -> Option<u64> {
      let date = self.date()?;
      let hour = self.get(Part::Hour)? % 12 + 12 * self.get(Part::Half)?;
      Some(date * DAY_MS + (hour * 60 + self.get(Part::Minute)?) * MINUTE_MS)
   }

   fn date(&self) -> Option<u64> {
      days(self.get(Part::Year)?, self.get(Part::Month)?, self.get(Part::Day)?)
   }

   pub fn set_local(&mut self, local: u64) {
      let (year, month, day) = date(local / DAY_MS);
      let minutes = local % DAY_MS / MINUTE_MS;
      let (hour, minute) = (minutes / 60, minutes % 60);
      self.parts = [month, day, year, (hour + 11) % 12 + 1, minute, hour / 12].map(Some);
      self.typed.clear();
   }

   /// What `part` shows, and whether that is only the hint of an empty one.
   #[must_use]
   pub fn text(&self, part: Part) -> (String, bool) {
      let hint = match part {
         Part::Month => "mm",
         Part::Day => "dd",
         Part::Year => "yyyy",
         Part::Hour | Part::Minute | Part::Half => "--",
      };
      let text = self.get(part).map(|value| {
         match part {
            Part::Half => if value == 0 { "AM" } else { "PM" }.to_owned(),
            Part::Year => format!("{value:04}"),
            _ => format!("{value:02}"),
         }
      });
      let empty = text.is_none();
      (text.unwrap_or_else(|| hint.to_owned()), empty)
   }

   /// Takes `text`, what the box that takes the keys holds now. True when that
   /// box is to hold [`Self::EMPTY`] again.
   pub fn typed(&mut self, text: &str) -> bool {
      let kept = self
         .seen
         .char_indices()
         .zip(text.chars())
         .find(|((_, old), new)| old != new)
         .map_or_else(|| self.seen.len().min(text.len()), |((at, _), _)| at);
      let new = &text[kept..];
      // More than a key at once was pasted, after what is there or over it.
      if new.len() > 1
         && let Some(local) = parse(new).or_else(|| parse(text))
      {
         self.set_local(local);
         self.active = Some(Part::Half);
         Self::EMPTY.clone_into(&mut self.seen);
         return true;
      }
      if self.active.is_none() {
         self.active = Some(Part::Month);
      }
      if kept < self.seen.len() {
         self.erase();
      }
      for letter in new.chars() {
         self.key(letter);
      }
      if text.is_empty() || text.len() > 64 {
         Self::EMPTY.clone_into(&mut self.seen);
         return true;
      }
      text.clone_into(&mut self.seen);
      false
   }

   /// Empties the part the keys go to.
   fn erase(&mut self) {
      if let Some(part) = self.active {
         self.put(part, None);
         self.typed.clear();
      }
   }

   fn key(&mut self, letter: char) {
      let Some(part) = self.active else {
         return;
      };
      if part == Part::Half {
         match letter.to_ascii_lowercase() {
            'a' => self.put(part, Some(0)),
            'p' => self.put(part, Some(1)),
            _ => {},
         }
         return;
      }
      let Some(digit) = letter.to_digit(10) else {
         if !self.typed.is_empty() && matches!(letter, '/' | '-' | '.' | ',' | ':' | ' ') {
            self.go(part.next());
         }
         return;
      };
      let (most, least, highest) = part.takes();
      self.typed.push(char::from(b'0' + u8::try_from(digit).unwrap_or(0)));
      let value = digits(&self.typed).unwrap_or(0);
      self.put(part, Some(value.clamp(least, highest)));
      // One more digit could no longer be of the same part.
      if self.typed.len() == most || value * 10 > highest {
         self.go(part.next());
      }
   }

   fn go(&mut self, part: Part) {
      self.active = Some(part);
      self.typed.clear();
   }

   /// Does what `press` does at `now`, a local time, with `clock` any clock in
   /// milliseconds.
   pub fn press(&mut self, press: Press, now: u64, clock: u64) {
      match press {
         Press::Open => {
            let same = self
               .shut
               .take()
               .is_some_and(|shut| clock.saturating_sub(shut) < SAME_PRESS_MS);
            self.open = !self.open && !same;
            if self.open {
               let (year, month, _) = date(self.date().unwrap_or(now / DAY_MS));
               self.month = (year, month);
               let mut shown = self.clone();
               if self.local().is_none() {
                  shown.set_local(now);
               }
               let first = |part| shown.get(part).unwrap_or(0);
               self.first = (first(Part::Hour), first(Part::Minute), first(Part::Half));
            }
         },
         Press::Outside => {
            if self.open {
               self.open = false;
               self.shut = Some(clock);
            }
         },
         Press::Part(part) => {
            self.go(part);
            Self::EMPTY.clone_into(&mut self.seen);
         },
         Press::Earlier if self.month > (1970, 1) => {
            let (year, month) = self.month;
            self.month = if month == 1 { (year - 1, 12) } else { (year, month - 1) };
         },
         Press::Later if self.month < (9999, 12) => {
            let (year, month) = self.month;
            self.month = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
         },
         Press::Earlier | Press::Later => {},
         Press::Day(at) => self.pick(at, now),
         Press::Today => self.pick(now / DAY_MS, now),
         Press::Hour(hour) => self.pick_time(Part::Hour, hour, now),
         Press::Minute(minute) => self.pick_time(Part::Minute, minute, now),
         Press::Afternoon(on) => self.pick_time(Part::Half, u64::from(on), now),
         Press::Clear => {
            self.parts = [None; 6];
            self.typed.clear();
         },
      }
   }

   fn pick(&mut self, at: u64, now: u64) {
      let of_day = self.local().map_or(now % DAY_MS, |local| local % DAY_MS);
      self.set_local(at * DAY_MS + of_day);
      let (year, month, _) = date(at);
      self.month = (year, month);
   }

   fn pick_time(&mut self, part: Part, value: u64, now: u64) {
      if self.local().is_none() {
         self.set_local(now);
      }
      self.put(part, Some(value));
   }

   /// The month shown, as it is headed.
   #[must_use]
   pub fn title(&self) -> String {
      let (year, month) = self.month;
      let name = usize::try_from(month)
         .ok()
         .and_then(|month| MONTHS.get(month.checked_sub(1)?))
         .unwrap_or(&"");
      format!("{name} {year}")
   }

   /// The six weeks around the month shown, at `now` and with nothing before
   /// the day of `least`, both local times.
   #[must_use]
   pub fn grid(&self, now: u64, least: u64) -> Vec<Day> {
      let (year, month) = self.month;
      let Some(first) = days(year, month, 1) else {
         return Vec::new();
      };
      // 1970 began on a Thursday.
      let from = first.saturating_sub((first + 4) % 7);
      let picked = self.date();
      (from..from + 42)
         .map(|at| {
            let (of_year, of_month, day) = date(at);
            Day {
               at,
               day,
               inside: (of_year, of_month) == (year, month),
               past: at < least / DAY_MS,
               picked: picked == Some(at),
               today: now / DAY_MS == at,
            }
         })
         .collect()
   }

   /// The column of `part`, from what it was on as the popup opened: each value
   /// with its text and whether it is picked.
   #[must_use]
   pub fn column(&self, part: Part) -> Vec<(u64, String, bool)> {
      let (first, least, count) = match part {
         Part::Hour => (self.first.0, 1, 12),
         Part::Minute => (self.first.1, 0, 60),
         Part::Half => (self.first.2, 0, 2),
         Part::Month | Part::Day | Part::Year => return Vec::new(),
      };
      let picked = self.get(part);
      (0..count)
         .map(|at| {
            let value = (first.saturating_sub(least) + at) % count + least;
            let text = match (part, value) {
               (Part::Half, 0) => "AM".to_owned(),
               (Part::Half, _) => "PM".to_owned(),
               _ => format!("{value:02}"),
            };
            (value, text, picked == Some(value))
         })
         .collect()
   }
}

#[cfg(test)]
mod tests {
   use super::{
      DAY_MS,
      DateTimePicker,
      MINUTE_MS,
      Part,
      Press,
      date,
      days,
      parse,
   };

   fn shown(picker: &DateTimePicker) -> String {
      Part::ALL
         .iter()
         .map(|part| picker.text(*part).0 + part.after())
         .collect()
   }

   /// Types `text` a key at a time, as the box that takes the keys tells it.
   fn typing(picker: &mut DateTimePicker, text: &str) {
      let mut held = DateTimePicker::EMPTY.to_owned();
      picker.press(Press::Part(Part::Month), 0, 0);
      for letter in text.chars() {
         held.push(letter);
         if picker.typed(&held) {
            DateTimePicker::EMPTY.clone_into(&mut held);
         }
      }
   }

   #[test]
   fn dates_and_days_are_the_same_both_ways() {
      for at in [0, 58, 59, 60, 365, 11_016, 11_017, 20_811, 47_540, 2_932_896] {
         let (year, month, day) = date(at);
         assert_eq!(days(year, month, day), Some(at));
      }
      assert_eq!(date(20_811), (2026, 12, 24));
      assert_eq!(days(2026, 2, 29), None);
   }

   #[test]
   fn a_whole_time_is_read() {
      let noon = parse("12/24/2026, 12:05 PM");
      assert_eq!(noon, Some(20_811 * DAY_MS + 725 * MINUTE_MS));
      assert_eq!(parse("2026-12-24 12:05"), noon);
      assert_eq!(parse("2026-12-24T12:05"), noon);
      assert_eq!(parse("02/30/2026, 1:00 PM"), None);
      assert_eq!(parse("soon"), None);
   }

   #[test]
   fn keys_go_from_part_to_part() {
      let mut picker = DateTimePicker::default();
      assert_eq!(shown(&picker), "mm/dd/yyyy, --:-- --");
      typing(&mut picker, "9");
      assert_eq!((shown(&picker).as_str(), picker.active()), ("09/dd/yyyy, --:-- --", Some(Part::Day)));
      typing(&mut picker, "1/2/2030 0:5 p");
      assert_eq!(shown(&picker), "01/02/2030, 01:05 PM");
      typing(&mut picker, "12/24/2026, 1:37 P");
      assert_eq!(shown(&picker), "12/24/2026, 01:37 PM");
      assert!(picker.typed("2030-01-02 03:04"));
      assert_eq!(shown(&picker), "01/02/2030, 03:04 AM");
      // Pasted after a key.
      picker.press(Press::Part(Part::Month), 0, 0);
      picker.typed(" 1");
      assert!(picker.typed(" 12031-01-02 03:04"));
      assert_eq!(shown(&picker), "01/02/2031, 03:04 AM");
      typing(&mut picker, "122420260137p");
      assert_eq!(shown(&picker), "12/24/2026, 01:37 PM");
      assert_eq!(picker.local(), parse("2026-12-24 13:37"));
      // Backspace on the half.
      picker.typed("");
      assert_eq!(shown(&picker), "12/24/2026, 01:37 --");
      assert_eq!(picker.local(), None);
   }

   #[test]
   fn the_popup_opens_on_now_and_picks() {
      let now = parse("2026-12-24 13:37").unwrap();
      let mut picker = DateTimePicker::default();
      picker.press(Press::Open, now, 0);
      assert_eq!(picker.title(), "December 2026");
      assert_eq!(picker.column(Part::Hour)[0], (1, "01".to_owned(), false));
      assert_eq!(picker.column(Part::Hour)[11].0, 12);
      assert_eq!(picker.column(Part::Minute)[23].0, 0);
      let grid = picker.grid(now, now);
      assert_eq!((grid[0].day, grid[0].inside), (29, false));
      assert_eq!((grid[2].day, grid[2].inside), (1, true));
      let today = grid.iter().position(|day| day.today).unwrap();
      assert!(grid[today - 1].past && !grid[today].past);
      picker.press(Press::Later, now, 0);
      assert_eq!(picker.title(), "January 2027");
      picker.press(Press::Day(grid[today + 1].at), now, 0);
      assert_eq!(shown(&picker), "12/25/2026, 01:37 PM");
      assert_eq!(picker.title(), "December 2026");
      picker.press(Press::Afternoon(false), now, 0);
      picker.press(Press::Hour(12), now, 0);
      assert_eq!(picker.local(), parse("2026-12-25 00:37"));
      picker.press(Press::Clear, now, 0);
      assert_eq!(shown(&picker), "mm/dd/yyyy, --:-- --");
   }

   #[test]
   fn the_press_that_closes_does_not_open_again() {
      let mut picker = DateTimePicker::default();
      picker.press(Press::Open, 0, 1000);
      picker.press(Press::Outside, 0, 2000);
      picker.press(Press::Open, 0, 2010);
      assert!(!picker.is_open());
      picker.press(Press::Open, 0, 4000);
      assert!(picker.is_open());
   }
}
