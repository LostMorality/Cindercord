//! The world's time zones, out of the time zone database.

use std::sync::LazyLock;

/// Made from ICU's time zones: `names|states|changes` for the zones that kept
/// the same time from 2015 to 2037. A name with `*` is one to pick from, a
/// state an offset in minutes with its English name, and the changes the
/// place of the first state, then of each later one with the minutes since
/// the change before in base 36.
const TABLE: &str = include_str!("zones.txt");
/// 2015 in milliseconds since 1970.
const START: u64 = 1_420_070_400_000;
const MINUTE: u64 = 60_000;

/// The zones a computer is most often in, before others with the same time.
const COMMON: [&str; 40] = [
   "America/New_York",
   "America/Chicago",
   "America/Denver",
   "America/Phoenix",
   "America/Los_Angeles",
   "America/Anchorage",
   "Pacific/Honolulu",
   "America/Halifax",
   "America/St_Johns",
   "America/Mexico_City",
   "America/Bogota",
   "America/Caracas",
   "America/Santiago",
   "America/Sao_Paulo",
   "America/Buenos_Aires",
   "Atlantic/Reykjavik",
   "Europe/London",
   "Europe/Berlin",
   "Europe/Bucharest",
   "Europe/Istanbul",
   "Europe/Moscow",
   "Africa/Lagos",
   "Africa/Cairo",
   "Africa/Johannesburg",
   "Africa/Nairobi",
   "Asia/Jerusalem",
   "Asia/Tehran",
   "Asia/Dubai",
   "Asia/Karachi",
   "Asia/Calcutta",
   "Asia/Dhaka",
   "Asia/Bangkok",
   "Asia/Shanghai",
   "Asia/Tokyo",
   "Australia/Perth",
   "Australia/Adelaide",
   "Australia/Brisbane",
   "Australia/Sydney",
   "Pacific/Auckland",
   "Pacific/Fiji",
];

pub struct Zone {
   names:   Vec<&'static str>,
   /// Offsets east of UTC in minutes, with their short names.
   states:  Vec<(i64, &'static str)>,
   /// When each state starts, in milliseconds since 1970.
   changes: Vec<(u64, usize)>,
}

static ZONES: LazyLock<Vec<Zone>> = LazyLock::new(|| TABLE.lines().filter_map(parse).collect());

fn parse(line: &'static str) -> Option<Zone> {
   let mut parts = line.split('|');
   let names = parts.next()?.split(',').collect();
   let states = parts
      .next()?
      .split(',')
      .map(|state| {
         let (offset, name) = state.split_once(' ')?;
         Some((offset.parse().ok()?, name))
      })
      .collect::<Option<Vec<_>>>()?;
   let mut at = START;
   let changes = parts
      .next()?
      .split(' ')
      .map(|change| {
         let (state, since) = change.split_once('+').unwrap_or((change, "0"));
         at += u64::from_str_radix(since, 36).ok()? * MINUTE;
         let state = state.parse().ok().filter(|state| *state < states.len())?;
         Some((at, state))
      })
      .collect::<Option<Vec<_>>>()?;
   Some(Zone {
      names,
      states,
      changes,
   })
}

impl Zone {
   /// The offset in minutes and the short name at `ms` since 1970.
   pub fn at(&self, ms: u64) -> (i64, &'static str) {
      let after = self.changes.partition_point(|(from, _)| *from <= ms);
      self.states[self.changes[after.saturating_sub(1)].1]
   }

   fn has(&self, name: &str) -> bool {
      self
         .names
         .iter()
         .any(|known| known.trim_start_matches('*') == name)
   }

   /// Whether both keep the same time.
   pub fn same(&self, other: &Self) -> bool {
      let times = |zone: &Self| {
         zone
            .changes
            .iter()
            .map(|(from, state)| (*from, zone.states[*state].0))
            .collect::<Vec<_>>()
      };
      std::ptr::eq(self, other) || times(self) == times(other)
   }
}

pub fn find(name: &str) -> Option<&'static Zone> {
   ZONES.iter().find(|zone| zone.has(name))
}

/// The names to pick from, in order.
pub fn listed() -> Vec<(&'static str, &'static Zone)> {
   let mut listed = ZONES
      .iter()
      .flat_map(|zone| {
         zone
            .names
            .iter()
            .filter_map(move |name| Some((name.strip_prefix('*')?, zone)))
      })
      .collect::<Vec<_>>();
   listed.sort_by_key(|(name, _)| *name);
   listed
}

/// The zone of a computer whose clock is `offset` minutes east of UTC at each
/// time asked about, around `now`. Its name can't be asked for.
pub fn of_clock(now: u64, offset: impl Fn(u64) -> Option<i64>) -> Option<&'static str> {
   /// Two weeks.
   const STEP: u64 = 14 * 24 * 60 * MINUTE;
   /// A year each way.
   const STEPS: u64 = 26;

   let times = (0..=2 * STEPS)
      .map(|step| (now + step * STEP).saturating_sub(STEPS * STEP))
      .map(|at| Some((at, offset(at)?)))
      .collect::<Option<Vec<_>>>()?;
   let fits = |zone: &Zone| times.iter().all(|(at, offset)| zone.at(*at).0 == *offset);
   COMMON
      .into_iter()
      .find(|name| find(name).is_some_and(fits))
      .or_else(|| {
         listed()
            .into_iter()
            .find(|(_, zone)| fits(zone))
            .map(|(name, _)| name)
      })
}
