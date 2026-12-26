//! What Discord's cache tells of the channels people talk in.

use std::collections::HashMap;

use crate::sunbird::plugin::{
   host::current_user,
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

const ADMINISTRATOR: u64 = 1 << 3;
const VIEW_CHANNEL: u64 = 1 << 10;
const CONNECT: u64 = 1 << 20;
/// People asked for at once.
const MARKS: usize = 50;

#[derive(Clone, Debug)]
pub struct Room {
   pub name:     String,
   /// `None` for a DM or a group DM.
   pub guild:    Option<u64>,
   /// Whether the account may see it, and join it.
   pub visible:  bool,
   pub joinable: bool,
}

pub fn unsigned(value: &Value, key: &str) -> Option<u64> {
   value.get(key)?.unsigned()
}

pub fn items(value: &Value, key: &str) -> Vec<Value> {
   value.get(key).map(|list| list.items()).unwrap_or_default()
}

fn text(value: &Value, key: &str) -> Option<String> {
   value.get(key)?.text().filter(|text| !text.is_empty())
}

fn cell(cell: Option<&Cell>) -> Option<String> {
   match cell? {
      Cell::Text(text) => Some(text.clone()),
      Cell::Blob(bytes) => String::from_utf8(bytes.clone()).ok(),
      _ => None,
   }
}

/// The keys and JSON values a query for `k` and `v` finds.
async fn rows(query: String, args: Vec<String>) -> Vec<(String, Value)> {
   match sql(query, args).await {
      Ok(found) => {
         found
            .rows
            .iter()
            .filter_map(|row| Some((cell(row.first())?, Value::parse(&cell(row.get(1))?)?)))
            .collect()
      },
      Err(err) => {
         write(Level::Warn, &format!("reading the cache: {err}"));
         Vec::new()
      },
   }
}

async fn one(table: &str, condition: &str, key: String) -> Option<(String, Value)> {
   let query = format!("SELECT k, CAST(v AS TEXT) FROM {table} WHERE {condition} LIMIT 1");
   rows(query, vec![key]).await.into_iter().next()
}

/// Everyone the account has a relationship with.
pub async fn relationships() -> Vec<u64> {
   rows(
      "SELECT k, CAST(v AS TEXT) FROM relationships".to_owned(),
      Vec::new(),
   )
   .await
   .iter()
   .filter_map(|(key, _)| key.rsplit(':').next()?.parse().ok())
   .collect()
}

/// The names of `people`, empty for those the cache lacks.
pub async fn names(people: &[u64]) -> HashMap<u64, String> {
   let mut names = people
      .iter()
      .map(|&user| (user, String::new()))
      .collect::<HashMap<_, _>>();
   for part in people.chunks(MARKS) {
      let marks = vec!["?"; part.len()].join(",");
      let found = rows(
         format!("SELECT k, CAST(v AS TEXT) FROM users WHERE k IN ({marks})"),
         part.iter().map(|user| format!("{user:020}")).collect(),
      )
      .await;
      for (key, user) in found {
         if let Ok(id) = key.parse()
            && let Some(name) = text(&user, "global_name").or_else(|| text(&user, "username"))
         {
            names.insert(id, name);
         }
      }
   }
   names
}

pub async fn read(channel: u64) -> Option<Room> {
   let (key, row) = one("channels", "k LIKE ?", format!("%{channel:020}")).await?;
   // A channel's key starts with its server, 0 for a DM.
   let guild = unsigned(&row, "guild_id")
      .or_else(|| key.split_once(':')?.0.parse().ok())
      .filter(|&guild| guild != 0);
   let Some(guild) = guild else {
      return Some(Room {
         name:     private_name(&row).await,
         guild:    None,
         visible:  true,
         joinable: true,
      });
   };
   // Channels whose permissions aren't known yet count as open.
   let held = permissions(guild, channel, &row).await.unwrap_or(u64::MAX);
   Some(Room {
      name:     text(&row, "name").unwrap_or_default(),
      guild:    Some(guild),
      visible:  held & VIEW_CHANNEL != 0,
      joinable: held & VIEW_CHANNEL != 0 && held & CONNECT != 0,
   })
}

/// A group DM's own name, else the people in it.
async fn private_name(row: &Value) -> String {
   if let Some(name) = text(row, "name") {
      return name;
   }
   let people = items(row, "recipient_ids")
      .iter()
      .filter_map(Value::unsigned)
      .collect::<Vec<_>>();
   let known = names(&people).await;
   people
      .iter()
      .filter_map(|user| known.get(user).filter(|name| !name.is_empty()).cloned())
      .collect::<Vec<_>>()
      .join(", ")
}

/// Discord's permission resolution: owner, then the roles, then the channel's
/// overwrites. `None` when the cache lacks a part of it.
async fn permissions(guild: u64, channel: u64, row: &Value) -> Option<u64> {
   let me = current_user()?;
   let (_, server) = one("guilds", "k = ?", format!("{guild:020}")).await?;
   let owner = server
      .get("properties")
      .and_then(|properties| unsigned(&properties, "owner_id"))
      .or_else(|| unsigned(&server, "owner_id"));
   if owner == Some(me) {
      return Some(u64::MAX);
   }
   let mut roles = items(&server, "roles")
      .iter()
      .filter_map(|role| Some((unsigned(role, "id")?, unsigned(role, "permissions")?)))
      .collect::<HashMap<_, _>>();
   if roles.is_empty() {
      // Newer builds keep roles in a table of their own.
      roles = rows(
         "SELECT k, CAST(v AS TEXT) FROM roles WHERE k > ? AND k < ?".to_owned(),
         vec![format!("{guild:020}:"), format!("{guild:020};")],
      )
      .await
      .iter()
      .filter_map(|(key, role)| {
         Some((
            key.rsplit(':').next()?.parse().ok()?,
            unsigned(role, "permissions")?,
         ))
      })
      .collect();
   }
   let (_, member) = one("members", "k = ?", format!("{guild:020}:{me:020}")).await?;
   let mine = items(&member, "roles")
      .iter()
      .filter_map(Value::unsigned)
      .collect::<Vec<_>>();
   let mut held = mine.iter().fold(*roles.get(&guild)?, |held, role| {
      held | roles.get(role).copied().unwrap_or(0)
   });
   if held & ADMINISTRATOR != 0 {
      return Some(u64::MAX);
   }
   // Everyone's, the roles' and the account's own, in the order they apply.
   let mut layers = [(0, 0); 3];
   for overwrite in overwrites(guild, channel, row).await {
      let layer = match unsigned(&overwrite, "id") {
         Some(id) if id == guild => 0,
         Some(id) if id == me => 2,
         Some(id) if mine.contains(&id) => 1,
         _ => continue,
      };
      layers[layer].0 |= unsigned(&overwrite, "allow").unwrap_or(0);
      layers[layer].1 |= unsigned(&overwrite, "deny").unwrap_or(0);
   }
   for (allow, deny) in layers {
      held = held & !deny | allow;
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
   // The cache may keep them in a table of their own.
   let key = format!("{guild:020}:{channel:020}");
   match one("channel_overwrites", "k = ?", key).await {
      Some((_, row)) => row.get("permission_overwrites").unwrap_or(row).items(),
      None => Vec::new(),
   }
}
