mod posix;
mod zones;

use std::cell::RefCell;

use sunbird::plugin::{
   commands::{
      Argument,
      Command,
      DeclareError,
      Outcome,
      Parameter,
      ParameterKind,
      Suggestion,
      Value as CommandValue,
      declare,
   },
   host::{
      defer,
      local_offset,
      now,
   },
   json::Value,
   stores::{
      Cell,
      sql,
   },
   surfaces::{
      Listener,
      listen,
   },
   types::Place,
   ui::insert_composer,
};
use sunbird_sdk::{
   ComposerKind,
   Surface,
};

const DAY_MS: i64 = 86_400_000;
/// The furthest a JavaScript date reaches, which Discord's timestamps share.
const MAX_MS: f64 = 8.64e15;
const QUERY: &str = "query";
/// Names tried in order, in case another plugin holds the first.
const NAMES: [&str; 2] = ["time", "timestamp"];
/// Discord's longest choice name and value.
const MAX_LABEL: usize = 100;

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
   "Sunday",
   "Monday",
   "Tuesday",
   "Wednesday",
   "Thursday",
   "Friday",
   "Saturday",
];

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Time,
   /// Discord's own `@time` list, asking for rows.
   Mention,
}

thread_local! {
   static COMMAND: RefCell<Option<Command>> = const { RefCell::new(None) };
   static MENTIONS: RefCell<Option<Listener>> = const { RefCell::new(None) };
   /// Whether Discord's language writes the month first in a short date, as
   /// American English does, and when that was last read.
   static MONTH_FIRST: RefCell<Option<(bool, u64)>> = const { RefCell::new(None) };
}

/// How long the language read from Discord's settings is trusted.
const LOCALE_TTL_MS: u64 = 60_000;

/// Reads a protobuf varint at the start of `bytes`, and its length.
fn varint(bytes: &[u8]) -> Option<(u64, usize)> {
   let mut value = 0u64;
   for (index, byte) in bytes.iter().enumerate().take(10) {
      value |= u64::from(byte & 0x7f) << (7 * index);
      if byte & 0x80 == 0 {
         return Some((value, index + 1));
      }
   }
   None
}

/// The bytes of the first length-delimited field `number` in protobuf
/// message `bytes`.
fn proto_field(mut bytes: &[u8], number: u64) -> Option<&[u8]> {
   while !bytes.is_empty() {
      let (key, used) = varint(bytes)?;
      bytes = &bytes[used..];
      let size = match key & 7 {
         0 => varint(bytes)?.1,
         1 => 8,
         5 => 4,
         2 => {
            let (len, used) = varint(bytes)?;
            let len = usize::try_from(len).ok()?;
            let body = bytes.get(used..used.checked_add(len)?)?;
            if key >> 3 == number {
               return Some(body);
            }
            used + len
         },
         _ => return None,
      };
      bytes = bytes.get(size..)?;
   }
   None
}

/// Discord's language from its preloaded settings proto:
/// `localization` (12) holds `locale` (1), a string value (1).
fn proto_locale(settings: &[u8]) -> Option<String> {
   let localization = proto_field(settings, 12)?;
   let locale = proto_field(localization, 1)?;
   let text = proto_field(locale, 1)?;
   String::from_utf8(text.to_vec()).ok().filter(|text| !text.is_empty())
}

/// Whether `locale` writes a short date month first, like Discord's `en-US`.
fn month_first(locale: &str) -> bool {
   locale.eq_ignore_ascii_case("en-US")
}

/// Reads Discord's language again once [`LOCALE_TTL_MS`] has passed.
async fn refresh_locale() {
   let fresh = MONTH_FIRST.with_borrow(|cached| {
      cached.is_some_and(|(_, at)| now().saturating_sub(at) < LOCALE_TTL_MS)
   });
   if fresh {
      return;
   }
   let rows = sql(
      "SELECT v FROM user_settings_proto WHERE k = 'settings.preloaded' LIMIT 1".to_owned(),
      Vec::new(),
   )
   .await;
   let locale = rows.ok().and_then(|rows| {
      match rows.rows.first()?.first()? {
         Cell::Blob(bytes) => proto_locale(bytes),
         _ => None,
      }
   });
   // Without a readable setting, keep the last answer, or day first.
   let first = locale.as_deref().map(month_first).or_else(|| {
      MONTH_FIRST.with_borrow(|cached| cached.map(|(first, _)| first))
   });
   MONTH_FIRST.set(Some((first.unwrap_or(false), now())));
}

/// One timestamp mention offered for a query.
struct Row {
   /// Seconds since the epoch.
   at:     i64,
   format: char,
   note:   Option<&'static str>,
}

impl Row {
   fn mention(&self) -> String {
      format!("<t:{}:{}>", self.at, self.format)
   }
}

#[derive(Clone, Copy)]
enum Zone {
   /// Minutes east of UTC.
   Fixed(i64),
   /// An IANA zone like `Europe/Berlin`.
   Named(posix::Rule),
   /// The device's own time zone.
   Local,
}

/// Seconds east of UTC on this device at `ms`.
fn device_offset(ms: i64) -> i64 {
   u64::try_from(ms)
      .ok()
      .and_then(local_offset)
      .map_or(0, i64::from)
}

impl Zone {
   /// Minutes east of UTC at `ms`.
   fn minutes(self, ms: i64) -> i64 {
      match self {
         Self::Fixed(minutes) => minutes,
         Self::Named(rule) => rule.offset(ms.div_euclid(1000)) / 60,
         Self::Local => device_offset(ms) / 60,
      }
   }
}

fn now_ms() -> i64 {
   i64::try_from(now()).unwrap_or(i64::MAX)
}

/// Proleptic Gregorian date of a count of days since 1970-01-01.
fn civil_from_days(days: i64) -> (i64, usize, i64) {
   let z = days + 719_468;
   let era = z.div_euclid(146_097);
   let doe = z - era * 146_097;
   let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
   let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
   let mp = (5 * doy + 2) / 153;
   let day = doy - (153 * mp + 2) / 5 + 1;
   let month = if mp < 10 { mp + 3 } else { mp - 9 };
   let year = yoe + era * 400 + i64::from(month <= 2);
   (year, usize::try_from(month).unwrap_or(1), day)
}

/// The device's calendar day of `ms`, as days since 1970-01-01.
fn local_day(ms: i64) -> i64 {
   (ms + device_offset(ms) * 1000).div_euclid(DAY_MS)
}

fn day_label(ms: i64) -> Option<&'static str> {
   match local_day(ms) - local_day(now_ms()) {
      0 => Some("Today"),
      1 => Some("Tomorrow"),
      -1 => Some("Yesterday"),
      _ => None,
   }
}

fn relative(at: i64) -> String {
   let diff = at - now_ms() / 1000;
   let span = diff.unsigned_abs();
   let (amount, unit) = match span {
      0..60 => (span, "second"),
      60..3600 => (span / 60, "minute"),
      3600..86_400 => (span / 3600, "hour"),
      86_400..2_592_000 => (span / 86_400, "day"),
      2_592_000..31_536_000 => (span / 2_592_000, "month"),
      _ => (span / 31_536_000, "year"),
   };
   let plural = if amount == 1 { "" } else { "s" };
   if diff >= 0 {
      format!("in {amount} {unit}{plural}")
   } else {
      format!("{amount} {unit}{plural} ago")
   }
}

/// What Discord shows for `row`, in this device's time zone and English.
fn preview(row: &Row) -> String {
   if row.format == 'R' {
      return relative(row.at);
   }
   let ms = row.at * 1000;
   let local = ms + device_offset(ms) * 1000;
   let days = local.div_euclid(DAY_MS);
   let seconds = local.rem_euclid(DAY_MS) / 1000;
   let (year, month, day) = civil_from_days(days);
   let month_name = MONTHS[month.clamp(1, 12) - 1];
   let weekday = WEEKDAYS[usize::try_from((days + 4).rem_euclid(7)).unwrap_or(0)];
   let (hour, minute, second) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
   // American English also names the month first and counts hours to twelve.
   let american = MONTH_FIRST.with_borrow(|cached| cached.is_some_and(|(first, _)| first));
   let (short_time, long_time, short_date, long_date) = if american {
      let half = if hour < 12 { "AM" } else { "PM" };
      let hour = (hour + 11) % 12 + 1;
      (
         format!("{hour}:{minute:02} {half}"),
         format!("{hour}:{minute:02}:{second:02} {half}"),
         format!("{month:02}/{day:02}/{year}"),
         format!("{month_name} {day}, {year}"),
      )
   } else {
      (
         format!("{hour:02}:{minute:02}"),
         format!("{hour:02}:{minute:02}:{second:02}"),
         format!("{day:02}/{month:02}/{year}"),
         format!("{day} {month_name} {year}"),
      )
   };
   match row.format {
      't' => short_time,
      'T' => long_time,
      'd' => short_date,
      'D' => long_date,
      's' => format!("{short_date}, {short_time}"),
      'S' => format!("{short_date}, {long_time}"),
      'F' => format!("{weekday}, {long_date} at {short_time}"),
      _ => format!("{long_date} at {short_time}"),
   }
}

/// A timestamp at `ms` with its day, then the full, long and relative forms.
fn group(ms: i64, first: char) -> Vec<Row> {
   #[expect(clippy::cast_possible_truncation, reason = "within MAX_MS")]
   let at = (ms as f64 / 1000.0).round() as i64;
   let mut rows = vec![Row {
      at,
      format: first,
      note: day_label(ms),
   }];
   rows.extend(['f', 'F', 'R'].map(|format| {
      Row {
         at,
         format,
         note: None,
      }
   }));
   rows
}

fn unit_seconds(unit: &str) -> Option<f64> {
   Some(match unit {
      "s" | "sec" | "secs" | "second" | "seconds" => 1.0,
      "m" | "min" | "mins" | "minute" | "minutes" => 60.0,
      "h" | "hr" | "hrs" | "hour" | "hours" => 3600.0,
      "d" | "day" | "days" => 86_400.0,
      "w" | "wk" | "wks" | "week" | "weeks" => 604_800.0,
      _ => return None,
   })
}

/// `24m`, `2 hours`, `-1d 12h` or `+1.5w`, counted from now.
fn parse_duration(query: &str) -> Option<Vec<Row>> {
   let (negative, mut rest) = match query.as_bytes().first()? {
      b'+' => (false, &query[1..]),
      b'-' => (true, &query[1..]),
      _ => (false, query),
   };
   rest = rest.trim_start();
   if rest.is_empty() {
      return None;
   }
   let mut seconds = 0.0;
   let mut has_seconds = false;
   while !rest.is_empty() {
      let whole = rest.bytes().take_while(u8::is_ascii_digit).count();
      if whole == 0 {
         return None;
      }
      let mut end = whole;
      if rest[end..].starts_with('.') {
         let fraction = rest[end + 1..]
            .bytes()
            .take_while(u8::is_ascii_digit)
            .count();
         if fraction == 0 {
            return None;
         }
         end += 1 + fraction;
      }
      let amount: f64 = rest[..end].parse().ok()?;
      rest = rest[end..].trim_start();
      let letters = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
      let unit = &rest[..letters];
      seconds += amount * unit_seconds(unit)?;
      has_seconds |= unit.starts_with('s');
      rest = rest[letters..].trim_start();
   }
   let offset = if negative { -seconds } else { seconds };
   #[expect(clippy::cast_precision_loss, reason = "milliseconds since the epoch")]
   let ms = now_ms() as f64 + offset * 1000.0;
   if !ms.is_finite() || ms.abs() >= MAX_MS {
      return None;
   }
   #[expect(clippy::cast_possible_truncation, reason = "checked against MAX_MS")]
   Some(group(ms as i64, if has_seconds { 'S' } else { 's' }))
}

fn leading_digits(text: &str) -> usize {
   text.bytes().take_while(u8::is_ascii_digit).count()
}

/// Hours and minutes from a run of digits like `9`, `14`, `930` or `1430`, then
/// the rest.
fn split_clock(text: &str) -> Option<(i64, Option<i64>, &str)> {
   let count = leading_digits(text);
   if let Some(after) = text[count..].strip_prefix(':') {
      if !(1..=2).contains(&count) || leading_digits(after) != 2 {
         return None;
      }
      return Some((
         text[..count].parse().ok()?,
         Some(after[..2].parse().ok()?),
         &after[2..],
      ));
   }
   let hour_digits = match count {
      1 | 2 => count,
      3 | 4 => count - 2,
      _ => return None,
   };
   let minute = (count > 2)
      .then(|| text[hour_digits..count].parse().ok())
      .flatten();
   Some((text[..hour_digits].parse().ok()?, minute, &text[count..]))
}

struct Clock {
   hour:     i64,
   minute:   i64,
   meridiem: Option<bool>,
}

/// `15:00`, `1500`, `3pm` or `3:30 am`, then the rest.
fn parse_clock(text: &str) -> Option<(Clock, &str)> {
   // A minute still to be typed, as in `15:`, is on the hour.
   let (hour, minute, rest) = split_clock(text).or_else(|| {
      let (hour, rest) = text.split_once(':')?;
      let whole = (1..=2).contains(&hour.len()) && leading_digits(hour) == hour.len();
      (whole && leading_digits(rest) == 0).then(|| Some((hour.parse().ok()?, None, rest)))?
   })?;
   let after = rest.trim_start();
   let ends_word = |tail: &str| !tail.starts_with(|char: char| char.is_ascii_alphanumeric());
   let (meridiem, rest) = match after.get(..2) {
      Some("am") if ends_word(&after[2..]) => (Some(false), &after[2..]),
      Some("pm") if ends_word(&after[2..]) => (Some(true), &after[2..]),
      _ => (None, rest),
   };
   Some((
      Clock {
         hour,
         minute: minute.unwrap_or(0),
         meridiem,
      },
      rest,
   ))
}

/// An IANA zone name like `europe/berlin` or `etc/gmt+5`, then the rest.
fn parse_named_zone(text: &str) -> Option<(Zone, &str)> {
   let length = text
      .bytes()
      .take_while(|byte| byte.is_ascii_alphanumeric() || b"_+-/".contains(byte))
      .count();
   let (name, rest) = text.split_at(length);
   let mut segments = name.split('/');
   let area = segments.next()?;
   let area_ok = !area.is_empty()
      && area
         .bytes()
         .all(|byte| byte.is_ascii_alphabetic() || byte == b'_');
   let mut located = 0;
   for segment in segments {
      if segment.is_empty() {
         return None;
      }
      located += 1;
   }
   if !area_ok || located == 0 {
      return None;
   }
   Some((Zone::Named(posix::zone(name)?), rest))
}

/// `UTC`, `GMT`, `UTC+2`, `GMT-05:30`, `utc+0530` or an IANA zone like
/// `Europe/Berlin`, then the rest.
fn parse_zone(text: &str) -> Option<(Zone, &str)> {
   let Some(rest) = text
      .strip_prefix("utc")
      .or_else(|| text.strip_prefix("gmt"))
   else {
      return parse_named_zone(text);
   };
   let trimmed = rest.trim_start();
   let sign = match trimmed.as_bytes().first() {
      Some(b'+') => 1,
      Some(b'-') => -1,
      _ => return Some((Zone::Fixed(0), rest)),
   };
   let (hours, minutes, rest) = split_clock(&trimmed[1..])?;
   let minutes = minutes.unwrap_or(0);
   if hours > 14 || minutes > 59 || rest.starts_with(|char: char| char.is_ascii_digit()) {
      return None;
   }
   Some((Zone::Fixed(sign * (hours * 60 + minutes)), rest))
}

/// A time of day in a zone, with or without the zone first: `UTC 02:45`, `0300
/// GMT+2`, `Europe/Berlin 15:00`, or a bare `15:00` in this device's zone.
fn parse_zoned(query: &str) -> Option<(Zone, Clock)> {
   if let Some((zone, rest)) = parse_zone(query) {
      let (clock, rest) = parse_clock(rest.trim_start())?;
      return rest.trim().is_empty().then_some((zone, clock));
   }
   let (clock, rest) = parse_clock(query)?;
   let rest = rest.trim_start();
   if rest.is_empty() {
      return Some((Zone::Local, clock));
   }
   let (zone, rest) = parse_zone(rest)?;
   rest.trim().is_empty().then_some((zone, clock))
}

fn parse_zoned_time(query: &str) -> Option<Vec<Row>> {
   let (zone, clock) = parse_zoned(query)?;
   let Clock {
      mut hour,
      minute,
      meridiem,
   } = clock;
   let hour_ok = match meridiem {
      Some(_) => (1..=12).contains(&hour),
      None => hour <= 23,
   };
   if minute > 59 || !hour_ok {
      return None;
   }
   if let Some(pm) = meridiem {
      hour = hour % 12 + if pm { 12 } else { 0 };
   }
   let now = now_ms();
   let zone_now = now + zone.minutes(now) * 60_000;
   let local = zone_now - zone_now.rem_euclid(DAY_MS) + (hour * 60 + minute) * 60_000;
   // The offset that holds at the wall time itself, across a daylight saving
   // change.
   let at = |day: i64| {
      let wall = local + day * DAY_MS;
      let before = zone.minutes(wall - DAY_MS);
      let after = zone.minutes(wall + DAY_MS);
      let mut candidates = [before, after];
      candidates.sort_unstable_by(|a, b| b.cmp(a));
      let valid = candidates
         .into_iter()
         .find(|offset| zone.minutes(wall - offset * 60_000) == *offset);
      wall - valid.unwrap_or(before) * 60_000
   };
   let today = at(0);
   let next = if today < now { at(1) } else { today };
   #[expect(
      clippy::cast_precision_loss,
      clippy::cast_possible_truncation,
      reason = "near now"
   )]
   let mut rows = vec![Row {
      at:     (next as f64 / 1000.0).round() as i64,
      format: 't',
      note:   Some("Time only"),
   }];
   if next != today {
      rows.extend(group(next, 's'));
   }
   rows.extend(group(today, 's'));
   Some(rows)
}

fn parse_query(query: &str) -> Option<Vec<Row>> {
   let query = query.trim().to_ascii_lowercase();
   if query.is_empty() || query.len() > 64 {
      return None;
   }
   parse_duration(&query).or_else(|| parse_zoned_time(&query))
}

/// A picked row's value, `<index> query`, so its time is worked out when the
/// command runs rather than when the list was built.
fn picked_row(text: &str) -> Option<String> {
   let (index, query) = text.strip_prefix('<')?.split_once("> ")?;
   let index: usize = index.parse().ok()?;
   parse_query(query)?.get(index).map(Row::mention)
}

/// `row`'s value as [`picked_row`] reads it, or its mention as is when that
/// would pass Discord's longest choice value.
fn picked_value(index: usize, query: &str, row: &Row) -> String {
   let value = format!("<{index}> {query}");
   if value.chars().count() > MAX_LABEL {
      row.mention()
   } else {
      value
   }
}

/// The list filters its rows by what is typed, so each starts with it.
fn label(query: &str, row: &Row) -> String {
   let mut label = match row.note {
      Some(note) => format!("{query} · {} · {note}", preview(row)),
      None => format!("{query} · {}", preview(row)),
   };
   if label.len() > MAX_LABEL {
      let mut end = MAX_LABEL;
      while !label.is_char_boundary(end) {
         end -= 1;
      }
      label.truncate(end);
   }
   label
}

/// A mention typed or picked as is, like `<t:1700000000:R>`.
fn is_mention(text: &str) -> bool {
   let Some(inner) = text
      .strip_prefix("<t:")
      .and_then(|inner| inner.strip_suffix('>'))
   else {
      return false;
   };
   let (number, format) = inner.split_once(':').unwrap_or((inner, "f"));
   let number = number.strip_prefix('-').unwrap_or(number);
   !number.is_empty()
      && number.bytes().all(|byte| byte.is_ascii_digit())
      && matches!(format, "t" | "T" | "d" | "D" | "f" | "F" | "R" | "s" | "S")
}

fn query_of(arguments: &[Argument]) -> String {
   arguments
      .iter()
      .find(|argument| argument.name == QUERY)
      .and_then(|argument| {
         match &argument.value {
            CommandValue::Text(text) => Some(text.trim().to_owned()),
            _ => None,
         }
      })
      .unwrap_or_default()
}

/// The rows of `query` for Discord's `@time` list, its groups parted by lines.
fn listed(query: &str) -> Option<String> {
   let mut out = String::from(r#"{"rows":["#);
   let mut before = None;
   for row in parse_query(query)? {
      match before.replace(row.format) {
         Some('t' | 'R') => out.push_str(r#",{"line":true},"#),
         Some(_) => out.push(','),
         None => {},
      }
      out.push_str(&format!(
         r#"{{"label":{},"insert":{}"#,
         preview(&row).to_json(),
         row.mention().to_json()
      ));
      if let Some(note) = row.note {
         out.push_str(&format!(r#","note":{}"#, note.to_json()));
      }
      out.push('}');
   }
   out.push_str("]}");
   Some(out)
}

struct BetterTimeMention;

#[sunbird_sdk::plugin(
   grants: [gateway, surfaces],
   description: "Lets @time take durations like 24m or 2 hours and zoned times like UTC 02:45, 0300 GMT+2 or Europe/Berlin 15:00. Adds /time for that where Discord's own @time can't take them.",
   version: "1.1.0",
   author: "Cindercord",
   tags: Hook,
)]
impl Plugin for BetterTimeMention {
   async fn init() -> Result<(), String> {
      if let Ok(mentions) = listen(
         Hook::Mention.into(),
         Surface::Composer.name(),
         ComposerKind::TimeMention.name(),
         "null",
      ) {
         MENTIONS.set(Some(mentions));
         refresh_locale().await;
         return Ok(());
      }
      let parameters = [Parameter {
         name:        QUERY.to_owned(),
         description: "A duration like 2h 30m, or a time like UTC 15:00, 3pm GMT+2 or \
                       Europe/Berlin 15:00"
            .to_owned(),
         kind:        ParameterKind::Text,
         required:    true,
      }];
      let mut last = String::new();
      for name in NAMES {
         match declare(
            Hook::Time.into(),
            name,
            "Puts a timestamp mention in the message box",
            None,
            &parameters,
         ) {
            Ok(command) => {
               command.suggest(QUERY)?;
               COMMAND.set(Some(command));
               return Ok(());
            },
            Err(DeclareError::Taken) => last = format!("/{name} is taken"),
            Err(DeclareError::NotOnThisPlatform) => {
               return Err("Commands are not on this platform".to_owned());
            },
            Err(DeclareError::InvalidParameter(why)) => return Err(why),
         }
      }
      Err(last)
   }

   fn surface_filter(_tag: Hook, _area: String, _kind: String, payload: String) -> Option<String> {
      let query = Value::parse(&payload)?.get("query")?.text()?;
      // The list can't wait for the language, so a change shows in the next.
      defer(Hook::Mention.into(), 0);
      listed(&query)
   }

   async fn deferred(_tag: Hook, _id: u64) {
      refresh_locale().await;
   }

   async fn suggestions(
      _tag: Hook,
      _parameter: String,
      typed: String,
      _arguments: Vec<Argument>,
      _place: Place,
   ) -> Vec<Suggestion> {
      refresh_locale().await;
      let query = typed.trim();
      let rows = parse_query(query).unwrap_or_default();
      // Discord only sends a value its list holds, so what was typed is
      // listed as is too, for Enter without picking a row. Its value is the
      // text, which the command reads as the first row's time.
      let echo = (!rows.is_empty() || is_mention(query)) && query.chars().count() <= MAX_LABEL;
      let mut suggestions = rows
         .iter()
         .take(if echo { 24 } else { 25 })
         .enumerate()
         .map(|(index, row)| {
            Suggestion {
               label: label(query, row),
               value: picked_value(index, query, row),
            }
         })
         .collect::<Vec<_>>();
      if echo {
         suggestions.push(Suggestion {
            label: query.to_owned(),
            value: query.to_owned(),
         });
      }
      suggestions
   }

   async fn command_with(_tag: Hook, arguments: Vec<Argument>, _place: Place) -> Outcome {
      let query = query_of(&arguments);
      let mention = if is_mention(&query) {
         query
      } else if let Some(mention) = picked_row(&query) {
         mention
      } else {
         match parse_query(&query).and_then(|rows| rows.first().map(Row::mention)) {
            Some(mention) => mention,
            None => {
               return Outcome::Reply(format!(
                  "Couldn't read a time from \"{query}\". Try 2h 30m, -1d, UTC 15:00, 3pm GMT+2 \
                   or Europe/Berlin 15:00."
               ));
            },
         }
      };
      match insert_composer(&mention) {
         Ok(()) => Outcome::None,
         Err(_) => Outcome::Reply(format!("`{mention}`")),
      }
   }
}
