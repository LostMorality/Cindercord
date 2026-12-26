//! A quest as Discord sends it, with Questify's rules for its status, its filters and its order.

use std::cmp::{
   Ordering,
   Reverse,
};

use crate::sunbird::plugin::json::Value;

pub fn field(value: &Value, path: &[&str]) -> Option<Value> {
   let (first, rest) = path.split_first()?;
   let next = value.get(first)?;
   if rest.is_empty() {
      Some(next)
   } else {
      field(&next, rest)
   }
}

pub fn text(value: &Value, path: &[&str]) -> Option<String> {
   field(value, path)?.text().filter(|text| !text.is_empty())
}

/// Days since 1970-01-01 of a proleptic Gregorian date.
const fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
   let year = if month <= 2 { year - 1 } else { year };
   let era = year.div_euclid(400);
   let yoe = year - era * 400;
   let mp = (month + 9) % 12;
   let doy = (153 * mp + 2) / 5 + day - 1;
   let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
   era * 146_097 + doe - 719_468
}

/// Milliseconds since the epoch of an ISO 8601 time like
/// `2026-12-11T10:00:00.000000+00:00`.
pub fn parse_iso(text: &str) -> Option<u64> {
   let num = |range: std::ops::Range<usize>| -> Option<i64> {
      let part = text.get(range)?;
      part
         .bytes()
         .all(|byte| byte.is_ascii_digit())
         .then(|| part.parse().ok())?
   };
   let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
   let (hour, minute, second) = (num(11..13)?, num(14..16)?, num(17..19)?);
   let mut rest = text.get(19..)?;
   if let Some(fraction) = rest.strip_prefix('.') {
      let digits = fraction.bytes().take_while(u8::is_ascii_digit).count();
      rest = &fraction[digits..];
   }
   let offset = match rest.as_bytes().first() {
      None | Some(b'Z' | b'z') => 0,
      Some(sign @ (b'+' | b'-')) => {
         let hours: i64 = rest.get(1..3)?.parse().ok()?;
         let minutes: i64 = rest.get(4..6).or_else(|| rest.get(3..5))?.parse().ok()?;
         let total = (hours * 60 + minutes) * 60;
         if *sign == b'-' { -total } else { total }
      },
      _ => return None,
   };
   let seconds =
      days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second - offset;
   u64::try_from(seconds).ok()?.checked_mul(1000)
}

/// The groups the quests page is sorted by.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
   Unclaimed,
   Claimed,
   Ignored,
   Expired,
}

impl Status {
   /// In the original's default order.
   pub const ALL: [Self; 4] = [Self::Unclaimed, Self::Claimed, Self::Ignored, Self::Expired];

   pub const fn name(self) -> &'static str {
      match self {
         Self::Unclaimed => "Unclaimed",
         Self::Claimed => "Claimed",
         Self::Ignored => "Ignored",
         Self::Expired => "Expired",
      }
   }
}

/// How the quests of one status are ordered.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Subsort {
   RecentAsc,
   RecentDesc,
   ExpiringAsc,
   ExpiringDesc,
   ClaimedAsc,
   ClaimedDesc,
}

impl Subsort {
   const ALL: [Self; 6] = [
      Self::RecentAsc,
      Self::RecentDesc,
      Self::ExpiringAsc,
      Self::ExpiringDesc,
      Self::ClaimedAsc,
      Self::ClaimedDesc,
   ];

   /// The original's saved value.
   pub const fn value(self) -> &'static str {
      match self {
         Self::RecentAsc => "Recent ASC",
         Self::RecentDesc => "Recent DESC",
         Self::ExpiringAsc => "Expiring ASC",
         Self::ExpiringDesc => "Expiring DESC",
         Self::ClaimedAsc => "Claimed ASC",
         Self::ClaimedDesc => "Claimed DESC",
      }
   }

   pub fn parse(value: &str) -> Option<Self> {
      Self::ALL.into_iter().find(|sort| sort.value() == value)
   }

   fn compare(self, a: &Quest, b: &Quest) -> Ordering {
      match self {
         Self::RecentAsc => a.starts.cmp(&b.starts),
         Self::RecentDesc => b.starts.cmp(&a.starts),
         Self::ExpiringAsc => a.expires.cmp(&b.expires),
         Self::ExpiringDesc => b.expires.cmp(&a.expires),
         Self::ClaimedAsc => a.claimed_at.cmp(&b.claimed_at),
         Self::ClaimedDesc => Reverse(a.claimed_at).cmp(&Reverse(b.claimed_at)),
      }
   }
}

#[derive(Clone, Default)]
pub struct Quest {
   pub id:         String,
   pub name:       String,
   title:          String,
   publisher:      String,
   starts:         u64,
   expires:        u64,
   rewards:        Vec<u64>,
   tasks:          Vec<String>,
   /// Every task has to be done rather than any one of them.
   every_task:     bool,
   pub completed:  bool,
   pub claimed:    bool,
   claimed_at:     u64,
   accepted:       bool,
   progress:       bool,
}

impl Quest {
   /// `None` without an id. Anything else missing counts as not there.
   pub fn parse(json: &Value) -> Option<Self> {
      let message = |name: &str| text(json, &["config", "messages", name]);
      let time = |path: &[&str]| text(json, path).and_then(|at| parse_iso(&at));
      let id = text(json, &["id"])?;
      let tasks = field(json, &["config", "task_config_v2", "tasks"])
         .map(|tasks| {
            tasks
               .entries()
               .into_iter()
               .map(|(name, task)| text(&task, &["type"]).unwrap_or(name))
               .collect()
         })
         .unwrap_or_default();
      let rewards = field(json, &["config", "rewards_config", "rewards"])
         .map(|rewards| {
            rewards
               .items()
               .iter()
               .filter_map(|reward| reward.get("type")?.unsigned())
               .collect()
         })
         .unwrap_or_default();
      let watched = field(json, &["user_status", "stream_progress_seconds"])
         .and_then(|seconds| seconds.number())
         .is_some_and(|seconds| seconds > 0.0);
      let stepped = field(json, &["user_status", "progress"]).is_some_and(|progress| {
         progress.entries().iter().any(|(_, task)| {
            text(task, &["completed_at"]).is_some()
               || task
                  .get("value")
                  .and_then(|value| value.number())
                  .is_some_and(|value| value > 0.0)
         })
      });
      let claimed_at = text(json, &["user_status", "claimed_at"]);
      Some(Self {
         accepted: text(json, &["user_status", "enrolled_at"]).is_some(),
         name: message("quest_name").unwrap_or_else(|| id.clone()),
         id,
         title: message("game_title").unwrap_or_default().to_lowercase(),
         publisher: message("game_publisher").unwrap_or_default().to_lowercase(),
         starts: time(&["config", "starts_at"]).unwrap_or(0),
         expires: time(&["config", "expires_at"]).unwrap_or(u64::MAX),
         rewards,
         tasks,
         every_task: text(json, &["config", "task_config_v2", "join_operator"])
            .is_some_and(|operator| operator == "and"),
         completed: text(json, &["user_status", "completed_at"]).is_some(),
         claimed: claimed_at.is_some(),
         claimed_at: claimed_at.and_then(|at| parse_iso(&at)).unwrap_or(0),
         progress: watched || stepped,
      })
   }

   /// Whether it is accepted and can still be finished or claimed, as the quest
   /// above the account panel is.
   pub const fn in_panel(&self, now: u64) -> bool {
      self.accepted && !self.claimed && (self.completed || self.expires > now)
   }

   pub fn status(&self, ignored: &[String], now: u64) -> Status {
      let expired = self.expires <= now;
      if self.claimed {
         Status::Claimed
      } else if (!expired || self.completed) && ignored.contains(&self.id) {
         Status::Ignored
      } else if self.completed || !expired {
         Status::Unclaimed
      } else {
         Status::Expired
      }
   }

   /// Quests the user already worked on are never filtered.
   const fn exempt(&self) -> bool {
      self.completed || self.claimed || self.progress
   }
}

/// Quests to leave out, by what they give and ask for or by words in their name, game or
/// publisher.
#[derive(Default)]
pub struct Filter {
   combinations: Vec<String>,
   terms:        Vec<(Field, String)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Field {
   All,
   Name,
   Title,
   Publisher,
}

impl Field {
   fn from_prefix(prefix: &str) -> Option<Self> {
      match prefix {
         "name" | "quest" => Some(Self::Name),
         "game" | "title" => Some(Self::Title),
         "pub" | "publisher" => Some(Self::Publisher),
         _ => None,
      }
   }
}

/// Splits `name:foo, bar` into the terms to look for.
fn parse_terms(raw: &str) -> Vec<(Field, String)> {
   raw.split(',')
      .filter_map(|entry| {
         let entry = entry.trim().to_lowercase();
         let prefixed = entry
            .split_once(':')
            .and_then(|(prefix, value)| Some((Field::from_prefix(prefix)?, value.trim().to_owned())));
         let (field, value) = prefixed.unwrap_or((Field::All, entry));
         (!value.is_empty()).then_some((field, value))
      })
      .collect()
}

/// The saved value of a reward and task pair.
pub fn combination(reward: u64, task: &str) -> String {
   format!("{reward}:{task}")
}

impl Filter {
   pub fn new(combinations: Vec<String>, terms: &str) -> Self {
      Self {
         combinations,
         terms: parse_terms(terms),
      }
   }

   pub fn matches(&self, quest: &Quest) -> bool {
      !quest.exempt() && (self.matches_combinations(quest) || self.matches_terms(quest))
   }

   fn matches_combinations(&self, quest: &Quest) -> bool {
      if self.combinations.is_empty() || quest.rewards.is_empty() || quest.tasks.is_empty() {
         return false;
      }
      quest.rewards.iter().all(|&reward| {
         let picked = |task: &String| self.combinations.contains(&combination(reward, task));
         if quest.every_task {
            quest.tasks.iter().any(picked)
         } else {
            quest.tasks.iter().all(picked)
         }
      })
   }

   fn matches_terms(&self, quest: &Quest) -> bool {
      let name = quest.name.to_lowercase();
      self.terms.iter().any(|(field, value)| {
         let value = value.as_str();
         match field {
            Field::All => {
               name.contains(value)
                  || quest.title.contains(value)
                  || quest.publisher.contains(value)
            },
            Field::Name => name.contains(value),
            Field::Title => quest.title.contains(value),
            Field::Publisher => quest.publisher.contains(value),
         }
      })
   }
}

/// One status on the quests page: its place is its place in the list given to `arrange`.
#[derive(Clone, Copy)]
pub struct Group {
   pub status:  Status,
   pub hidden:  bool,
   pub subsort: Subsort,
}

/// Where each quest goes on the quests page, as indexes into `quests`.
pub fn arrange(
   quests: &[Quest],
   groups: &[Group],
   hide: &Filter,
   ignored: &[String],
   now: u64,
) -> Vec<usize> {
   let mut order = Vec::with_capacity(quests.len());
   for group in groups.iter().filter(|group| !group.hidden) {
      let mut members = quests
         .iter()
         .enumerate()
         .filter(|(_, quest)| quest.status(ignored, now) == group.status && !hide.matches(quest))
         .collect::<Vec<_>>();
      members.sort_by(|(_, a), (_, b)| {
         // Quests to go and claim stay below the ones still to do.
         let done = if group.status == Status::Unclaimed {
            a.completed.cmp(&b.completed)
         } else {
            Ordering::Equal
         };
         done.then_with(|| group.subsort.compare(a, b))
      });
      order.extend(members.into_iter().map(|(index, _)| index));
   }
   order
}
