//! The voice channels of a server you can see, in the order Discord lists them.

use std::collections::HashMap;

use sunbird::plugin::{
   discord::get,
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

use crate::sunbird;

const VOICE: u64 = 2;
const CATEGORY: u64 = 4;
const STAGE: u64 = 13;
const ADMINISTRATOR: u64 = 1 << 3;
const VIEW_CHANNEL: u64 = 1 << 10;

#[derive(Clone)]
pub struct Channel {
   pub id:   u64,
   pub name: String,
}

/// What the account may do in a server.
struct Viewer {
   user:  u64,
   guild: u64,
   roles: Vec<u64>,
   /// The permissions its roles add up to.
   base:  u64,
   owner: bool,
}

pub fn id(json: &Value, key: &str) -> Option<u64> {
   json.get(key)?.unsigned()
}

fn items(json: &Value, key: &str) -> Vec<Value> {
   json.get(key).map(|list| list.items()).unwrap_or_default()
}

fn text(cell: Option<&Cell>) -> Option<String> {
   match cell? {
      Cell::Text(text) => Some(text.clone()),
      Cell::Blob(bytes) => String::from_utf8(bytes.clone()).ok(),
      _ => None,
   }
}

async fn cached(table: &str, key: String) -> Option<Value> {
   let query = format!("SELECT CAST(v AS TEXT) FROM {table} WHERE k = ? LIMIT 1");
   let rows = sql(query, vec![key]).await.ok()?;
   Value::parse(&text(rows.rows.first()?.first())?)
}

/// The rows of `table` for `guild`, each under the last id of its key.
async fn cached_of(table: &str, guild: u64) -> Vec<(u64, Value)> {
   let query = format!("SELECT k, CAST(v AS TEXT) FROM {table} WHERE k > ? AND k < ?");
   let range = vec![format!("{guild:020}:"), format!("{guild:020};")];
   let Ok(rows) = sql(query, range).await else {
      return Vec::new();
   };
   rows
      .rows
      .iter()
      .filter_map(|row| {
         let id = text(row.first())?.rsplit(':').next()?.parse().ok()?;
         Some((id, Value::parse(&text(row.get(1))?)?))
      })
      .collect()
}

/// None when the cache lacks the server's roles or the account's own.
async fn viewer(guild: u64) -> Option<Viewer> {
   let user = current_user()?;
   let server = cached("guilds", format!("{guild:020}")).await?;
   let owner = server
      .get("properties")
      .and_then(|properties| id(&properties, "owner_id"))
      .or_else(|| id(&server, "owner_id"));
   let member = cached("members", format!("{guild:020}:{user:020}")).await?;
   let mut permissions = items(&server, "roles")
      .iter()
      .filter_map(|role| Some((id(role, "id")?, id(role, "permissions")?)))
      .collect::<HashMap<_, _>>();
   if permissions.is_empty() {
      permissions = cached_of("roles", guild)
         .await
         .into_iter()
         .filter_map(|(role, value)| Some((role, id(&value, "permissions")?)))
         .collect();
   }
   let mut base = *permissions.get(&guild)?;
   let roles = items(&member, "roles")
      .iter()
      .filter_map(Value::unsigned)
      .collect::<Vec<_>>();
   for role in &roles {
      base |= permissions.get(role).copied().unwrap_or(0);
   }
   Some(Viewer {
      user,
      guild,
      roles,
      base,
      owner: owner == Some(user),
   })
}

impl Viewer {
   fn sees(&self, overwrites: &[Value]) -> bool {
      if self.owner || self.base & ADMINISTRATOR != 0 {
         return true;
      }
      let (mut role_allow, mut role_deny) = (0, 0);
      let (mut everyone, mut own) = ((0, 0), (0, 0));
      for overwrite in overwrites {
         let Some(target) = id(overwrite, "id") else {
            continue;
         };
         let allow = id(overwrite, "allow").unwrap_or(0);
         let deny = id(overwrite, "deny").unwrap_or(0);
         if target == self.guild {
            everyone = (allow, deny);
         } else if target == self.user {
            own = (allow, deny);
         } else if self.roles.contains(&target) {
            role_allow |= allow;
            role_deny |= deny;
         }
      }
      let mut held = self.base;
      for (allow, deny) in [everyone, (role_allow, role_deny), own] {
         held = held & !deny | allow;
      }
      held & VIEW_CHANNEL != 0
   }
}

/// The server's channels as the API lists them, for one the cache has none of.
async fn asked(guild: u64) -> Vec<(u64, Value)> {
   let listed = match get(format!("/guilds/{guild}/channels")).await {
      Ok(response) if response.status == 200 => Value::parse(&response.body),
      Ok(response) => {
         write(
            Level::Warn,
            &format!("reading the channels: HTTP {}", response.status),
         );
         None
      },
      Err(err) => {
         write(Level::Warn, &format!("reading the channels: {}", err.name()));
         None
      },
   };
   listed
      .map(|list| list.items())
      .unwrap_or_default()
      .into_iter()
      .filter_map(|channel| Some((id(&channel, "id")?, channel)))
      .collect()
}

fn is_voice(channel: &Value) -> bool {
   matches!(id(channel, "type"), Some(VOICE | STAGE))
}

/// The channels, for a server the cache has none of asked for when `ask`.
pub async fn voice_channels(guild: u64, ask: bool) -> Vec<Channel> {
   let mut channels = cached_of("channels", guild).await;
   let mut overwrites = HashMap::new();
   if channels.iter().any(|(_, channel)| is_voice(channel)) {
      overwrites.extend(cached_of("channel_overwrites", guild).await);
   } else if ask {
      channels = asked(guild).await;
   }
   let viewer = viewer(guild).await;
   let position =
      |channel: &Value| channel.get("position").and_then(|at| at.integer()).unwrap_or(0);
   let categories = channels
      .iter()
      .filter(|(_, channel)| id(channel, "type") == Some(CATEGORY))
      .map(|(id, channel)| (*id, position(channel)))
      .collect::<HashMap<_, _>>();
   let mut found = channels
      .iter()
      .filter(|(_, channel)| is_voice(channel))
      .filter(|(id, channel)| {
         let Some(viewer) = &viewer else {
            return true;
         };
         let own = channel
            .get("permission_overwrites")
            .filter(|list| list.kind() == Kind::Array)
            .map(|list| list.items());
         let rules = own.or_else(|| {
            let row = overwrites.get(id)?;
            Some(match row.get("permission_overwrites") {
               Some(list) => list.items(),
               None => row.items(),
            })
         });
         viewer.sees(&rules.unwrap_or_default())
      })
      .filter_map(|(channel_id, channel)| {
         // Channels outside a category come first.
         let category = id(channel, "parent_id")
            .and_then(|parent| Some((*categories.get(&parent)?, parent)));
         Some(((category, position(channel), *channel_id), Channel {
            id:   *channel_id,
            name: channel.get("name")?.text()?,
         }))
      })
      .collect::<Vec<_>>();
   found.sort_unstable_by_key(|(place, _)| *place);
   found.into_iter().map(|(_, channel)| channel).collect()
}
