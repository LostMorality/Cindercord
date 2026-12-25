use std::{
   cell::RefCell,
   collections::{
      HashMap,
      VecDeque,
   },
};

use sunbird::plugin::{
   host::{
      defer,
      local_offset,
      now,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   stores::{
      Cell,
      sql,
   },
   surfaces::{
      Listener,
      call,
      listen,
   },
};
use sunbird_sdk::{
   ProfileKind,
   ProfileOp,
   Surface,
};

const PROFILE: u32 = 1;
const LOAD: u32 = 2;
const MONTHS: [&str; 12] = [
   "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
/// Role names shown before the rest fold into "+N", as the original does.
const ROLES_SHOWN: usize = 2;
const KEPT: usize = 1024;
/// How long a line is answered before the member is read again.
const FRESH_MS: u64 = 20_000;

/// A user and a server.
type Key = (u64, u64);

#[derive(Default)]
struct State {
   /// Each line, empty for someone Discord has no member for, and when it was
   /// read.
   lines: HashMap<Key, (String, u64)>,
   queue: VecDeque<Key>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
   static LISTENER: RefCell<Option<Listener>> = const { RefCell::new(None) };
}

/// `text` as a JSON string.
fn quote(text: &str) -> String {
   let mut out = String::with_capacity(text.len() + 2);
   out.push('"');
   for c in text.chars() {
      match c {
         '"' => out.push_str("\\\""),
         '\\' => out.push_str("\\\\"),
         c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
         c => out.push(c),
      }
   }
   out.push('"');
   out
}

/// Days since the Unix epoch of a date, and the date of such days, by Howard
/// Hinnant's calendar algorithms.
fn day_of(year: i64, month: i64, day: i64) -> i64 {
   let year = year - i64::from(month <= 2);
   let era = year.div_euclid(400);
   let of_era = year.rem_euclid(400);
   let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
   era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

fn date_of(day: i64) -> (i64, i64, i64) {
   let days = day + 719_468;
   let era = days.div_euclid(146_097);
   let of_era = days.rem_euclid(146_097);
   let year = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
   let of_year = of_era - (365 * year + year / 4 - year / 100);
   let month = (5 * of_year + 2) / 153;
   let of_month = of_year - (153 * month + 2) / 5 + 1;
   let month = if month < 10 { month + 3 } else { month - 9 };
   (year + era * 400 + i64::from(month <= 2), month, of_month)
}

/// `2023-04-01T12:30:00…` as "Apr 1, 2023", the day it was where the user is.
fn joined_date(iso: &str) -> Option<String> {
   let part = |from: usize, to: usize| iso.get(from..to)?.parse::<i64>().ok();
   let clock = |from, to| part(from, to).unwrap_or(0);
   let at = day_of(part(0, 4)?, part(5, 7)?, part(8, 10)?) * 86_400
      + clock(11, 13) * 3_600
      + clock(14, 16) * 60
      + clock(17, 19);
   let offset = u64::try_from(at * 1_000)
      .ok()
      .and_then(local_offset)
      .unwrap_or(0);
   let (year, month, day) = date_of((at + i64::from(offset)).div_euclid(86_400));
   let month = MONTHS.get(usize::try_from(month - 1).ok()?)?;
   Some(format!("{month} {day}, {year}"))
}

/// `names` as English lists them: "a", "a and b", "a, b, and c".
fn joined(names: &[&str]) -> String {
   match names {
      [] => String::new(),
      [one] => (*one).to_owned(),
      [one, two] => format!("{one} and {two}"),
      [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
   }
}

/// The first row's JSON document.
async fn document(query: &str, key: String) -> Result<Option<Value>, String> {
   let rows = sql(query.to_owned(), vec![key]).await?;
   let text = match rows.rows.first().and_then(|row| row.first()) {
      Some(Cell::Text(text)) => text.clone(),
      Some(Cell::Blob(bytes)) => String::from_utf8_lossy(bytes).into_owned(),
      _ => return Ok(None),
   };
   Ok(Value::parse(&text))
}

struct Role {
   id:       u64,
   name:     String,
   color:    u64,
   position: i64,
}

/// The server's roles that `held` names, highest first.
fn roles(guild: &Value, held: &[u64]) -> Vec<Role> {
   let mut found = guild
      .get("roles")
      .map(|roles| roles.items())
      .unwrap_or_default()
      .iter()
      .filter(|role| {
         role
            .get("id")
            .and_then(|id| id.unsigned())
            .is_some_and(|id| held.contains(&id))
      })
      .map(|role| {
         Role {
            id:       role.get("id").and_then(|id| id.unsigned()).unwrap_or(0),
            name:     role
               .get("name")
               .and_then(|name| name.text())
               .unwrap_or_default(),
            color:    role
               .get("color")
               .and_then(|color| color.unsigned())
               .unwrap_or(0),
            position: role
               .get("position")
               .and_then(|at| at.integer())
               .unwrap_or(0),
         }
      })
      .collect::<Vec<_>>();
   found.sort_by_key(|role| (std::cmp::Reverse(role.position), role.id));
   found
}

/// The line's JSON, as the `server-rows` filter takes it.
fn line(date: Option<String>, roles: &[Role]) -> String {
   let mut fields = Vec::new();
   if let Some(date) = date {
      fields.push(format!("\"text\":{}", quote(&format!("Joined {date}"))));
   }
   let shown = roles
      .iter()
      .take(ROLES_SHOWN)
      .map(|role| {
         let color = if role.color == 0 {
            String::new()
         } else {
            format!(",\"color\":{}", role.color)
         };
         format!("{{\"name\":{}{color}}}", quote(&role.name))
      })
      .collect::<Vec<_>>();
   fields.push(format!("\"roles\":[{}]", shown.join(",")));
   if let Some(hidden) = roles.get(ROLES_SHOWN..).filter(|hidden| !hidden.is_empty()) {
      let names = hidden
         .iter()
         .map(|role| role.name.as_str())
         .collect::<Vec<_>>();
      fields.push(format!(
         "\"more\":{{\"text\":\"+{}\",\"tooltip\":{}}}",
         hidden.len(),
         quote(&joined(&names))
      ));
   }
   format!("[{{{}}}]", fields.join(","))
}

/// The line for `user` in `guild`, empty when Discord has no member here for
/// them.
async fn member_line((user, guild): Key) -> Result<String, String> {
   let member = document(
      "SELECT CAST(v AS TEXT) FROM members WHERE k = ? LIMIT 1",
      format!("{guild:020}:{user:020}"),
   )
   .await?;
   let Some(member) = member else {
      return Ok(String::new());
   };
   let held = member
      .get("roles")
      .map(|roles| roles.items())
      .unwrap_or_default()
      .iter()
      .filter_map(Value::unsigned)
      .collect::<Vec<_>>();
   let server = document(
      "SELECT CAST(v AS TEXT) FROM guilds WHERE k = ? LIMIT 1",
      format!("{guild:020}"),
   )
   .await?;
   let date = member
      .get("joined_at")
      .and_then(|at| at.text())
      .and_then(|at| joined_date(&at));
   let roles = server
      .map(|server| roles(&server, &held))
      .unwrap_or_default();
   if date.is_none() && roles.is_empty() {
      return Ok(String::new());
   }
   Ok(line(date, &roles))
}

/// What is known for `key`, reading the member when that is old.
fn answer(key: Key) -> Option<String> {
   STATE.with_borrow_mut(|state| {
      let known = state.lines.get(&key);
      let fresh = known.is_some_and(|(_, at)| now().saturating_sub(*at) < FRESH_MS);
      let line = known
         .map(|(line, _)| line.clone())
         .filter(|line| !line.is_empty());
      if !fresh && !state.queue.contains(&key) {
         state.queue.push_back(key);
         defer(LOAD, key.0);
      }
      line
   })
}

/// Reads the queued lines, then has the profile ask again if any changed.
async fn load() {
   while let Some(key) = STATE.with_borrow_mut(|state| state.queue.pop_front()) {
      let line = match member_line(key).await {
         Ok(line) => line,
         Err(err) => {
            write(
               Level::Warn,
               &format!("member {} in {}: {err}", key.0, key.1),
            );
            // What was known stays, and is read again when next asked for.
            continue;
         },
      };
      let changed = STATE.with_borrow_mut(|state| {
         if state.lines.len() >= KEPT {
            state.lines.clear();
         }
         let changed = state
            .lines
            .get(&key)
            .map_or(!line.is_empty(), |(before, _)| *before != line);
         state.lines.insert(key, (line, now()));
         changed
      });
      if changed {
         let _ = call(
            Surface::Profile.name(),
            ProfileOp::Refresh.name(),
            &format!("{{\"user\":\"{}\"}}", key.0),
         );
      }
   }
}

struct BetterMutualServers;

#[sunbird_sdk::plugin(
   grants: [gateway, surfaces],
   platform: "desktop",
   description: "Shows roles and join dates in the Mutual Servers list.",
   version: "1.0.2",
   author: "Cindercord",
)]
impl Plugin for BetterMutualServers {
   async fn init() -> Result<(), String> {
      let listener = listen(
         PROFILE,
         Surface::Profile.name(),
         ProfileKind::ServerRows.name(),
         "null",
      )
      .map_err(|err| format!("no line under mutual servers here: {}", err.name()))?;
      LISTENER.set(Some(listener));
      Ok(())
   }

   fn surface_filter(_tag: u32, _area: String, _kind: String, payload: String) -> Option<String> {
      let payload = Value::parse(&payload)?;
      let id = |key| payload.get(key)?.unsigned();
      answer((id("user")?, id("guild")?))
   }

   async fn deferred(tag: u32, _id: u64) {
      if tag == LOAD {
         load().await;
      }
   }
}
