//! Every call sound Discord has shipped, and when it played them.

/// Where a tune comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
   /// Built into Discord under this name.
   Discord(&'static str),
   /// Only on Discord's servers, as `/assets/<this>.mp3`.
   Web(&'static str),
}

/// A time of year Discord changed its sounds for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Season {
   Halloween,
   Winter,
   AprilFools,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Tune {
   pub id:     &'static str,
   pub label:  &'static str,
   pub from:   Origin,
   pub season: Option<Season>,
}

const fn tune(id: &'static str, label: &'static str, from: Origin, season: Option<Season>) -> Tune {
   Tune {
      id,
      label,
      from,
      season,
   }
}

/// Plays all year.
pub const CLASSIC: &str = "classic";

const HALLOWEEN: Option<Season> = Some(Season::Halloween);
const WINTER: Option<Season> = Some(Season::Winter);
const APRIL_FOOLS: Option<Season> = Some(Season::AprilFools);
/// Snowsgiving rang the same both ways in 2021.
const SNOWSGIVING_2021: Origin = Origin::Web("6e8ad6d47d1b60f3dc830f1c30d57bf6");

pub const INCOMING: &[Tune] = &[
   tune(CLASSIC, "Classic", Origin::Discord("call_ringing"), None),
   tune("remix", "Remix", Origin::Discord("call_ringing_beat"), None),
   tune(
      "snow-halation",
      "Snow Halation",
      Origin::Discord("call_ringing_snow_halation"),
      None,
   ),
   tune(
      "winter",
      "Winter (Newest)",
      Origin::Discord("winter_call_ringing"),
      WINTER,
   ),
   tune(
      "winter-2025",
      "Winter 2025",
      Origin::Web("daf6c21d9f92979a"),
      WINTER,
   ),
   tune(
      "winter-2024",
      "Winter 2024",
      Origin::Web("e087eb83aaa4c43a44bc"),
      WINTER,
   ),
   tune(
      "snowsgiving-2022",
      "Snowsgiving 2022",
      Origin::Web("54527e70cf0ddaeff76f"),
      WINTER,
   ),
   tune(
      "snowsgiving-2021",
      "Snowsgiving 2021",
      SNOWSGIVING_2021,
      WINTER,
   ),
   tune(
      "halloween",
      "Halloween (Newest)",
      Origin::Discord("halloween_call_ringing"),
      HALLOWEEN,
   ),
   tune(
      "halloween-2024",
      "Halloween 2024",
      Origin::Web("1b883b366ae11a303b82"),
      HALLOWEEN,
   ),
   tune(
      "halloween-first",
      "Halloween (Original)",
      Origin::Web("feb12b25f1200b97c4eb"),
      HALLOWEEN,
   ),
   tune(
      "yachty",
      "Lil Yachty",
      Origin::Web("0c4f59a03b74a68f6b2b48e12f63d025"),
      APRIL_FOOLS,
   ),
   tune(
      "uncle",
      "Uncle",
      Origin::Web("2c5a169dd4ed761067bb1dd5d6fd06eb"),
      APRIL_FOOLS,
   ),
   tune(
      "chaos",
      "Chaos",
      Origin::Web("607ac5dd6c8fae76711a79dd9e2a0aaf"),
      APRIL_FOOLS,
   ),
   tune(
      "detune",
      "Detune",
      Origin::Web("06fc6d533ebdb9f1aa2b93d65ad1dec1"),
      None,
   ),
];

pub const OUTGOING: &[Tune] = &[
   tune(CLASSIC, "Classic", Origin::Discord("call_calling"), None),
   tune(
      "winter",
      "Winter",
      Origin::Discord("winter_call_calling"),
      WINTER,
   ),
   tune(
      "snowsgiving-2022",
      "Snowsgiving 2022",
      Origin::Web("84c9eeb905be64bd9f5dc8b19eec89ea"),
      WINTER,
   ),
   tune(
      "snowsgiving-2021",
      "Snowsgiving 2021",
      SNOWSGIVING_2021,
      WINTER,
   ),
   tune(
      "halloween",
      "Halloween",
      Origin::Discord("halloween_call_calling"),
      HALLOWEEN,
   ),
   tune(
      "yachty",
      "Lil Yachty",
      Origin::Web("c83bde4d12570c4cf27576dc055eafbb"),
      APRIL_FOOLS,
   ),
   tune(
      "uncle",
      "Uncle",
      Origin::Web("9d648a896b6fada665a5ce67a6b0fa67"),
      APRIL_FOOLS,
   ),
   tune(
      "chaos",
      "Chaos",
      Origin::Web("9f67ccdbb9e9d03fc120192744fe1a5a"),
      APRIL_FOOLS,
   ),
   tune(
      "detune",
      "Detune",
      Origin::Web("b4d53caf787b3f6ea7b21fd172708629"),
      None,
   ),
];

/// Which way a call goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Way {
   Incoming,
   Outgoing,
}

impl Way {
   pub const BOTH: [Self; 2] = [Self::Incoming, Self::Outgoing];

   /// Starts the way's settings and file names.
   pub const fn key(self) -> &'static str {
      match self {
         Self::Incoming => "incoming",
         Self::Outgoing => "outgoing",
      }
   }

   pub const fn tunes(self) -> &'static [Tune] {
      match self {
         Self::Incoming => INCOMING,
         Self::Outgoing => OUTGOING,
      }
   }

   /// Every sound Discord may play for such a call, which depends on the date
   /// and on luck.
   pub const fn played(self) -> &'static [&'static str] {
      match self {
         Self::Incoming => {
            &[
               "call_ringing",
               "call_ringing_beat",
               "call_ringing_snow_halation",
               "call_ringing_snowsgiving",
               "halloween_call_ringing",
               "winter_call_ringing",
            ]
         },
         Self::Outgoing => {
            &[
               "call_calling",
               "halloween_call_calling",
               "winter_call_calling",
            ]
         },
      }
   }

   pub fn tune(self, id: &str) -> Option<&'static Tune> {
      self.tunes().iter().find(|tune| tune.id == id)
   }

   /// The name `tune`'s file is kept under.
   pub fn file(self, tune: &Tune) -> String {
      format!("{} {}.mp3", self.key(), tune.id)
   }
}

/// The season of a date.
pub const fn season(month: u32, day: u32) -> Option<Season> {
   match (month, day) {
      (10, 15..) | (11, 1) => HALLOWEEN,
      (12, _) | (1, ..=6) => WINTER,
      (4, 1) => APRIL_FOOLS,
      _ => None,
   }
}

/// Month and day of a count of days since 1970-01-01.
pub fn date(days: i64) -> (u32, u32) {
   let of_era = (days + 719_468).rem_euclid(146_097);
   let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
   let of_year = of_era - (365 * year + year / 4 - year / 100);
   // Counted from March.
   let from_march = (5 * of_year + 2) / 153;
   let day = of_year - (153 * from_march + 2) / 5 + 1;
   let month = if from_march < 10 {
      from_march + 3
   } else {
      from_march - 9
   };
   (
      u32::try_from(month).unwrap_or(1),
      u32::try_from(day).unwrap_or(1),
   )
}

/// How the tune for a call is chosen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
   /// Left to Discord.
   Discord,
   Shuffle,
   Season,
   Tune(String),
}

impl Choice {
   pub const DISCORD: &str = "discord";
   pub const SHUFFLE: &str = "shuffle";
   pub const SEASON: &str = "season";

   pub fn read(value: &str) -> Self {
      match value {
         Self::DISCORD => Self::Discord,
         Self::SHUFFLE => Self::Shuffle,
         Self::SEASON => Self::Season,
         id => Self::Tune(id.to_owned()),
      }
   }
}

/// The tunes one of which plays next. `can_play` is false for tunes this
/// Discord doesn't have.
pub fn candidates(
   way: Way,
   choice: &Choice,
   shuffled: &[String],
   now: Option<Season>,
   can_play: impl Fn(&Tune) -> bool,
) -> Vec<&'static Tune> {
   let wanted = |tune: &Tune| {
      match choice {
         Choice::Discord => false,
         Choice::Shuffle => shuffled.iter().any(|id| id == tune.id),
         Choice::Season if now.is_some() => tune.season == now,
         Choice::Season => tune.id == CLASSIC,
         Choice::Tune(id) => tune.id == id,
      }
   };
   way.tunes()
      .iter()
      .filter(|tune| wanted(tune) && can_play(tune))
      .collect()
}

/// One of `tunes` by `luck`, another than `last` when there is one.
pub fn pick(tunes: &[&'static Tune], last: Option<&str>, luck: u64) -> Option<&'static Tune> {
   let fresh = tunes
      .iter()
      .filter(|tune| Some(tune.id) != last)
      .collect::<Vec<_>>();
   let count = u64::try_from(fresh.len()).ok().filter(|&count| count > 0);
   match count {
      Some(count) => {
         fresh
            .get(usize::try_from(luck % count).ok()?)
            .map(|tune| **tune)
      },
      None => tunes.first().copied(),
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   fn ids(way: Way, choice: &Choice, shuffled: &[&str], now: Option<Season>) -> Vec<&'static str> {
      let shuffled = shuffled.iter().map(|&id| id.to_owned()).collect::<Vec<_>>();
      candidates(way, choice, &shuffled, now, |_| true)
         .iter()
         .map(|tune| tune.id)
         .collect()
   }

   #[test]
   fn every_tune_is_listed_once() {
      for way in Way::BOTH {
         for (at, tune) in way.tunes().iter().enumerate() {
            let rest = &way.tunes()[at + 1..];
            assert!(rest.iter().all(|other| other.id != tune.id), "{}", tune.id);
            assert!(
               rest.iter().all(|other| other.from != tune.from),
               "{}",
               tune.id
            );
            assert!(tune.label.len() <= 21, "{}", tune.label);
            if let Origin::Discord(name) = tune.from {
               assert!(way.played().contains(&name), "{name}");
            }
         }
         assert!(way.tune(CLASSIC).is_some());
      }
   }

   #[test]
   fn dates_fall_in_their_seasons() {
      assert_eq!(date(0), (1, 1));
      assert_eq!(date(19_782), (2, 29));
      assert_eq!(date(20_810), (12, 23));
      assert_eq!(season(12, 23), Some(Season::Winter));
      assert_eq!(season(1, 6), Some(Season::Winter));
      assert_eq!(season(1, 7), None);
      assert_eq!(season(10, 14), None);
      assert_eq!(season(10, 31), Some(Season::Halloween));
      assert_eq!(season(11, 2), None);
      assert_eq!(season(4, 1), Some(Season::AprilFools));
   }

   #[test]
   fn a_choice_narrows_the_tunes() {
      let way = Way::Incoming;
      assert_eq!(ids(way, &Choice::Discord, &["remix"], None), [""; 0]);
      assert_eq!(ids(way, &Choice::read("chaos"), &[], None), ["chaos"]);
      assert_eq!(ids(way, &Choice::read("gone"), &[], None), [""; 0]);
      assert_eq!(ids(way, &Choice::Shuffle, &["yachty", "remix"], None), [
         "remix", "yachty"
      ]);
      assert_eq!(ids(way, &Choice::Season, &[], None), [CLASSIC]);
      assert_eq!(
         ids(Way::Outgoing, &Choice::Season, &[], Some(Season::Winter)),
         ["winter", "snowsgiving-2022", "snowsgiving-2021"]
      );
   }

   #[test]
   fn the_same_tune_never_plays_twice_in_a_row() {
      let two = [&INCOMING[0], &INCOMING[1]];
      for luck in 0..10 {
         assert_eq!(pick(&two, Some("classic"), luck), Some(&INCOMING[1]));
      }
      assert_eq!(pick(&two[..1], Some("classic"), 3), Some(&INCOMING[0]));
      assert_eq!(pick(&[], None, 3), None);
   }
}
