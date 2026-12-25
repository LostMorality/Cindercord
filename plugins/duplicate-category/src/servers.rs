//! What the menu row and the copy need of each server: who owns it, its
//! roles' permissions, the account's own roles and its categories.

use std::collections::HashMap;

use crate::sunbird::plugin::{
   json::{
      Kind,
      Value,
   },
   log::{
      Level,
      write,
   },
   stores::{
      Cell,
      sql,
   },
};

const CATEGORY: u64 = 4;
const ADMINISTRATOR: u64 = 1 << 3;
const MANAGE_CHANNELS: u64 = 1 << 4;
const VIEW_CHANNEL: u64 = 1 << 10;

pub struct Overwrite {
   pub id:    u64,
   /// 0 for a role and 1 for a member.
   pub kind:  u64,
   pub allow: u64,
   pub deny:  u64,
}

pub struct Category {
   pub name:       String,
   /// `None` when they could not be read, which is not the same as none.
   pub overwrites: Option<Vec<Overwrite>>,
}

#[derive(Default)]
pub struct Server {
   owner:      u64,
   roles:      HashMap<u64, u64>,
   mine:       Vec<u64>,
   /// When the account's timeout ends, in milliseconds since the Unix epoch.
   timed_out:  u64,
   categories: HashMap<u64, Category>,
   /// Events were missed since it was read.
   stale:      bool,
}

#[derive(Default)]
pub struct Servers(HashMap<u64, Server>);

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

fn role(value: &Value) -> Option<(u64, u64)> {
   Some((number(value, "id")?, number(value, "permissions")?))
}

fn owner(server: &Value) -> Option<u64> {
   server
      .get("properties")
      .and_then(|properties| number(&properties, "owner_id"))
      .or_else(|| number(server, "owner_id"))
}

fn roles(server: &Value) -> Option<HashMap<u64, u64>> {
   let found: HashMap<_, _> = list(&server.get("roles")?).iter().filter_map(role).collect();
   (!found.is_empty()).then_some(found)
}

fn overwrites(channel: &Value) -> Option<Vec<Overwrite>> {
   overwrite_list(&channel.get("permission_overwrites")?)
}

/// `None` when one of them does not read, since a copy without it could show
/// what the original hides.
fn overwrite_list(found: &Value) -> Option<Vec<Overwrite>> {
   if !matches!(found.kind(), Kind::Array | Kind::Object) {
      return None;
   }
   list(found)
      .iter()
      .map(|one| {
         let kind = one.get("type")?;
         Some(Overwrite {
            id:    number(one, "id")?,
            kind:  kind.unsigned().or_else(|| {
               match kind.text()?.as_str() {
                  "role" => Some(0),
                  "member" => Some(1),
                  _ => None,
               }
            })?,
            allow: number(one, "allow")?,
            deny:  number(one, "deny")?,
         })
      })
      .collect()
}

fn category(channel: &Value) -> Option<(u64, Category)> {
   if number(channel, "type") != Some(CATEGORY) {
      return None;
   }
   Some((number(channel, "id")?, Category {
      name:       channel.get("name")?.text()?,
      overwrites: overwrites(channel),
   }))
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

impl Server {
   /// From a server as the gateway sends it whole, with its members in
   /// `members` when they come apart from it.
   fn from_json(json: &Value, members: Option<Value>, user: Option<u64>) -> Option<Self> {
      if json
         .get("data_mode")
         .and_then(|mode| mode.text())
         .is_some_and(|mode| mode != "full")
      {
         return None;
      }
      let mut server = Self {
         owner: owner(json)?,
         roles: roles(json)?,
         stale: true,
         ..Self::default()
      };
      if let Some(channels) = json.get("channels") {
         server.categories = list(&channels).iter().filter_map(category).collect();
      }
      let me = members.or_else(|| json.get("members")).and_then(|members| {
         list(&members).into_iter().find(|member| {
            let id = member
               .get("user")
               .and_then(|user| number(&user, "id"))
               .or_else(|| number(member, "user_id"));
            id.is_some() && id == user
         })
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

   /// Whether `user` has Manage Channels in `category`, resolved as Discord
   /// does.
   fn can_manage(&self, id: u64, category: &Category, user: u64, now: u64) -> bool {
      if self.owner == user {
         return true;
      }
      let mut held = self.roles.get(&id).copied().unwrap_or(0);
      for role in &self.mine {
         held |= self.roles.get(role).copied().unwrap_or(0);
      }
      if held & ADMINISTRATOR != 0 {
         return true;
      }
      if self.timed_out > now {
         return false;
      }
      let of = |id: u64, kind: u64| {
         category
            .overwrites
            .iter()
            .flatten()
            .filter(move |one| one.id == id && one.kind == kind)
      };
      for one in of(id, 0) {
         held = held & !one.deny | one.allow;
      }
      let (mut allow, mut deny) = (0, 0);
      for one in self.mine.iter().filter(|role| **role != id).flat_map(|role| of(*role, 0)) {
         allow |= one.allow;
         deny |= one.deny;
      }
      held = held & !deny | allow;
      for one in of(user, 1) {
         held = held & !one.deny | one.allow;
      }
      let needed = VIEW_CHANNEL | MANAGE_CHANNELS;
      held & needed == needed
   }
}

fn is_member(json: &Value, user: Option<u64>) -> bool {
   user.is_some() && json.get("user").and_then(|user| number(&user, "id")) == user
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
      self.0.get(&id).is_none_or(|server| server.stale)
   }

   /// Takes what the cache has of `id`. Events that `changed` it during the
   /// read leave it to be read again, unless they brought the server whole.
   pub fn put(&mut self, id: u64, mut server: Server, changed: bool) {
      if changed && !self.wants(id) {
         return;
      }
      server.stale = changed;
      self.0.insert(id, server);
   }

   /// Takes a server from the gateway, which may leave out the account's own
   /// member.
   fn receive(&mut self, id: u64, mut server: Server) {
      if server.stale
         && let Some(known) = self.0.get_mut(&id)
      {
         server.mine = std::mem::take(&mut known.mine);
         server.timed_out = known.timed_out;
      }
      self.0.insert(id, server);
   }

   /// Takes the servers a new session starts with. READY leaves out what the
   /// client's cache already has, so the rest are read from there again.
   fn ready(&mut self, json: &Value, user: Option<u64>) {
      for server in self.0.values_mut() {
         server.stale = true;
      }
      let members = json
         .get("merged_members")
         .map(|members| members.items())
         .unwrap_or_default();
      let guilds = json.get("guilds").map(|guilds| guilds.items()).unwrap_or_default();
      let mut members = members.into_iter();
      for guild in guilds {
         let members = members.next();
         if let Some(id) = number(&guild, "id")
            && let Some(server) = Server::from_json(&guild, members, user)
         {
            self.receive(id, server);
         }
      }
   }

   /// The category `id` and the server it is in.
   pub fn category(&self, id: u64) -> Option<(u64, &Category)> {
      self
         .0
         .iter()
         .find_map(|(server, known)| Some((*server, known.categories.get(&id)?)))
   }

   pub fn can_manage(&self, id: u64, user: u64, now: u64) -> bool {
      self.category(id).is_some_and(|(server, category)| {
         self
            .0
            .get(&server)
            .is_some_and(|known| known.can_manage(server, category, user, now))
      })
   }

   /// Keeps up with a gateway event.
   pub fn apply(&mut self, event: &str, json: &Value, user: Option<u64>) {
      match event {
         "READY" => {
            self.ready(json, user);
            return;
         },
         "CHANNEL_DELETE" => {
            if let Some(id) = number(json, "id") {
               for server in self.0.values_mut() {
                  server.categories.remove(&id);
               }
            }
            return;
         },
         "GUILD_CREATE" => {
            if let Some(id) = number(json, "id")
               && let Some(server) = Server::from_json(json, None, user)
            {
               self.receive(id, server);
            }
            return;
         },
         "GUILD_DELETE" => {
            // An outage keeps the server.
            if json.get("unavailable").and_then(|gone| gone.boolean()) != Some(true)
               && let Some(id) = number(json, "id")
            {
               self.0.remove(&id);
            }
            return;
         },
         _ => {},
      }
      let Some(server) = touched(event, json, user).and_then(|id| self.0.get_mut(&id)) else {
         return;
      };
      match event {
         "GUILD_UPDATE" => {
            server.owner = owner(json).unwrap_or(server.owner);
            if let Some(roles) = roles(json) {
               server.roles = roles;
            }
         },
         "GUILD_ROLE_CREATE" | "GUILD_ROLE_UPDATE" => {
            server.roles.extend(json.get("role").as_ref().and_then(role));
         },
         "GUILD_ROLE_DELETE" => {
            if let Some(id) = number(json, "role_id") {
               server.roles.remove(&id);
               server.mine.retain(|role| *role != id);
            }
         },
         "GUILD_MEMBER_UPDATE" if is_member(json, user) => server.set_member(json),
         "CHANNEL_CREATE" | "CHANNEL_UPDATE" => {
            if let Some((id, category)) = category(json) {
               server.categories.insert(id, category);
            }
         },
         _ => {},
      }
   }
}

fn text(cell: Option<&Cell>) -> Option<String> {
   match cell? {
      Cell::Text(text) => Some(text.clone()),
      Cell::Blob(bytes) => String::from_utf8(bytes.clone()).ok(),
      Cell::Integer(value) => Some(value.to_string()),
      _ => None,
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
      .filter_map(|row| Some((last_id(&text(row.first())?)?, Value::parse(&text(row.get(1))?)?)))
      .collect())
}

/// Every server in the client's cache.
pub async fn ids() -> Result<Vec<u64>, String> {
   let found = sql("SELECT k FROM guilds".to_owned(), Vec::new()).await?;
   Ok(found
      .rows
      .iter()
      .filter_map(|row| last_id(&text(row.first())?))
      .collect())
}

/// Server `id` from the client's cache, `None` when that lacks a part of it.
pub async fn read(id: u64, user: u64) -> Result<Option<Server>, String> {
   let key = format!("{id:020}");
   let inside = || vec![format!("{key}:"), format!("{key};")];
   let found = rows(
      "SELECT k, CAST(v AS TEXT) FROM guilds WHERE k = ?",
      vec![key.clone()],
   )
   .await?;
   let Some((_, json)) = found.first() else {
      return Ok(None);
   };
   let Some(owner) = owner(json) else {
      return Ok(None);
   };
   let roles = match roles(json) {
      Some(roles) => roles,
      // Newer builds keep roles in a table of their own.
      None => {
         rows(
            "SELECT k, CAST(v AS TEXT) FROM roles WHERE k > ? AND k < ?",
            inside(),
         )
         .await?
         .iter()
         .filter_map(|(id, role)| Some((*id, number(role, "permissions")?)))
         .collect()
      },
   };
   let member = rows(
      "SELECT k, CAST(v AS TEXT) FROM members WHERE k = ?",
      vec![format!("{key}:{user:020}")],
   )
   .await?;
   if owner != user && (roles.is_empty() || member.is_empty()) {
      return Ok(None);
   }
   let mut server = Server {
      owner,
      roles,
      ..Server::default()
   };
   if let Some((_, member)) = member.first() {
      server.set_member(member);
   }
   let mut unsaid = Vec::new();
   for (id, channel) in rows(
      "SELECT k, CAST(v AS TEXT) FROM channels WHERE k > ? AND k < ? AND \
       json_extract(CAST(v AS TEXT), '$.type') = 4",
      inside(),
   )
   .await?
   {
      if channel
         .get("permission_overwrites")
         .is_none_or(|found| found.kind() == Kind::Null)
      {
         unsaid.push(id);
      }
      if let Some(name) = channel.get("name").and_then(|name| name.text()) {
         server.categories.insert(id, Category {
            name,
            overwrites: overwrites(&channel),
         });
      }
   }
   // The cache may keep overwrites in their own table rather than on the channel row.
   if !unsaid.is_empty() {
      match sql(
         "SELECT k, CAST(v AS TEXT) FROM channel_overwrites WHERE k > ? AND k < ?".to_owned(),
         inside(),
      )
      .await
      {
         Ok(found) => {
            let stored = |id: u64| {
               found
                  .rows
                  .iter()
                  .find(|row| text(row.first()).and_then(|key| last_id(&key)) == Some(id))
            };
            for id in unsaid {
               if let Some(category) = server.categories.get_mut(&id) {
                  category.overwrites = match stored(id) {
                     Some(row) => {
                        text(row.get(1))
                           .and_then(|json| Value::parse(&json))
                           .and_then(|value| {
                              overwrites(&value).or_else(|| overwrite_list(&value))
                           })
                     },
                     // The table has no row for one without any.
                     None => Some(Vec::new()),
                  };
               }
            }
         },
         Err(err) => {
            write(
               Level::Warn,
               &format!("reading the permissions of server {id}'s categories: {err}"),
            );
         },
      }
   }
   Ok(Some(server))
}
