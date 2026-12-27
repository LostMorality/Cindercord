mod picker;

use std::cell::RefCell;

use exports::sunbird::plugin::{
   messages_handler::Verdict,
   ui_handler::Event,
};
use picker::Picker;
use sunbird::plugin::{
   host::{
      local_offset,
      now,
   },
   log::{
      Level,
      write,
   },
   messages::{
      SendHook,
      hook_send,
   },
   types::Place,
   ui::{
      Mounted,
      Node,
      UiError,
      copy,
      insert_composer,
      mount,
      toast,
   },
};
use sunbird_sdk::Slot;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "about",
      title = "",
      description = "To quickly send time only timestamps, include timestamps formatted as \
                     `HH:MM` (including the backticks!) in your message.\nSee below for examples. \
                     If you need anything more specific, use the Date button in the chat bar!"
   )]
   _about:                   (),
   #[setting(
      key = "examples",
      title = "Examples",
      description = "`12:00` \u{2192} 12:00 PM\n`3:51` \u{2192} 3:51 AM\n`17:59` \u{2192} 5:59 \
                     PM\n`24:00` \u{2192} 12:00 AM\n`12:00 AM` \u{2192} 12:00 AM\n`0:13PM` \
                     \u{2192} 12:13 PM"
   )]
   _examples:                (),
   #[setting(
      key = "replaceMessageContents",
      title = "Replace Message Contents",
      description = "Replace timestamps in message contents",
      default = true
   )]
   replace_message_contents: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Send,
   Open,
   Dialog,
   Date,
   Relative,
   ShortTime,
   LongTime,
   ShortDate,
   ShortBoth,
   ShortBothSeconds,
   LongDate,
   LongBoth,
   Full,
   Copy,
   Insert,
}

const DAY_MS: u64 = 86_400_000;

thread_local! {
   static SEND: RefCell<Option<SendHook>> = const { RefCell::new(None) };
   static BUTTON: RefCell<Option<(Node, Mounted)>> = const { RefCell::new(None) };
   static PICKER: RefCell<Option<Picker>> = const { RefCell::new(None) };
}

fn digits(text: &str) -> Option<u64> {
   text
      .bytes()
      .all(|byte| byte.is_ascii_digit())
      .then(|| text.parse().ok())
      .flatten()
}

/// Minutes past local midnight for `13:37`, `1:37pm` or `1:37 PM`, as the
/// original's `Date` reads them: `24:00` ends the day and `0:13PM` is 12:13 PM.
fn minutes(time: &str) -> Option<u64> {
   let lower = time.trim().to_ascii_lowercase();
   let (clock, afternoon) = match lower.strip_suffix("am").or_else(|| lower.strip_suffix("pm")) {
      Some(clock) => (clock.trim_end(), Some(lower.ends_with("pm"))),
      None => (lower.as_str(), None),
   };
   let (hour, minute) = clock.split_once(':')?;
   if !(1..=2).contains(&hour.len()) || minute.len() != 2 {
      return None;
   }
   let (hour, minute) = (digits(hour)?, digits(minute)?);
   let hour = match afternoon {
      Some(afternoon) if hour <= 12 => hour % 12 + if afternoon { 12 } else { 0 },
      None if hour < 24 || (hour == 24 && minute == 0) => hour,
      _ => return None,
   };
   (minute < 60).then_some(hour * 60 + minute)
}

/// The moment, in milliseconds since the epoch, the local clock shows `local`,
/// read through the offset at that time so a daylight saving change is counted.
fn utc(local: u64) -> Option<u64> {
   let guess = local.checked_add_signed(-i64::from(local_offset(local)?) * 1000)?;
   local.checked_add_signed(-i64::from(local_offset(guess)?) * 1000)
}

/// Milliseconds since the epoch of the next local `minutes` past midnight,
/// today or tomorrow.
fn next(minutes: u64) -> Option<u64> {
   let now = now();
   let local_now = now.checked_add_signed(i64::from(local_offset(now)?) * 1000)?;
   let today = local_now - local_now % DAY_MS + minutes * 60_000;
   let at = utc(today)?;
   if at >= now {
      Some(at)
   } else {
      utc(today + DAY_MS)
   }
}

/// Days from the epoch to a date, none for one the calendar lacks or that is
/// before the epoch.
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

/// The moment typed in the picker, like `12/24/2026, 1:37 PM` or
/// `2026-12-24 13:37`.
fn date(text: &str) -> Option<u64> {
   let text = text.trim();
   let end = text.find([',', ' ', 'T'])?;
   let (day, time) = text.split_at(end);
   let time = time.trim_start_matches([',', ' ', 'T']);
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
   utc(days * DAY_MS + minutes(time)? * 60_000)
}

/// How long the span at the start of `text` is, when it is a time between
/// backticks, like `` `13:37` `` or `` `1:37 PM` ``.
fn span(text: &str) -> Option<usize> {
   let inner = text.strip_prefix('`')?;
   let inner = &inner[..inner.find('`')?];
   let hours = inner.bytes().take_while(u8::is_ascii_digit).count();
   let rest = inner[hours..].strip_prefix(':')?;
   let minutes = rest.bytes().take_while(u8::is_ascii_digit).count();
   let rest = &rest[minutes..];
   let rest = rest.strip_prefix(' ').unwrap_or(rest);
   let half = rest.is_empty()
      || ["am", "pm"]
         .iter()
         .any(|half| rest.eq_ignore_ascii_case(half));
   ((1..=2).contains(&hours) && minutes == 2 && half).then_some(inner.len() + 2)
}

fn ticks(text: &str) -> usize {
   text.bytes().take(3).take_while(|&b| b == b'`').count()
}

/// A fence takes priority over unfinished inline code. Consume exactly three
/// backticks so a fourth can open the next inline span.
fn closing(text: &str, count: usize) -> Option<usize> {
   if count == 3 {
      return text.find("```");
   }
   let mut at = 0;
   loop {
      at += text[at..].find('`')?;
      match ticks(&text[at..]) {
         3 => return None,
         run if run == count => return Some(at),
         run => at += run,
      }
   }
}

/// Only a time between single backticks becomes a timestamp.
fn stamp(text: &str) -> Option<String> {
   let mut out = String::with_capacity(text.len());
   let mut rest = text;
   let mut changed = false;
   while let Some(open) = rest.find('`') {
      let slashes = rest[..open]
         .bytes()
         .rev()
         .take_while(|&b| b == b'\\')
         .count();
      if slashes % 2 == 1 {
         // An escaped backtick is only text.
         out.push_str(&rest[..=open]);
         rest = &rest[open + 1..];
         continue;
      }
      let count = ticks(&rest[open..]);
      let (before, after) = rest.split_at(open + count);
      let Some(close) = closing(after, count) else {
         out.push_str(before);
         rest = after;
         continue;
      };
      let end = close + count;
      if count == 1
         && span(&rest[open..]).is_some()
         && let Some(at) = minutes(&after[..close]).and_then(next)
      {
         out.push_str(&rest[..open]);
         out.push_str(&format!("<t:{}:t>", at / 1000));
         changed = true;
      } else {
         out.push_str(before);
         out.push_str(&after[..end]);
      }
      rest = &after[end..];
   }
   out.push_str(rest);
   changed.then_some(out)
}

fn log<T>(what: &str, result: Result<T, UiError>) -> Option<T> {
   result
      .inspect_err(|err| write(Level::Warn, &format!("{what}: {}", err.name())))
      .ok()
}

fn close() {
   drop(PICKER.take());
}

struct SendTimestamps;

#[sunbird_sdk::plugin(
   grants: [messages],
   settings: Options,
   tags: Hook,
   description: "Send timestamps easily via chat box button & text shortcuts. Read the extended description!",
   version: "1.1.2",
   min_sunbird: "2026.12.25.1200",
   author: "amaanq",
)]
impl Plugin for SendTimestamps {
   async fn init() -> Result<(), String> {
      SEND.set(Some(hook_send(Hook::Send.into())));
      let button = picker::opener()
         .and_then(|button| Ok((mount(Slot::ComposerActions.name(), &button)?, button)));
      if let Some((mounted, button)) = log("no chat bar button", button) {
         BUTTON.set(Some((button, mounted)));
      }
      Ok(())
   }

   fn send(_tag: Hook, text: String, _place: Place) -> Verdict {
      if !Options::load().replace_message_contents {
         return Verdict::Keep;
      }
      stamp(&text).map_or(Verdict::Keep, Verdict::Replace)
   }

   async fn ui_event(tag: Hook, event: Event, _place: Place) {
      let stamp = || PICKER.with_borrow(|picker| picker.as_ref().map(Picker::stamp));
      match (tag, event) {
         (Hook::Open, Event::Press) => {
            close();
            if let Some(picker) = log("the picker did not open", Picker::open()) {
               PICKER.set(Some(picker));
            }
         },
         (Hook::Dialog, Event::Dismissed) => close(),
         (Hook::Date, Event::Input(value) | Event::Submit(value)) => {
            PICKER.with_borrow_mut(|picker| {
               if let Some(picker) = picker {
                  log("the picker was not redrawn", picker.pick_time(value));
               }
            });
         },
         (Hook::Copy, Event::Press) => {
            if let Some(stamp) = stamp() {
               copy(&stamp);
               toast("Copied to clipboard!");
            }
         },
         (Hook::Insert, Event::Press) => {
            if let Some(stamp) = stamp() {
               close();
               log(
                  "nothing was inserted",
                  insert_composer(&format!("{stamp} ")),
               );
            }
         },
         (format, Event::Press) => {
            PICKER.with_borrow_mut(|picker| {
               if let Some(picker) = picker {
                  log("the picker was not redrawn", picker.pick_format(format));
               }
            });
         },
         _ => {},
      }
   }
}
