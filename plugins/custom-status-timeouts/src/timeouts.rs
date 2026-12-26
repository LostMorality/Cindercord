//! How long a status can last, as rows of the status menu.

const SECOND: f64 = 1.0e3;
const MINUTE: f64 = 6.0e4;
const HOUR: f64 = 36.0e5;
const DAY: f64 = 864.0e5;
const WEEK: f64 = 6048.0e5;
const MONTH: f64 = 2592.0e6;

#[derive(Clone, Debug, PartialEq)]
pub struct Timeout {
   pub label:    String,
   /// In milliseconds, none for one that never ends.
   pub duration: Option<f64>,
}

/// The rows Discord has itself: the key of each text, its English and how long
/// it lasts.
pub const OWN: [(&str, &str, Option<f64>); 6] = [
   (
      "MUTE_DURATION_15_MINUTES",
      "For 15 Minutes",
      Some(15.0 * MINUTE),
   ),
   ("MUTE_DURATION_1_HOUR", "For 1 Hour", Some(HOUR)),
   ("MUTE_DURATION_8_HOURS", "For 8 Hours", Some(8.0 * HOUR)),
   ("MUTE_DURATION_24_HOURS", "For 24 Hours", Some(24.0 * HOUR)),
   ("STATUS_EXPIRY_3_DAYS", "For 3 Days", Some(3.0 * DAY)),
   ("DURATION_FOREVER", "Forever", None),
];

fn parse(text: &str) -> Vec<f64> {
   text
      .split(',')
      .filter_map(|part| part.trim().parse::<f64>().ok())
      .filter(|amount| amount.is_finite() && *amount != 0.0)
      .collect()
}

pub struct Extra<'a> {
   pub seconds: &'a str,
   pub minutes: &'a str,
   pub hours:   &'a str,
   pub days:    &'a str,
}

/// Discord's `own` rows and the `extra` ones, shortest first.
pub fn build(own: Vec<Timeout>, extra: &Extra<'_>, forever_on_top: bool) -> Vec<Timeout> {
   let mut all = own;
   for (amounts, unit, name) in [
      (parse(extra.seconds), SECOND, "Second"),
      (parse(extra.minutes), MINUTE, "Minute"),
      (parse(extra.hours), HOUR, "Hour"),
      (parse(extra.days), DAY, "Day"),
      (vec![1.0, 2.0, 3.0], WEEK, "Week"),
      (vec![2.0, 4.0], MONTH, "Month"),
   ] {
      all.extend(amounts.into_iter().map(|amount| {
         let plural = if amount == 1.0 { "" } else { "s" };
         Timeout {
            label:    format!("For {amount} {name}{plural}"),
            duration: Some(amount * unit),
         }
      }));
   }
   let forever = if forever_on_top {
      f64::NEG_INFINITY
   } else {
      f64::INFINITY
   };
   let key = |timeout: &Timeout| timeout.duration.unwrap_or(forever);
   all.sort_by(|a, b| key(a).total_cmp(&key(b)));
   all
}
