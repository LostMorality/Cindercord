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

/// `2023-04-01T…` as "Apr 1, 2023".
fn joined_date(iso: &str) -> Option<String> {
   let year = iso.get(..4)?;
   let month = iso.get(5..7)?.parse::<usize>().ok()?;
   let day = iso.get(8..10)?.parse::<u32>().ok()?;
   Some(format!(
      "{} {day}, {year}",
      MONTHS.get(month.checked_sub(1)?)?
   ))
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
   found.sort_by_key(|role| std::cmp::Reverse(role.position));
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
   description: "Shows when someone joined and their top roles under each server in a profile's mutual servers",
   version: "1.0.0",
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
