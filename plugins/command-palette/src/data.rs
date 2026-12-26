//! Servers, channels and people as Discord's cache holds them.

use std::collections::HashMap;

use crate::sunbird::plugin::{
   host::current_user,
   json::Value,
   log::{
      Level,
      write,
   },
   stores::{
      Cell,
      sql,
   },
};

const DM: u64 = 1;
const CATEGORY: u64 = 4;
/// Text, announcement, forum, media, directory and the older store and lobby
/// kinds are what a click selects. Voice channels, categories and threads are
/// not.
const UNSELECTABLE: [u64; 6] = [2, CATEGORY, 10, 11, 12, 13];
const FRIEND: u64 = 1;
const ADMINISTRATOR: u64 = 1 << 3;
const VIEW_CHANNEL: u64 = 1 << 10;

pub struct Server {
   pub id:      u64,
   pub name:    String,
   pub picture: Option<String>,
}

#[derive(Clone)]
pub struct Person {
   pub id:       u64,
   pub name:     String,
   pub username: String,
   pub picture:  String,
}

pub struct Channel {
   pub id:   u64,
   pub name: String,
}

pub fn unsigned(value: &Value, key: &str) -> Option<u64> {
   value.get(key)?.unsigned()
}

fn text(value: &Value, key: &str) -> Option<String> {
   value.get(key)?.text().filter(|text| !text.is_empty())
}

fn items(value: &Value, key: &str) -> Vec<Value> {
   value.get(key).map(|list| list.items()).unwrap_or_default()
}

/// The rows of `table` that `condition` lets through, by the last id of their
/// key, in its order.
async fn read(table: &str, condition: &str, args: Vec<String>) -> Vec<(u64, Value)> {
   let query = format!("SELECT k, CAST(v AS TEXT) FROM {table} WHERE {condition} ORDER BY k");
   match sql(query, args).await {
      Ok(found) => {
         found
            .rows
            .iter()
            .filter_map(|row| {
               let [Cell::Text(key), Cell::Text(row)] = row.as_slice() else {
                  return None;
               };
               let id = key.rsplit(':').next()?.parse().ok()?;
               Some((id, Value::parse(row)?))
            })
            .collect()
      },
      Err(err) => {
         write(Level::Warn, &format!("reading Discord's cache: {err}"));
         Vec::new()
      },
   }
}

/// The rows of `table` for server `guild`.
async fn within(table: &str, guild: u64) -> Vec<(u64, Value)> {
   read(table, "k > ? AND k < ?", vec![
      format!("{guild:020}:"),
      format!("{guild:020};"),
   ])
   .await
}

async fn row(table: &str, key: String) -> Option<Value> {
   read(table, "k = ?", vec![key])
      .await
      .pop()
      .map(|(_, row)| row)
}

pub async fn servers() -> Vec<Server> {
   read("guilds", "1", Vec::new())
      .await
      .into_iter()
      .filter_map(|(id, guild)| {
         let about = guild.get("properties")?;
         Some(Server {
            id,
            name: text(&about, "name")?,
            picture: text(&about, "icon")
               .map(|icon| format!("https://cdn.discordapp.com/icons/{id}/{icon}.webp?size=64")),
         })
      })
      .collect()
}

fn person(id: u64, user: &Value) -> Option<Person> {
   let username = text(user, "username")?;
   let picture = match text(user, "avatar") {
      Some(hash) => format!("https://cdn.discordapp.com/avatars/{id}/{hash}.webp?size=64"),
      None => {
         format!(
            "https://cdn.discordapp.com/embed/avatars/{}.png",
            (id >> 22) % 6
         )
      },
   };
   Some(Person {
      id,
      name: text(user, "global_name").unwrap_or_else(|| username.clone()),
      username,
      picture,
   })
}

pub async fn user(id: u64) -> Option<Person> {
   person(id, &row("users", format!("{id:020}")).await?)
}

pub async fn friends() -> Vec<Person> {
   let me = current_user();
   read(
      "users",
      &format!(
         "k IN (SELECT k FROM relationships WHERE json_extract(CAST(v AS TEXT), '$.type') = \
          {FRIEND})"
      ),
      Vec::new(),
   )
   .await
   .into_iter()
   .filter(|(id, _)| Some(*id) != me)
   .filter_map(|(id, user)| person(id, &user))
   .collect()
}

/// The open DM with `user`.
pub async fn dm(user: u64) -> Option<u64> {
   read(
      "channels",
      &format!("json_extract(CAST(v AS TEXT), '$.type') = {DM}"),
      Vec::new(),
   )
   .await
   .into_iter()
   .find(|(_, channel)| {
      items(channel, "recipient_ids")
         .first()
         .and_then(Value::unsigned)
         == Some(user)
         || items(channel, "recipients")
            .first()
            .and_then(|person| unsigned(person, "id"))
            == Some(user)
   })
   .map(|(id, _)| id)
}

/// What the account may do in a server.
struct Viewer {
   user:  u64,
   guild: u64,
   roles: Vec<u64>,
   base:  u64,
   all:   bool,
}

impl Viewer {
   /// None when the cache lacks the server's roles or the account's own.
   async fn load(guild: u64) -> Option<Self> {
      let user = current_user()?;
      let server = row("guilds", format!("{guild:020}")).await?;
      let owner = server
         .get("properties")
         .and_then(|about| unsigned(&about, "owner_id"))
         .or_else(|| unsigned(&server, "owner_id"));
      let member = row("members", format!("{guild:020}:{user:020}")).await?;
      let mut permissions = items(&server, "roles")
         .iter()
         .filter_map(|role| Some((unsigned(role, "id")?, unsigned(role, "permissions")?)))
         .collect::<HashMap<_, _>>();
      if permissions.is_empty() {
         permissions = within("roles", guild)
            .await
            .iter()
            .filter_map(|(id, role)| Some((*id, unsigned(role, "permissions")?)))
            .collect();
      }
      let roles = items(&member, "roles")
         .iter()
         .filter_map(Value::unsigned)
         .collect::<Vec<_>>();
      let base = roles
         .iter()
         .filter_map(|role| permissions.get(role))
         .fold(*permissions.get(&guild)?, |all, role| all | role);
      Some(Self {
         user,
         guild,
         roles,
         base,
         all: owner == Some(user) || base & ADMINISTRATOR != 0,
      })
   }

   fn sees(&self, overwrites: &[Value]) -> bool {
      if self.all {
         return true;
      }
      // Everyone's, then the roles' together, then the account's own.
      let mut layers = [(0, 0); 3];
      for overwrite in overwrites {
         let layer = match unsigned(overwrite, "id") {
            Some(id) if id == self.guild => 0,
            Some(id) if self.roles.contains(&id) => 1,
            Some(id) if id == self.user => 2,
            _ => continue,
         };
         layers[layer].0 |= unsigned(overwrite, "allow").unwrap_or(0);
         layers[layer].1 |= unsigned(overwrite, "deny").unwrap_or(0);
      }
      let held = layers
         .iter()
         .fold(self.base, |held, (allow, deny)| held & !deny | allow);
      held & VIEW_CHANNEL != 0
   }
}

/// The channels of `guild` the account can select, in the sidebar's order.
pub async fn channels(guild: u64) -> Vec<Channel> {
   let rows = within("channels", guild).await;
   let viewer = Viewer::load(guild).await;
   let apart = within("channel_overwrites", guild)
      .await
      .into_iter()
      .collect::<HashMap<_, _>>();
   let position = |channel: &Value| {
      channel
         .get("position")
         .and_then(|position| position.integer())
         .unwrap_or(0)
   };
   let categories = rows
      .iter()
      .filter(|(_, channel)| unsigned(channel, "type") == Some(CATEGORY))
      .map(|(id, category)| (*id, position(category)))
      .collect::<HashMap<_, _>>();
   let mut found = rows
      .iter()
      .filter(|(id, channel)| {
         if unsigned(channel, "type").is_none_or(|kind| UNSELECTABLE.contains(&kind)) {
            return false;
         }
         let mut overwrites = items(channel, "permission_overwrites");
         if overwrites.is_empty()
            && let Some(row) = apart.get(id)
         {
            overwrites = row.items();
            if overwrites.is_empty() {
               overwrites = items(row, "permission_overwrites");
            }
         }
         viewer
            .as_ref()
            .is_none_or(|viewer| viewer.sees(&overwrites))
      })
      .collect::<Vec<_>>();
   found.sort_by_key(|(id, channel)| {
      let parent = unsigned(channel, "parent_id").filter(|parent| categories.contains_key(parent));
      (
         parent.map(|parent| (categories[&parent], parent)),
         position(channel),
         *id,
      )
   });
   found
      .into_iter()
      .map(|(id, channel)| {
         Channel {
            id:   *id,
            name: text(channel, "name").unwrap_or_default(),
         }
      })
      .collect()
}

/// The account's status, like `online`.
pub async fn status() -> Option<String> {
   let found = sql(
      "SELECT v FROM user_settings_proto WHERE k = 'settings.preloaded' LIMIT 1".to_owned(),
      Vec::new(),
   )
   .await
   .ok()?;
   match found.rows.first()?.first()? {
      Cell::Blob(proto) => {
         sunbird_sdk::UserSettings::new(proto)
            .status()
            .map(str::to_owned)
      },
      _ => None,
   }
}
