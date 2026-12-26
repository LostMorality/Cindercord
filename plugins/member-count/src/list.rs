//! The counts over the member list: who is online in the open channel, all
//! members, and who is in voice channels the account sees.

use std::{
   cell::RefCell,
   collections::HashMap,
};

use sunbird::plugin::{
   gateway::{
      Payload,
      voice_states,
   },
   host::current_user,
   json::Value,
   stores::{
      Cell,
      sql,
   },
   types::Place,
   ui::current_place,
};

use crate::sunbird;

/// The permission to see a channel, and the one that grants every other.
const VIEW: u64 = 1 << 10;
const ADMINISTRATOR: u64 = 1 << 3;

/// Who is online per list Discord sent, by server and the list's id, and per
/// thread.
#[derive(Default)]
struct Lists {
   online:  HashMap<(u64, String), u64>,
   threads: HashMap<u64, u64>,
   /// The last list sent for each server, which the original falls back on.
   last:    HashMap<u64, u64>,
   members: HashMap<u64, u64>,
}

thread_local! {
   static LISTS: RefCell<Lists> = RefCell::default();
}

/// What the widget shows for a channel.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Shown {
   pub guild:  u64,
   pub online: Option<u64>,
   pub total:  Option<u64>,
   pub voice:  u64,
}

fn number(value: &Value, key: &str) -> u64 {
   value
      .get(key)
      .and_then(|value| value.unsigned())
      .unwrap_or(0)
}

/// Notes the counts of a member list. Tells the server it is of.
pub fn note(payload: &Payload) -> Option<u64> {
   let json = payload.json();
   let guild = json.get("guild_id")?.unsigned()?;
   LISTS.with_borrow_mut(|lists| {
      if let Some(thread) = json.get("thread_id").and_then(|id| id.unsigned()) {
         let online = json
            .get("members")?
            .items()
            .iter()
            .filter(|member| {
               member
                  .get("presence")
                  .and_then(|presence| presence.get("status")?.text())
                  .is_some_and(|status| status != "offline" && status != "invisible")
            })
            .count();
         lists.threads.insert(thread, online as u64);
         return Some(guild);
      }
      let groups = json.get("groups")?.items();
      let online = groups
         .iter()
         .filter(|group| {
            group
               .get("id")
               .and_then(|id| id.text())
               .is_none_or(|id| id != "offline")
         })
         .map(|group| number(group, "count"))
         .sum();
      let list = json.get("id").and_then(|id| id.text()).unwrap_or_default();
      lists.online.insert((guild, list), online);
      lists.last.insert(guild, online);
      if let Some(members) = json.get("member_count").and_then(|count| count.unsigned()) {
         lists.members.insert(guild, members);
      }
      Some(guild)
   })
}

fn text(cell: &Cell) -> Option<String> {
   match cell {
      Cell::Text(text) => Some(text.clone()),
      Cell::Blob(bytes) => String::from_utf8(bytes.clone()).ok(),
      _ => None,
   }
}

/// The JSON of `table` under `keys`, by key.
async fn rows(table: &str, keys: Vec<String>) -> HashMap<String, Value> {
   if keys.is_empty() {
      return HashMap::new();
   }
   let marks = vec!["?"; keys.len()].join(",");
   read(
      format!("SELECT k, CAST(v AS TEXT) FROM {table} WHERE k IN ({marks})"),
      keys,
   )
   .await
}

async fn read(query: String, args: Vec<String>) -> HashMap<String, Value> {
   let Ok(rows) = sql(query, args).await else {
      return HashMap::new();
   };
   rows
      .rows
      .iter()
      .filter_map(|row| Some((text(row.first()?)?, Value::parse(&text(row.get(1)?)?)?)))
      .collect()
}

/// One role's or person's say on a channel.
#[derive(Clone, Copy)]
pub struct Overwrite {
   id:    u64,
   allow: u64,
   deny:  u64,
}

fn overwrites(value: Option<&Value>) -> Vec<Overwrite> {
   let list = value.map(|value| {
      match value.get("permission_overwrites") {
         Some(list) => list.items(),
         None => value.items(),
      }
   });
   list
      .unwrap_or_default()
      .iter()
      .map(|entry| {
         Overwrite {
            id:    number(entry, "id"),
            allow: number(entry, "allow"),
            deny:  number(entry, "deny"),
         }
      })
      .collect()
}

/// Whether someone with `base` permissions and `roles` sees a channel.
fn sees(base: u64, overwrites: &[Overwrite], guild: u64, roles: &[u64], user: u64) -> bool {
   if base & ADMINISTRATOR != 0 {
      return true;
   }
   let apply = |held: u64, ids: &dyn Fn(u64) -> bool| {
      let (allow, deny) = overwrites
         .iter()
         .filter(|entry| ids(entry.id))
         .fold((0, 0), |(allow, deny), entry| {
            (allow | entry.allow, deny | entry.deny)
         });
      held & !deny | allow
   };
   let held = apply(base, &|id| id == guild);
   let held = apply(held, &|id| id != guild && roles.contains(&id));
   apply(held, &|id| id == user) & VIEW != 0
}

/// The id Discord gives a channel's member list, shared by the channels the
/// same people see. One that keeps anyone out has its own, even where everyone
/// else sees it.
fn list_id(everyone: u64, overwrites: &[Overwrite]) -> String {
   if everyone & VIEW != 0 && !overwrites.iter().any(|entry| entry.deny & VIEW != 0) {
      return "everyone".to_owned();
   }
   let mut parts = overwrites
      .iter()
      .filter_map(|entry| {
         if entry.allow & VIEW != 0 {
            Some(format!("allow:{}", entry.id))
         } else {
            (entry.deny & VIEW != 0).then(|| format!("deny:{}", entry.id))
         }
      })
      .collect::<Vec<_>>();
   parts.sort_unstable();
   murmur3(parts.join(",").as_bytes()).to_string()
}

/// 32-bit MurmurHash3 with seed 0.
fn murmur3(bytes: &[u8]) -> u32 {
   let mix = |word: u32| word.wrapping_mul(0xCC9E_2D51).rotate_left(15).wrapping_mul(0x1B87_3593);
   let mut hash = 0u32;
   let mut chunks = bytes.chunks_exact(4);
   for chunk in &mut chunks {
      let word = chunk
         .iter()
         .rev()
         .fold(0, |word, byte| word << 8 | u32::from(*byte));
      hash = (hash ^ mix(word))
         .rotate_left(13)
         .wrapping_mul(5)
         .wrapping_add(0xE654_6B64);
   }
   let tail = chunks
      .remainder()
      .iter()
      .rev()
      .fold(0, |word, byte| word << 8 | u32::from(*byte));
   if tail != 0 {
      hash ^= mix(tail);
   }
   hash ^= bytes.len() as u32;
   hash = (hash ^ hash >> 16).wrapping_mul(0x85EB_CA6B);
   hash = (hash ^ hash >> 13).wrapping_mul(0xC2B2_AE35);
   hash ^ hash >> 16
}

/// The counts for `channel`, which is open, or none outside servers.
pub async fn count(channel: u64, with_voice: bool) -> Option<Shown> {
   let Place { guild, .. } = current_place();
   let guild = guild?;
   let voices = voice_states(None)
      .into_iter()
      .filter(|state| with_voice && state.guild == Some(guild))
      .map(|state| state.channel)
      .collect::<Vec<_>>();
   let me = current_user().unwrap_or(0);
   let key = |id: u64| format!("{guild:020}:{id:020}");
   let server = rows("guilds", vec![format!("{guild:020}")])
      .await
      .into_values()
      .next();
   let mut permissions = server
      .as_ref()
      .and_then(|server| server.get("roles"))
      .map(|roles| roles.items())
      .unwrap_or_default();
   if permissions.is_empty() {
      permissions = read(
         "SELECT k, CAST(v AS TEXT) FROM roles WHERE k > ? AND k < ?".to_owned(),
         vec![format!("{guild:020}:"), format!("{guild:020};")],
      )
      .await
      .into_values()
      .collect();
   }
   let of = |id: u64| {
      permissions
         .iter()
         .find(|role| number(role, "id") == id)
         .map_or(0, |role| number(role, "permissions"))
   };
   let everyone = of(guild);
   let mine = rows("members", vec![key(me)])
      .await
      .into_values()
      .next()
      .and_then(|member| member.get("roles"))
      .map(|roles| roles.items().iter().filter_map(Value::unsigned).collect::<Vec<_>>())
      .unwrap_or_default();
   let base = if server.is_some_and(|server| number(&server, "owner_id") == me) {
      ADMINISTRATOR
   } else {
      mine.iter().fold(everyone, |held, role| held | of(*role))
   };
   let mut keys = voices.iter().chain([&channel]).map(|id| key(*id)).collect::<Vec<_>>();
   keys.sort_unstable();
   keys.dedup();
   let held = rows("channel_overwrites", keys.clone()).await;
   let channels = rows("channels", keys).await;
   let on = |id: u64| {
      let key = key(id);
      overwrites(held.get(&key).or_else(|| channels.get(&key)))
   };
   let voice = voices
      .iter()
      .filter(|&&id| sees(base, &on(id), guild, &mine, me))
      .count();
   let list = list_id(everyone, &on(channel));
   Some(LISTS.with_borrow(|lists| {
      Shown {
         guild,
         online: lists
            .threads
            .get(&channel)
            .or_else(|| lists.online.get(&(guild, list)))
            .or_else(|| lists.last.get(&guild))
            .copied(),
         total: lists.members.get(&guild).copied(),
         voice: voice as u64,
      }
   }))
}

/// Forgets what an account that signed out was sent.
pub fn forget() {
   LISTS.take();
}
