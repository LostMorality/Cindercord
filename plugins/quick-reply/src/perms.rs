//! Whether the account may send messages in a channel, from Discord's cache.

use std::collections::HashMap;

use crate::{
   number,
   sunbird::plugin::{
      host::now,
      json::{
         Kind,
         Value,
      },
      stores::{
         Cell,
         sql,
      },
   },
};

const ADMINISTRATOR: u64 = 1 << 3;
const SEND_MESSAGES: u64 = 1 << 11;
const SEND_MESSAGES_IN_THREADS: u64 = 1 << 38;
/// Announcement, public and private threads.
const THREADS: [u64; 3] = [10, 11, 12];

/// `None` where the cache lacks what the answer needs.
pub async fn can_send(guild: u64, channel: u64, user: u64) -> Option<bool> {
   let held = permissions(user, guild, channel).await?;
   Some(held & SEND_MESSAGES != 0)
}

fn text(cell: Option<&Cell>) -> Option<String> {
   match cell? {
      Cell::Text(text) => Some(text.clone()),
      Cell::Blob(bytes) => String::from_utf8(bytes.clone()).ok(),
      _ => None,
   }
}

/// The rows of a query for `k` and the JSON in `v`.
async fn rows(query: &str, args: Vec<String>) -> Option<Vec<(String, Value)>> {
   let found = sql(query.to_owned(), args).await.ok()?;
   Some(
      found
         .rows
         .iter()
         .filter_map(|row| Some((text(row.first())?, Value::parse(&text(row.get(1))?)?)))
         .collect(),
   )
}

async fn cached(table: &str, key: String) -> Option<Value> {
   let query = format!("SELECT k, CAST(v AS TEXT) FROM {table} WHERE k = ? LIMIT 1");
   rows(&query, vec![key])
      .await?
      .into_iter()
      .next()
      .map(|(_, value)| value)
}

/// Discord's permission resolution: owner, then the roles, then the channel's
/// overwrites, or its parent's for a thread.
async fn permissions(user: u64, guild: u64, channel: u64) -> Option<u64> {
   let row = cached("channels", format!("{guild:020}:{channel:020}")).await?;
   let server = cached("guilds", format!("{guild:020}")).await?;
   let owner = server
      .get("properties")
      .and_then(|properties| number(&properties, "owner_id"))
      .or_else(|| number(&server, "owner_id"));
   if owner == Some(user) {
      return Some(u64::MAX);
   }
   let mut roles = server
      .get("roles")
      .map(|roles| roles.items())
      .unwrap_or_default()
      .iter()
      .filter_map(|role| Some((number(role, "id")?, number(role, "permissions")?)))
      .collect::<HashMap<_, _>>();
   if roles.is_empty() {
      // Newer builds keep roles in a table of their own.
      roles = rows(
         "SELECT k, CAST(v AS TEXT) FROM roles WHERE k > ? AND k < ?",
         vec![format!("{guild:020}:"), format!("{guild:020};")],
      )
      .await?
      .iter()
      .filter_map(|(key, role)| {
         Some((
            key.rsplit(':').next()?.parse::<u64>().ok()?,
            number(role, "permissions")?,
         ))
      })
      .collect();
   }
   let mut held = *roles.get(&guild)?;
   let member = cached("members", format!("{guild:020}:{user:020}")).await?;
   let mine = member
      .get("roles")
      .map(|roles| roles.items())
      .unwrap_or_default()
      .iter()
      .filter_map(Value::unsigned)
      .collect::<Vec<_>>();
   for role in &mine {
      held |= roles.get(role).copied().unwrap_or(0);
   }
   if held & ADMINISTRATOR != 0 {
      return Some(u64::MAX);
   }

   let timed_out = member
      .get("communication_disabled_until")
      .and_then(|until| iso_millis(&until.text()?))
      .is_some_and(|until| until > now());
   if timed_out {
      return Some(0);
   }

   let thread = number(&row, "type").is_some_and(|kind| THREADS.contains(&kind));
   let (row, place) = if thread {
      let parent = number(&row, "parent_id")?;
      (
         cached("channels", format!("{guild:020}:{parent:020}")).await?,
         parent,
      )
   } else {
      (row, channel)
   };
   for (allow, deny) in layers(&overwrites(guild, place, &row).await, user, guild, &mine) {
      held = held & !deny | allow;
   }
   if thread {
      held = if held & SEND_MESSAGES_IN_THREADS == 0 {
         held & !SEND_MESSAGES
      } else {
         held | SEND_MESSAGES
      };
   }
   Some(held)
}

async fn overwrites(guild: u64, channel: u64, row: &Value) -> Vec<Value> {
   if let Some(list) = row
      .get("permission_overwrites")
      .filter(|list| list.kind() == Kind::Array)
   {
      return list.items();
   }
   // The cache may keep them in their own table rather than on the channel.
   cached("channel_overwrites", format!("{guild:020}:{channel:020}"))
      .await
      .map(|row| row.get("permission_overwrites").unwrap_or(row).items())
      .unwrap_or_default()
}

/// What `overwrites` allow and deny everyone, the account's roles and the
/// account itself, in the order they apply.
fn layers(overwrites: &[Value], user: u64, guild: u64, mine: &[u64]) -> [(u64, u64); 3] {
   let mut layers = [(0, 0); 3];
   for one in overwrites {
      let Some(id) = number(one, "id") else {
         continue;
      };
      let layer = if id == guild {
         0
      } else if id == user {
         2
      } else if mine.contains(&id) {
         1
      } else {
         continue;
      };
      layers[layer].0 |= number(one, "allow").unwrap_or(0);
      layers[layer].1 |= number(one, "deny").unwrap_or(0);
   }
   layers
}

fn iso_millis(text: &str) -> Option<u64> {
   if text.len() < 19 {
      return None;
   }
   let year: i64 = text.get(0..4)?.parse().ok()?;
   let month: i64 = text.get(5..7)?.parse().ok()?;
   let day: i64 = text.get(8..10)?.parse().ok()?;
   let hour: i64 = text.get(11..13)?.parse().ok()?;
   let minute: i64 = text.get(14..16)?.parse().ok()?;
   let second: i64 = text.get(17..19)?.parse().ok()?;
   let millis = text
      .get(19..)
      .and_then(|rest| rest.strip_prefix('.'))
      .map_or(0, |fraction| {
         fraction
            .bytes()
            .take_while(u8::is_ascii_digit)
            .chain(std::iter::repeat(b'0'))
            .take(3)
            .fold(0, |value, digit| value * 10 + i64::from(digit - b'0'))
      });
   let offset: i64 = if matches!(text.chars().last(), Some('Z' | 'z')) {
      0
   } else if let Some(pos) = text.rfind(['+', '-']).filter(|pos| *pos > 10) {
      let sign: i64 = if text.as_bytes()[pos] == b'-' { -1 } else { 1 };
      let hours: i64 = text.get(pos + 1..pos + 3)?.parse().ok()?;
      let minutes: i64 = text.get(pos + 4..pos + 6)?.parse().ok()?;
      sign * (hours * 3600 + minutes * 60)
   } else {
      0
   };
   let days = unix_days(year, month, day)?;
   let seconds = days * 86_400 + hour * 3600 + minute * 60 + second - offset;
   u64::try_from(seconds * 1000 + millis).ok()
}

fn unix_days(year: i64, month: i64, day: i64) -> Option<i64> {
   if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
      return None;
   }
   let shift = (14 - month) / 12;
   let years = year + 4800 - shift;
   let months = month + 12 * shift - 3;
   let julian =
      day + (153 * months + 2) / 5 + 365 * years + years / 4 - years / 100 + years / 400 - 32045;
   Some(julian - 2_440_588)
}
