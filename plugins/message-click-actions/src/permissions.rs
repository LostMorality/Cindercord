//! What the account may do in a channel, as far as Discord's cache tells.

use std::{
   cell::RefCell,
   collections::{
      HashMap,
      HashSet,
   },
};

use sunbird::plugin::{
   host::{
      current_user,
      defer,
      now,
   },
   json::{
      Kind,
      Value,
   },
   stores::{
      Cell,
      sql,
   },
};

use crate::sunbird;

const ADMINISTRATOR: u64 = 1 << 3;
pub const ADD_REACTIONS: u64 = 1 << 6;
pub const SEND_MESSAGES: u64 = 1 << 11;
pub const MANAGE_MESSAGES: u64 = 1 << 13;
pub const READ_MESSAGE_HISTORY: u64 = 1 << 16;
const SEND_MESSAGES_IN_THREADS: u64 = 1 << 38;
/// Announcement, public and private threads.
const THREADS: [u64; 3] = [10, 11, 12];
const DM: u64 = 1;
/// The account Discord itself writes from.
const DISCORD: u64 = 643_945_264_868_098_049;

/// How long an answer stands before the next question reads it again.
const FRESH_MS: u64 = 5_000;
const KEPT_MAX: usize = 256;

/// A channel, with `None` for what the cache doesn't tell.
#[derive(Clone, Copy, Default)]
pub struct Room {
   /// The account's permissions there, every one in a DM.
   held:          Option<u64>,
   /// The server it is in, 0 for a DM.
   guild:         Option<u64>,
   pub dm:        bool,
   /// A DM with Discord itself.
   pub system_dm: bool,
}

impl Room {
   /// Whether the account has all of `needed` here, `true` while that is not
   /// known.
   pub fn allows(self, needed: u64) -> bool {
      self.held.is_none_or(|held| held & needed == needed)
   }

   /// Whether the account may delete the messages of others here.
   pub fn moderates(self) -> bool {
      self.server().is_some() && self.held.is_some_and(|held| held & MANAGE_MESSAGES != 0)
   }

   pub fn server(self) -> Option<u64> {
      self.guild.filter(|guild| *guild != 0)
   }
}

struct Known {
   room: Room,
   at:   u64,
}

thread_local! {
   /// By account and channel.
   static KNOWN: RefCell<HashMap<(u64, u64), Known>> = RefCell::default();
   static ASKED: RefCell<HashSet<u64>> = RefCell::default();
}

/// What was last read of `channel`, `None` before the first time. When that is
/// old, `deferred` gets `tag` and `channel`, to [`learn`] it again.
pub fn room(tag: u32, channel: u64) -> Option<Room> {
   let key = (current_user()?, channel);
   let (room, old) = KNOWN.with_borrow(|known| {
      known.get(&key).map_or((None, true), |found| {
         (Some(found.room), now().saturating_sub(found.at) >= FRESH_MS)
      })
   });
   if old && ASKED.with_borrow_mut(|asked| asked.insert(channel)) {
      defer(tag, channel);
   }
   room
}

pub async fn learn(channel: u64) -> Room {
   let mut room = Room::default();
   if let Some(user) = current_user() {
      room = read(user, channel).await;
      KNOWN.with_borrow_mut(|known| {
         if known.len() >= KEPT_MAX {
            known.clear();
         }
         known.insert((user, channel), Known { room, at: now() });
      });
   }
   ASKED.with_borrow_mut(|asked| asked.remove(&channel));
   room
}

fn number(json: &Value, key: &str) -> Option<u64> {
   json.get(key)?.unsigned()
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

async fn read(user: u64, channel: u64) -> Room {
   // A channel's key is `<server>:<channel>`, with server 0 for a DM.
   let id = format!("{channel:020}");
   let found = rows(
      "SELECT k, CAST(v AS TEXT) FROM channels WHERE k IN (SELECT k || ':' || ? FROM guilds UNION \
       ALL SELECT '00000000000000000000:' || ?) LIMIT 1",
      vec![id.clone(), id],
   )
   .await
   .and_then(|found| found.into_iter().next());
   let Some((key, row)) = found else {
      return Room::default();
   };
   let guild = key
      .split_once(':')
      .and_then(|(guild, _)| guild.parse::<u64>().ok());
   let dm = number(&row, "type") == Some(DM);
   Room {
      guild,
      dm,
      system_dm: dm && with_discord(&row).await,
      held: match guild {
         Some(0) => Some(u64::MAX),
         Some(guild) => permissions(user, guild, channel, row).await,
         None => None,
      },
   }
}

async fn with_discord(row: &Value) -> bool {
   let id = match row.get("recipient_ids") {
      Some(ids) => ids.items().first().and_then(Value::unsigned),
      None => {
         row.get("recipients")
            .and_then(|people| number(people.items().first()?, "id"))
      },
   };
   let Some(id) = id else {
      return false;
   };
   id == DISCORD
      || cached("users", format!("{id:020}"))
         .await
         .and_then(|user| user.get("system")?.boolean())
         == Some(true)
}

/// Discord's permission resolution: owner, then the roles, then the channel's
/// overwrites, or its parent's for a thread.
async fn permissions(user: u64, guild: u64, channel: u64, row: Value) -> Option<u64> {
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
   let mine = cached("members", format!("{guild:020}:{user:020}"))
      .await?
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
