use std::{
   cell::RefCell,
   collections::{
      HashMap,
      HashSet,
      VecDeque,
   },
};

use sunbird::plugin::{
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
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
   ui::UiError,
};
use sunbird_sdk::{
   Event,
   PresenceKind,
   PresenceOp,
   ProfileKind,
   ProfileOp,
   Surface,
};

const PROFILE: u32 = 1;
const LOAD: u32 = 2;
const PRESENCE: u32 = 3;
const READY: u32 = 4;
const MONTHS: [&str; 12] = [
   "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
/// Role names shown before the rest fold into "+N", as the original does.
const ROLES_SHOWN: usize = 2;
const KEPT: usize = 1024;
/// How many servers one request takes.
const GUILDS_ASKED: usize = 100;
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
   /// The members asked for since the account last connected.
   asked: HashSet<Key>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
   static CONNECTS: RefCell<Option<Subscription>> = const { RefCell::new(None) };
   static LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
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

/// The roles of `guild` as Discord has them: in the server, or on newer
/// builds in a table of their own.
async fn server_roles(guild: u64) -> Result<Vec<Value>, String> {
   let server = document(
      "SELECT CAST(v AS TEXT) FROM guilds WHERE k = ? LIMIT 1",
      format!("{guild:020}"),
   )
   .await?;
   let kept = server
      .and_then(|server| server.get("roles"))
      .map(|roles| roles.items())
      .unwrap_or_default();
   if !kept.is_empty() {
      return Ok(kept);
   }
   let Ok(rows) = sql(
      "SELECT CAST(v AS TEXT) FROM roles WHERE k > ? AND k < ?".to_owned(),
      vec![format!("{guild:020}:"), format!("{guild:020};")],
   )
   .await
   else {
      return Ok(Vec::new());
   };
   Ok(rows
      .rows
      .iter()
      .filter_map(|row| {
         match row.first()? {
            Cell::Text(text) => Value::parse(text),
            Cell::Blob(bytes) => Value::parse(std::str::from_utf8(bytes).ok()?),
            _ => None,
         }
      })
      .collect())
}

/// Those of a server's `roles` that `held` names, highest first.
fn roles(roles: &[Value], held: &[u64]) -> Vec<Role> {
   let mut found = roles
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

/// The member `user` is in `guild`, if Discord has them here.
async fn stored_member((user, guild): Key) -> Result<Option<Value>, String> {
   document(
      "SELECT CAST(v AS TEXT) FROM members WHERE k = ? LIMIT 1",
      format!("{guild:020}:{user:020}"),
   )
   .await
}

/// The line for `member` of `guild`, empty without a date or role to show.
async fn member_line(guild: u64, member: &Value) -> Result<String, String> {
   let held = member
      .get("roles")
      .map(|roles| roles.items())
      .unwrap_or_default()
      .iter()
      .filter_map(Value::unsigned)
      .collect::<Vec<_>>();
   let date = member
      .get("joined_at")
      .and_then(|at| at.text())
      .and_then(|at| joined_date(&at));
   let roles = roles(&server_roles(guild).await?, &held);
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

/// Keeps the line of `key`, and has the profile ask again if it changed.
fn keep(key: Key, line: String) {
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

/// Reads the queued lines, and asks for the members Discord lacks, each once.
async fn load() {
   let mut missing = HashMap::<u64, Vec<u64>>::new();
   while let Some(key) = STATE.with_borrow_mut(|state| state.queue.pop_front()) {
      let line = match stored_member(key).await {
         Ok(Some(member)) => member_line(key.1, &member).await,
         Ok(None) => {
            if STATE.with_borrow_mut(|state| state.asked.insert(key)) {
               missing.entry(key.0).or_default().push(key.1);
            }
            // One that was answered since stays, stored or not.
            let known = STATE.with_borrow(|state| state.lines.get(&key).cloned());
            Ok(known.map(|(line, _)| line).unwrap_or_default())
         },
         Err(err) => Err(err),
      };
      match line {
         Ok(line) => keep(key, line),
         // What was known stays, and is read again when next asked for.
         Err(err) => {
            write(
               Level::Warn,
               &format!("member {} in {}: {err}", key.0, key.1),
            );
         },
      }
   }
   for (user, guilds) in missing {
      for guilds in guilds.chunks(GUILDS_ASKED) {
         let list = guilds
            .iter()
            .map(|guild| format!("\"{guild}\""))
            .collect::<Vec<_>>()
            .join(",");
         let asked = call(
            Surface::Presence.name(),
            PresenceOp::RequestMembers.name(),
            &format!("{{\"guilds\":[{list}],\"user_ids\":[\"{user}\"]}}"),
         );
         // Older hosts take no requests, and the line stays away there. Without
         // a connection it is asked for again.
         if matches!(asked, Err(UiError::Failed)) {
            STATE.with_borrow_mut(|state| {
               state.asked.retain(|(who, guild)| *who != user || !guilds.contains(guild));
            });
         }
      }
   }
}

/// Draws the lines of the members a request was answered with.
async fn answered(payload: &Value) {
   let Some(guild) = payload.get("guild").and_then(|id| id.unsigned()) else {
      return;
   };
   for member in payload.get("members").map(|list| list.items()).unwrap_or_default() {
      let user = member.get("user").and_then(|user| user.get("id"));
      let Some(user) = user.and_then(|id| id.unsigned()) else {
         continue;
      };
      let key = (user, guild);
      if !STATE.with_borrow(|state| state.asked.contains(&key)) {
         continue;
      }
      if let Ok(line) = member_line(guild, &member).await {
         keep(key, line);
      }
   }
}

struct BetterMutualServers;

#[sunbird_sdk::plugin(
   grants: [gateway, surfaces],
   platform: "desktop",
   description: "Shows roles and join dates in the Mutual Servers list.",
   version: "1.1.0",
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
      let chunks = listen(
         PRESENCE,
         Surface::Presence.name(),
         PresenceKind::MembersChunk.name(),
         "null",
      );
      LISTENERS.set(std::iter::once(listener).chain(chunks).collect());
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      CONNECTS.set(subscribe(READY, Event::Ready.name(), all).ok());
      Ok(())
   }

   fn surface_filter(_tag: u32, _area: String, _kind: String, payload: String) -> Option<String> {
      let payload = Value::parse(&payload)?;
      let id = |key| payload.get(key)?.unsigned();
      answer((id("user")?, id("guild")?))
   }

   async fn surface_event(tag: u32, _area: String, _kind: String, payload: String) {
      if tag == PRESENCE
         && let Some(payload) = Value::parse(&payload)
      {
         answered(&payload).await;
      }
   }

   async fn gateway_event(_tag: u32, _payload: &Payload) {
      STATE.with_borrow_mut(|state| state.asked.clear());
   }

   async fn deferred(tag: u32, _id: u64) {
      if tag == LOAD {
         load().await;
      }
   }
}
