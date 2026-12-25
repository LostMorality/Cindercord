//! What the row needs of each server: its features, who owns it, its roles'
//! permissions and the account's own roles.

use std::collections::HashMap;

use crate::sunbird::plugin::{
   json::{
      Kind,
      Value,
   },
   stores::{
      Cell,
      sql,
   },
};

const ADMINISTRATOR: u64 = 1 << 3;
const MANAGE_ROLES: u64 = 1 << 28;
const PAUSED: &str = "INVITES_DISABLED";

pub struct Server {
   owner:     u64,
   features:  Vec<String>,
   roles:     HashMap<u64, u64>,
   mine:      Vec<u64>,
   /// When the account's timeout ends, in milliseconds since the Unix epoch.
   timed_out: u64,
   /// Its parts may be out of date, or the account's own member is unknown.
   stale:     bool,
}

/// What the gateway told of a server before the rest of it was read. The cache
/// can still hold the older list, and pausing sends the whole list back.
#[derive(Default)]
struct News {
   owner:    Option<u64>,
   features: Option<Vec<String>>,
}

#[derive(Default)]
pub struct Servers {
   known: HashMap<u64, Server>,
   news:  HashMap<u64, News>,
}

fn number(value: &Value, key: &str) -> Option<u64> {
   value.get(key)?.unsigned()
}

fn list(value: &Value) -> Vec<Value> {
   match value.kind() {
      Kind::Array => value.items(),
      Kind::Object => value.entries().into_iter().map(|(_, item)| item).collect(),
      _ => Vec::new(),
   }
}

/// `key` of a server, which newer sessions keep under `properties`.
fn property(server: &Value, key: &str) -> Option<Value> {
   server
      .get("properties")
      .and_then(|properties| properties.get(key))
      .or_else(|| server.get(key))
}

fn owner(server: &Value) -> Option<u64> {
   property(server, "owner_id")?.unsigned()
}

/// Every feature or `None`, since pausing sends the whole list back.
fn features(server: &Value) -> Option<Vec<String>> {
   let found = property(server, "features").filter(|found| found.kind() == Kind::Array)?;
   found.items().iter().map(Value::text).collect()
}

fn role(value: &Value) -> Option<(u64, u64)> {
   Some((number(value, "id")?, number(value, "permissions")?))
}

fn roles(server: &Value) -> Option<HashMap<u64, u64>> {
   let found: HashMap<_, _> = list(&server.get("roles")?).iter().filter_map(role).collect();
   (!found.is_empty()).then_some(found)
}

/// Milliseconds since the Unix epoch of a time like
/// `2026-01-02T03:04:05.678000+00:00`, which Discord sends in UTC.
fn millis(text: &str) -> Option<u64> {
   let part = |from: usize, to: usize| text.get(from..to)?.parse::<u64>().ok();
   let (year, month, day) = (part(0, 4)?, part(5, 7)?, part(8, 10)?);
   if year < 1970 || !(1..=12).contains(&month) || day == 0 {
      return None;
   }
   // Counted from March, so a leap day ends its year.
   let (year, month) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
   let days = (365 * year + year / 4 - year / 100 + year / 400 + (153 * month + 2) / 5 + day)
      .checked_sub(719_469)?;
   let seconds = days * 86_400 + part(11, 13)? * 3_600 + part(14, 16)? * 60 + part(17, 19)?;
   Some(seconds * 1_000)
}

fn is_member(json: &Value, user: Option<u64>) -> bool {
   user.is_some()
      && json
         .get("user")
         .and_then(|user| number(&user, "id"))
         .or_else(|| number(json, "user_id"))
         == user
}

impl News {
   fn put(self, server: &mut Server) {
      server.owner = self.owner.unwrap_or(server.owner);
      if let Some(features) = self.features {
         server.features = features;
      }
   }
}

impl Server {
   /// From a server as the gateway sends it whole, with its members in
   /// `members` when they come apart from it.
   fn from_json(json: &Value, members: Option<Value>, user: Option<u64>) -> Option<Self> {
      let mode = json.get("data_mode").and_then(|mode| mode.text());
      if mode.is_some_and(|mode| mode != "full") {
         return None;
      }
      let mut server = Self {
         owner:     owner(json)?,
         features:  features(json)?,
         roles:     roles(json)?,
         mine:      Vec::new(),
         timed_out: 0,
         stale:     true,
      };
      let me = members.or_else(|| json.get("members")).and_then(|members| {
         list(&members)
            .into_iter()
            .find(|member| is_member(member, user))
      });
      if let Some(me) = me {
         server.set_member(&me);
         server.stale = false;
      }
      Some(server)
   }

   fn set_member(&mut self, member: &Value) {
      if let Some(roles) = member.get("roles") {
         self.mine = list(&roles).iter().filter_map(Value::unsigned).collect();
      }
      self.timed_out = member
         .get("communication_disabled_until")
         .and_then(|until| until.text())
         .and_then(|until| millis(&until))
         .unwrap_or(0);
   }

   fn can_manage_roles(&self, id: u64, user: u64, now: u64) -> bool {
      if self.owner == user {
         return true;
      }
      let held = self
         .mine
         .iter()
         .chain([&id])
         .filter_map(|role| self.roles.get(role))
         .fold(0, |held, permissions| held | permissions);
      held & ADMINISTRATOR != 0 || (held & MANAGE_ROLES != 0 && self.timed_out <= now)
   }
}

/// The server an event other than READY changes, `None` for one about another
/// member.
pub fn touched(event: &str, json: &Value, user: Option<u64>) -> Option<u64> {
   match event {
      "GUILD_CREATE" | "GUILD_UPDATE" | "GUILD_DELETE" => number(json, "id"),
      "GUILD_MEMBER_UPDATE" if !is_member(json, user) => None,
      _ => number(json, "guild_id"),
   }
}

impl Servers {
   /// Whether `id` is unknown or may be out of date.
   pub fn wants(&self, id: u64) -> bool {
      self.known.get(&id).is_none_or(|server| server.stale)
   }

   /// Whether `user` can still pause the invites of `id`.
   pub fn can_pause(&self, id: u64, user: u64, now: u64) -> bool {
      self.known.get(&id).is_some_and(|server| {
         !server.features.iter().any(|feature| feature == PAUSED)
            && server.can_manage_roles(id, user, now)
      })
   }

   /// The features of `id` with its invites paused.
   pub fn paused(&self, id: u64) -> Option<Vec<String>> {
      let mut features = self.known.get(&id)?.features.clone();
      features.push(PAUSED.to_owned());
      Some(features)
   }

   /// Takes what the cache has of `id`. Events that `changed` it during the
   /// read leave it to be read again, unless they brought the server whole.
   pub fn put(&mut self, id: u64, mut server: Server, changed: bool) {
      if changed && !self.wants(id) {
         return;
      }
      server.stale = changed;
      if let Some(news) = self.news.remove(&id) {
         news.put(&mut server);
      }
      // A read that raced with events must not undo what they brought.
      if changed && let Some(known) = self.known.get(&id) {
         server.owner = known.owner;
         server.features.clone_from(&known.features);
      }
      self.known.insert(id, server);
   }

   /// Takes a server from the gateway, which may leave out the account's own
   /// member.
   fn receive(&mut self, id: u64, mut server: Server) {
      if server.stale
         && let Some(known) = self.known.get_mut(&id)
      {
         server.mine = std::mem::take(&mut known.mine);
         server.timed_out = known.timed_out;
      }
      self.news.remove(&id);
      self.known.insert(id, server);
   }

   /// Takes the owner and features of a server that came without the rest.
   fn hear(&mut self, id: u64, json: &Value) {
      let (owner, features) = (owner(json), features(json));
      if owner.is_none() && features.is_none() {
         return;
      }
      if let Some(known) = self.known.get_mut(&id) {
         News {
            owner,
            features: features.clone(),
         }
         .put(known);
         if !known.stale {
            return;
         }
      }
      let news = self.news.entry(id).or_default();
      news.owner = owner.or(news.owner);
      news.features = features.or_else(|| news.features.take());
   }

   /// Takes the servers a new session starts with. READY leaves out what the
   /// client's cache already has, so the rest are read from there again.
   fn ready(&mut self, json: &Value, user: Option<u64>) {
      for server in self.known.values_mut() {
         server.stale = true;
      }
      let items = |key| json.get(key).map(|found| found.items()).unwrap_or_default();
      let mut members = items("merged_members").into_iter();
      for guild in items("guilds") {
         let members = members.next();
         let Some(id) = number(&guild, "id") else {
            continue;
         };
         match Server::from_json(&guild, members, user) {
            Some(server) => self.receive(id, server),
            None => self.hear(id, &guild),
         }
      }
   }

   /// Keeps up with a gateway event.
   pub fn apply(&mut self, event: &str, json: &Value, user: Option<u64>) {
      if event == "READY" {
         self.ready(json, user);
         return;
      }
      let Some(id) = touched(event, json, user) else {
         return;
      };
      match event {
         "GUILD_CREATE" => {
            if let Some(server) = Server::from_json(json, None, user) {
               self.receive(id, server);
            }
            return;
         },
         "GUILD_DELETE" => {
            // An outage keeps the server.
            if json.get("unavailable").and_then(|gone| gone.boolean()) != Some(true) {
               self.known.remove(&id);
               self.news.remove(&id);
            }
            return;
         },
         "GUILD_UPDATE" => self.hear(id, json),
         _ => {},
      }
      let Some(server) = self.known.get_mut(&id) else {
         return;
      };
      match event {
         "GUILD_UPDATE" => {
            if let Some(roles) = roles(json) {
               server.roles = roles;
            }
         },
         "GUILD_ROLE_CREATE" | "GUILD_ROLE_UPDATE" => {
            server.roles.extend(json.get("role").as_ref().and_then(role));
         },
         "GUILD_ROLE_DELETE" => {
            if let Some(role) = number(json, "role_id") {
               server.roles.remove(&role);
               server.mine.retain(|mine| *mine != role);
            }
         },
         "GUILD_MEMBER_UPDATE" => server.set_member(json),
         _ => {},
      }
   }
}

fn last_id(key: &str) -> Option<u64> {
   key.rsplit(':').next()?.parse().ok()
}

/// The ids and values of the rows `query` finds, each a key and JSON text.
async fn rows(query: &str, args: Vec<String>) -> Result<Vec<(u64, Value)>, String> {
   let found = sql(query.to_owned(), args).await?;
   Ok(found
      .rows
      .iter()
      .filter_map(|row| {
         match row.as_slice() {
            [Cell::Text(key), Cell::Text(json), ..] => Some((last_id(key)?, Value::parse(json)?)),
            _ => None,
         }
      })
      .collect())
}

/// Every server in the client's cache.
pub async fn ids() -> Result<Vec<u64>, String> {
   let found = sql("SELECT k FROM guilds".to_owned(), Vec::new()).await?;
   Ok(found
      .rows
      .iter()
      .filter_map(|row| {
         match row.first()? {
            Cell::Text(key) => last_id(key),
            _ => None,
         }
      })
      .collect())
}

/// Server `id` from the client's cache, `None` when that lacks a part of it.
pub async fn read(id: u64, user: u64) -> Result<Option<Server>, String> {
   let key = format!("{id:020}");
   let found = rows(
      "SELECT k, CAST(v AS TEXT) FROM guilds WHERE k = ?",
      vec![key.clone()],
   )
   .await?;
   let Some((_, json)) = found.first() else {
      return Ok(None);
   };
   let (Some(owner), Some(features)) = (owner(json), features(json)) else {
      return Ok(None);
   };
   let mut server = Server {
      owner,
      features,
      roles: roles(json).unwrap_or_default(),
      mine: Vec::new(),
      timed_out: 0,
      stale: false,
   };
   if owner == user {
      return Ok(Some(server));
   }
   if server.roles.is_empty() {
      // Newer builds keep roles in a table of their own.
      server.roles = rows(
         "SELECT k, CAST(v AS TEXT) FROM roles WHERE k > ? AND k < ?",
         vec![format!("{key}:"), format!("{key};")],
      )
      .await?
      .iter()
      .filter_map(|(id, role)| Some((*id, number(role, "permissions")?)))
      .collect();
   }
   let member = rows(
      "SELECT k, CAST(v AS TEXT) FROM members WHERE k = ?",
      vec![format!("{key}:{user:020}")],
   )
   .await?;
   let Some((_, member)) = member.first().filter(|_| !server.roles.is_empty()) else {
      return Ok(None);
   };
   server.set_member(member);
   Ok(Some(server))
}
