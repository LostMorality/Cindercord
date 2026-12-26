//! Equicord's `CustomTimestamps`. The host writes five texts: the time over a
//! message sent today, yesterday, within the last week and before that, and the
//! tooltip on it. A format's `[calendar]` is put in each of the first four here.
//!
//! It has no text of its own for the compact mode or screen readers, so those
//! formats are left out.

use std::cell::RefCell;

use sunbird::plugin::{
   appearance::{
      Look,
      LookError,
      TimestampFormats,
      set_timestamps_with_week,
   },
   log::{
      Level,
      write,
   },
   ui::toast,
};

const COZY: &str = "[calendar]";
const TOOLTIP: &str = "LLLL • [relative]";
const SAME_DAY: &str = "[Today at] HH:mm:ss";
const LAST_DAY: &str = "[Yesterday at] HH:mm:ss";
const LAST_WEEK: &str = "ddd DD.MM.YYYY HH:mm:ss";
const OLDER: &str = "ddd DD.MM.YYYY HH:mm:ss";

const CALENDAR: &str = "calendar";
const RELATIVE: &str = "relative";
/// How the host names it.
const AGE: &str = "{relative}";

/// Moment's own short names for a format, in English, longest first.
const LONG: [(&str, &str); 10] = [
   ("LLLL", "dddd, MMMM D, YYYY h:mm A"),
   ("LLL", "MMMM D, YYYY h:mm A"),
   ("LTS", "h:mm:ss A"),
   ("LL", "MMMM D, YYYY"),
   ("LT", "h:mm A"),
   ("L", "MM/DD/YYYY"),
   ("llll", "ddd, MMM D, YYYY h:mm A"),
   ("lll", "MMM D, YYYY h:mm A"),
   ("ll", "MMM D, YYYY"),
   ("l", "M/D/YYYY"),
];

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "about",
      title = "How to use:",
      description = "Moment.js formatting documentation: https://momentjs.com/docs/#/displaying/format/\nAdditionally you can use these in your inputs:\n[calendar] enables dynamic date formatting such as \"Today\" or \"Yesterday\".\n[relative] gives you times such as \"4 hours ago\"."
   )]
   _about:    (),
   #[setting(
      key = "cozyFormat",
      title = "Cozy mode",
      description = "Time format to use in messages on cozy mode",
      default = COZY
   )]
   cozy:      String,
   #[setting(
      key = "tooltip",
      title = "Tooltip",
      description = "Time format to use on tooltips",
      default = TOOLTIP
   )]
   tooltip:   String,
   #[setting(
      key = "heading:calendar",
      title = "Calendar formats",
      description = "How to format the [calendar] value if used in the above timestamps."
   )]
   _calendar: (),
   #[setting(
      key = "same_day",
      title = "Same day",
      description = "[calendar] format for today",
      default = SAME_DAY
   )]
   same_day:  String,
   #[setting(
      key = "last_day",
      title = "Last day",
      description = "[calendar] format for yesterday",
      default = LAST_DAY
   )]
   last_day:  String,
   #[setting(
      key = "last_week",
      title = "Last week",
      description = "[calendar] format for within the last week",
      default = LAST_WEEK
   )]
   last_week: String,
   #[setting(
      key = "older",
      title = "Older date",
      description = "[calendar] format for older dates",
      default = OLDER
   )]
   older:     String,
}

thread_local! {
   static SHOWN: RefCell<Option<Look>> = const { RefCell::new(None) };
}

/// `format` with `LT` and the like written out, `[calendar]` as `calendar` and
/// `[relative]` as the host's own word for it. A `[` that never closes stays, for the host to refuse.
fn expand(format: &str, calendar: &str) -> String {
   let mut out = String::with_capacity(format.len() + calendar.len());
   let mut rest = format;
   while let Some(letter) = rest.chars().next() {
      if let Some((literal, after)) = rest.strip_prefix('[').and_then(|text| text.split_once(']')) {
         rest = after;
         if let Some((before, after)) = literal.split_once(CALENDAR) {
            literal_text(&mut out, before);
            out.push_str(calendar);
            literal_text(&mut out, after);
         } else if let Some((before, after)) = literal.split_once(RELATIVE) {
            literal_text(&mut out, before);
            out.push_str(AGE);
            literal_text(&mut out, after);
         } else {
            literal_text(&mut out, literal);
         }
      } else if let Some((name, long)) = LONG.into_iter().find(|(name, _)| rest.starts_with(name)) {
         out.push_str(long);
         rest = &rest[name.len()..];
      } else {
         out.push(letter);
         rest = &rest[letter.len_utf8()..];
      }
   }
   out
}

fn literal_text(out: &mut String, text: &str) {
   if !text.is_empty() {
      out.push('[');
      out.push_str(text);
      out.push(']');
   }
}

/// What was picked, or the original's own format for an empty box.
fn picked<'a>(format: &'a str, default: &'a str) -> &'a str {
   if format.is_empty() { default } else { format }
}

fn text(format: &str, calendar: &str) -> Option<String> {
   Some(expand(format, calendar)).filter(|text| !text.trim().is_empty())
}

/// Shows `options`, then drops the look they replace, so Discord's text never
/// comes back in between.
fn apply(options: &Options) {
   let cozy = picked(&options.cozy, COZY);
   let older = expand(picked(&options.older, OLDER), "");
   let formats = TimestampFormats {
      same_day: text(cozy, &expand(picked(&options.same_day, SAME_DAY), "")),
      last_day: text(cozy, &expand(picked(&options.last_day, LAST_DAY), "")),
      older:    text(cozy, &older),
      tooltip:  text(picked(&options.tooltip, TOOLTIP), &older),
   };
   let last_week = text(
      cozy,
      &expand(picked(&options.last_week, LAST_WEEK), ""),
   );
   match set_timestamps_with_week(&formats, last_week.as_deref()) {
      Ok(look) => SHOWN.set(Some(look)),
      Err(LookError::NotOnThisPlatform) => SHOWN.set(None),
      Err(LookError::Failed(why)) => {
         SHOWN.set(None);
         write(Level::Warn, &why);
         toast(&why);
      },
   }
}

struct CustomTimestamps;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [],
   description: "Custom timestamps on messages and tooltips",
   version: "0.1.2",
   min_sunbird: "2026.12.25.1200",
   author: "Bilgi, based on Equicord's CustomTimestamps by rini, nvhhr, Suffocate and Obsidian",
)]
impl Plugin for CustomTimestamps {
   async fn init() -> Result<(), String> {
      apply(&Options::load());
      Ok(())
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      apply(&options);
   }
}
