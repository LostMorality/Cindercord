//! What Discord's own check before a notification does, from the client's
//! cache.

use std::{
   cell::{
      self,
      RefCell,
   },
   collections::HashMap,
};

use crate::{
   rules::{
      self,
      Mentioned,
      Override,
      Rules,
      time,
   },
   sunbird::plugin::{
      host::{
         current_user,
         now,
         sleep,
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
   },
};

const SUPPRESS_NOTIFICATIONS: u64 = 1 << 12;
const BLOCKED: u64 = 2;
/// How long Discord takes at most to write an event to its cache.
pub const CACHE_LAG_MS: u32 = 5_000;

thread_local! {
   /// The settings of each server a message came from, private channels under
   /// `None`.
   static RULES: RefCell<HashMap<Option<u64>, Rules>> = RefCell::new(HashMap::new());
   /// Counts how often [`RULES`] was forgotten, so settings of the account
   /// before never land in it.
   static FORGOTTEN: cell::Cell<u64> = const { cell::Cell::new(0) };
}

pub fn forget() {
   RULES.take();
   FORGOTTEN.set(FORGOTTEN.get() + 1);
}

/// Takes the settings `USER_GUILD_SETTINGS_UPDATE` brought.
pub async fn update(settings: &Value) {
   let guild = unsigned(settings, "guild_id");
   let before = FORGOTTEN.get();
   let default = default_level(guild).await;
   if FORGOTTEN.get() != before {
      return;
   }
   RULES.with_borrow_mut(|rules| {
      rules.insert(guild, read_rules(guild, Some(settings), default));
   });
}

pub fn unsigned(value: &Value, key: &str) -> Option<u64> {
   value.get(key)?.unsigned()
}

pub fn on(value: &Value, key: &str) -> bool {
   value.get(key).and_then(|found| found.boolean()) == Some(true)
}

pub fn items(value: &Value, key: &str) -> Vec<Value> {
   value.get(key).map(|found| found.items()).unwrap_or_default()
}

fn ids(value: &Value, key: &str) -> Vec<u64> {
   items(value, key).iter().filter_map(Value::unsigned).collect()
}

/// The first cell `query` finds.
async fn cell(query: &str, args: Vec<String>) -> Option<Cell> {
   match sql(query.to_owned(), args).await {
      Ok(found) => found.rows.into_iter().next()?.into_iter().next(),
      Err(err) => {
         write(Level::Warn, &format!("reading the cache: {err}"));
         None
      },
   }
}

pub async fn row(query: &str, key: String) -> Option<Value> {
   match cell(query, vec![key]).await? {
      Cell::Text(text) => Value::parse(&text),
      _ => None,
   }
}

/// When the mute of a server's or a channel's settings ends, 0 without one.
fn muted_until(settings: &Value) -> u64 {
   if !on(settings, "muted") {
      return 0;
   }
   settings
      .get("mute_config")
      .and_then(|config| config.get("end_time")?.text())
      .and_then(|end| time(&end))
      .unwrap_or(u64::MAX)
}

fn read_rules(guild: Option<u64>, settings: Option<&Value>, default: Option<u64>) -> Rules {
   let Some(settings) = settings else {
      return Rules {
         default,
         ..Rules::default()
      };
   };
   Rules {
      muted_until: muted_until(settings),
      // Only a private channel's own override changes what it notifies about.
      level: guild.and_then(|_| unsigned(settings, "message_notifications")),
      default,
      suppress_everyone: on(settings, "suppress_everyone"),
      suppress_roles: on(settings, "suppress_roles"),
      overrides: items(settings, "channel_overrides")
         .iter()
         .filter_map(|channel| {
            Some((unsigned(channel, "channel_id")?, Override {
               muted_until: muted_until(channel),
               level:       unsigned(channel, "message_notifications"),
            }))
         })
         .collect(),
   }
}

/// The level members of `guild` start with, none while the cache lacks it.
async fn default_level(guild: Option<u64>) -> Option<u64> {
   let Some(guild) = guild else {
      return Some(rules::ALL);
   };
   let server = row(
      "SELECT CAST(v AS TEXT) FROM guilds WHERE k = ? LIMIT 1",
      format!("{guild:020}"),
   )
   .await?;
   server
      .get("properties")
      .and_then(|properties| unsigned(&properties, "default_message_notifications"))
      .or_else(|| unsigned(&server, "default_message_notifications"))
}

pub fn set_default(guild: Option<u64>, default: Option<u64>) {
   RULES.with_borrow_mut(|rules| {
      if let Some(known) = rules.get_mut(&guild)
         && default.is_some()
      {
         known.default = default;
      }
   });
}

async fn rules_of(guild: Option<u64>) -> Rules {
   let account = current_user();
   if let Some(mut known) = RULES.with_borrow(|rules| rules.get(&guild).cloned()) {
      if known.default.is_none() {
         // A server just joined reaches the cache after its first messages.
         known.default = default_level(guild).await;
         if current_user() == account {
            set_default(guild, known.default);
         }
      }
      return known;
   }
   let settings = row(
      "SELECT CAST(v AS TEXT) FROM user_guild_settings WHERE \
       coalesce(json_extract(CAST(v AS TEXT), '$.guild_id'), '') || '' = ? LIMIT 1",
      guild.map(|guild| guild.to_string()).unwrap_or_default(),
   )
   .await;
   let found = read_rules(guild, settings.as_ref(), default_level(guild).await);
   if current_user() != account {
      return found;
   }
   // An update that came meanwhile is newer than the cache.
   RULES.with_borrow_mut(|rules| rules.entry(guild).or_insert(found).clone())
}

pub struct Channel {
   pub guild:  Option<u64>,
   pub kind:   u64,
   pub name:   String,
   /// Who a private channel is with.
   pub others: Vec<u64>,
   parent:     Option<u64>,
}

impl Channel {
   pub async fn find(id: u64) -> Option<Self> {
      let channel = row(
         "SELECT CAST(v AS TEXT) FROM channels WHERE k LIKE ? LIMIT 1",
         format!("%{id:020}"),
      )
      .await?;
      Some(Self {
         guild:  unsigned(&channel, "guild_id"),
         kind:   unsigned(&channel, "type")?,
         name:   channel.get("name").and_then(|name| name.text()).unwrap_or_default(),
         others: ids(&channel, "recipient_ids"),
         parent: unsigned(&channel, "parent_id"),
      })
   }

   const fn thread(&self) -> bool {
      matches!(self.kind, 10..=12)
   }
}

async fn has_role(guild: Option<u64>, me: u64, roles: &[u64]) -> bool {
   let Some(guild) = guild.filter(|_| !roles.is_empty()) else {
      return false;
   };
   row(
      "SELECT CAST(v AS TEXT) FROM members WHERE k = ? LIMIT 1",
      format!("{guild:020}:{me:020}"),
   )
   .await
   .is_some_and(|member| ids(&member, "roles").iter().any(|role| roles.contains(role)))
}

async fn silenced(author: u64) -> bool {
   row(
      "SELECT CAST(v AS TEXT) FROM relationships WHERE k = ? LIMIT 1",
      format!("{author:020}"),
   )
   .await
   .is_some_and(|known| unsigned(&known, "type") == Some(BLOCKED) || on(&known, "user_ignored"))
}

/// A protobuf varint at the start of `bytes`, and its length.
fn varint(bytes: &[u8]) -> Option<(u64, usize)> {
   let mut value = 0;
   for (index, byte) in bytes.iter().enumerate().take(10) {
      value |= u64::from(byte & 0x7F) << (7 * index);
      if byte & 0x80 == 0 {
         return Some((value, index + 1));
      }
   }
   None
}

/// The bytes of the first length-delimited field `number` of a protobuf.
fn proto_field(mut bytes: &[u8], number: u64) -> Option<&[u8]> {
   while !bytes.is_empty() {
      let (key, used) = varint(bytes)?;
      bytes = bytes.get(used..)?;
      let size = match key & 7 {
         0 => varint(bytes)?.1,
         1 => 8,
         5 => 4,
         2 => {
            let (len, used) = varint(bytes)?;
            let end = used.checked_add(usize::try_from(len).ok()?)?;
            let body = bytes.get(used..end)?;
            if key >> 3 == number {
               return Some(body);
            }
            end
         },
         _ => return None,
      };
      bytes = bytes.get(size..)?;
   }
   None
}

/// Whether the account is on Do Not Disturb, `status` (11) of its settings
/// holding `status` (1), a string value (1).
async fn do_not_disturb() -> bool {
   let settings = cell(
      "SELECT v FROM user_settings_proto WHERE k = 'settings.preloaded' LIMIT 1",
      Vec::new(),
   )
   .await;
   let Some(Cell::Blob(settings)) = settings else {
      return false;
   };
   proto_field(&settings, 11)
      .and_then(|status| proto_field(status, 1))
      .and_then(|status| proto_field(status, 1))
      == Some(b"dnd")
}

/// The channel of `message` when Discord notifies about it.
pub async fn notified(message: &Value) -> Option<Channel> {
   let (me, channel) = (current_user()?, unsigned(message, "channel_id")?);
   let author = unsigned(&message.get("author")?, "id")?;
   if author == me || unsigned(message, "flags").unwrap_or(0) & SUPPRESS_NOTIFICATIONS != 0 {
      return None;
   }
   let guild = unsigned(message, "guild_id");
   let rules = rules_of(guild).await;
   let user = items(message, "mentions")
      .iter()
      .any(|mention| unsigned(mention, "id") == Some(me));
   let by = Mentioned {
      user,
      everyone: on(message, "mention_everyone"),
      role: !user && has_role(guild, me, &ids(message, "mention_roles")).await,
   };
   if !rules.could_notify(by, now()) {
      return None;
   }
   let mut found = Channel::find(channel).await;
   if found.is_none() && guild.is_none() {
      // Someone's first message comes with a DM that isn't in the cache yet.
      sleep(CACHE_LAG_MS).await;
      found = Channel::find(channel).await;
   }
   // One the account in front doesn't have came for another account.
   let found = found?;
   if !rules.notifies(channel, found.parent, found.thread(), by, now())
      || silenced(author).await
      || do_not_disturb().await
   {
      return None;
   }
   Some(found)
}
