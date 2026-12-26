//! Whether Discord notifies about a message, which plugins here aren't told,
//! from the account's notification settings.

use std::{
   cell::{
      Cell as Flag,
      RefCell,
   },
   collections::HashMap,
};

use sunbird::plugin::{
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
   ui::{
      current_place,
      window_focused,
   },
};

use crate::{
   rules::{
      self,
      Mentioned,
      Override,
      Rules,
      time,
   },
   sunbird,
};

const SUPPRESS_NOTIFICATIONS: u64 = 1 << 12;
const BLOCKED: u64 = 2;
/// The flags of a thread the account joined that pick its level.
const THREAD_LEVELS: [(u64, u64); 3] = [
   (1 << 1, rules::ALL),
   (1 << 2, rules::MENTIONS),
   (1 << 3, rules::NOTHING),
];
/// Discord writes a change to its cache within a few seconds.
pub const CACHE_LAG_MS: u32 = 5_000;

thread_local! {
   /// The settings of each server a message came from, private channels under
   /// `None`.
   static RULES: RefCell<HashMap<Option<u64>, Rules>> = RefCell::new(HashMap::new());
   /// The account's own settings of the threads it joined, which only come with
   /// events.
   static THREADS: RefCell<HashMap<u64, Override>> = RefCell::new(HashMap::new());
   /// Goes up with every account switch, so reads for the last one are dropped.
   static ACCOUNT: Flag<u64> = const { Flag::new(0) };
}

/// The cache could not be read, which [`cell`] logged. What it would have said
/// is unknown, unlike a row it lacks.
struct Unread;

pub fn unsigned(value: &Value, key: &str) -> Option<u64> {
   value.get(key)?.unsigned()
}

pub fn on(value: &Value, key: &str) -> bool {
   value.get(key).and_then(|found| found.boolean()) == Some(true)
}

pub fn items(value: &Value, key: &str) -> Vec<Value> {
   value
      .get(key)
      .map(|found| found.items())
      .unwrap_or_default()
}

fn ids(value: &Value, key: &str) -> Vec<u64> {
   items(value, key)
      .iter()
      .filter_map(Value::unsigned)
      .collect()
}

/// The first cell `query` finds.
async fn cell(query: &str, args: Vec<String>) -> Result<Option<Cell>, Unread> {
   match sql(query.to_owned(), args).await {
      Ok(found) => {
         Ok(found
            .rows
            .into_iter()
            .next()
            .and_then(|row| row.into_iter().next()))
      },
      Err(err) => {
         write(Level::Warn, &format!("reading the cache: {err}"));
         Err(Unread)
      },
   }
}

async fn row(query: &str, key: String) -> Result<Option<Value>, Unread> {
   Ok(match cell(query, vec![key]).await? {
      Some(Cell::Text(text)) => Value::parse(&text),
      _ => None,
   })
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
async fn default_level(guild: Option<u64>) -> Result<Option<u64>, Unread> {
   let Some(guild) = guild else {
      return Ok(Some(rules::ALL));
   };
   let Some(server) = row(
      "SELECT CAST(v AS TEXT) FROM guilds WHERE k = ? LIMIT 1",
      format!("{guild:020}"),
   )
   .await?
   else {
      return Ok(None);
   };
   Ok(server
      .get("properties")
      .and_then(|properties| unsigned(&properties, "default_message_notifications"))
      .or_else(|| unsigned(&server, "default_message_notifications")))
}

fn set_default(guild: Option<u64>, default: Option<u64>) {
   RULES.with_borrow_mut(|rules| {
      if let Some(known) = rules.get_mut(&guild)
         && default.is_some()
      {
         known.default = default;
      }
   });
}

async fn rules_of(guild: Option<u64>) -> Result<Rules, Unread> {
   let account = ACCOUNT.get();
   if let Some(mut known) = RULES.with_borrow(|rules| rules.get(&guild).cloned()) {
      if known.default.is_none() {
         // A server just joined reaches the cache after its first messages.
         known.default = default_level(guild).await?;
         if ACCOUNT.get() == account {
            // Whatever an event changed meanwhile is newer.
            RULES.with_borrow_mut(|rules| {
               if let Some(newer) = rules.get_mut(&guild) {
                  newer.default = newer.default.or(known.default);
                  known = newer.clone();
               }
            });
         }
      }
      return Ok(known);
   }
   let settings = row(
      "SELECT CAST(v AS TEXT) FROM user_guild_settings WHERE coalesce(json_extract(CAST(v AS \
       TEXT), '$.guild_id'), '') || '' = ? LIMIT 1",
      guild.map(|guild| guild.to_string()).unwrap_or_default(),
   )
   .await?;
   let found = read_rules(guild, settings.as_ref(), default_level(guild).await?);
   if ACCOUNT.get() != account {
      return Ok(found);
   }
   // An update that came meanwhile is newer than the cache.
   Ok(RULES.with_borrow_mut(|rules| rules.entry(guild).or_insert(found).clone()))
}

struct Channel {
   parent: Option<u64>,
   kind:   u64,
}

impl Channel {
   async fn find(id: u64) -> Result<Option<Self>, Unread> {
      let channel = row(
         "SELECT CAST(v AS TEXT) FROM channels WHERE k LIKE ? LIMIT 1",
         format!("%{id:020}"),
      )
      .await?;
      Ok(channel.and_then(|channel| {
         Some(Self {
            parent: unsigned(&channel, "parent_id"),
            kind:   unsigned(&channel, "type")?,
         })
      }))
   }

   const fn thread(&self) -> bool {
      matches!(self.kind, 10..=12)
   }
}

async fn has_role(guild: Option<u64>, me: u64, roles: &[u64]) -> Result<bool, Unread> {
   let Some(guild) = guild.filter(|_| !roles.is_empty()) else {
      return Ok(false);
   };
   let member = row(
      "SELECT CAST(v AS TEXT) FROM members WHERE k = ? LIMIT 1",
      format!("{guild:020}:{me:020}"),
   )
   .await?;
   Ok(member.is_some_and(|member| {
      ids(&member, "roles")
         .iter()
         .any(|role| roles.contains(role))
   }))
}

async fn silenced(author: u64) -> Result<bool, Unread> {
   let known = row(
      "SELECT CAST(v AS TEXT) FROM relationships WHERE k = ? LIMIT 1",
      format!("{author:020}"),
   )
   .await?;
   Ok(known
      .is_some_and(|known| unsigned(&known, "type") == Some(BLOCKED) || on(&known, "user_ignored")))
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
async fn do_not_disturb() -> Result<bool, Unread> {
   let settings = cell(
      "SELECT v FROM user_settings_proto WHERE k = 'settings.preloaded' LIMIT 1",
      Vec::new(),
   )
   .await?;
   let Some(Cell::Blob(settings)) = settings else {
      return Ok(false);
   };
   Ok(proto_field(&settings, 11)
      .and_then(|status| proto_field(status, 1))
      .and_then(|status| proto_field(status, 1))
      == Some(b"dnd"))
}

fn thread(channel: u64) -> Override {
   THREADS.with_borrow(|threads| threads.get(&channel).copied().unwrap_or_default())
}

/// Takes the account's `member` object of thread `id`.
fn learn_thread(id: Option<u64>, member: &Value) {
   // It can be left out where it is always the account's own.
   if unsigned(member, "user_id").is_some_and(|user| current_user().is_some_and(|me| me != user)) {
      return;
   }
   if let Some(id) = id {
      let flags = unsigned(member, "flags").unwrap_or(0);
      THREADS.with_borrow_mut(|threads| {
         threads.insert(id, Override {
            muted_until: muted_until(member),
            level:       THREAD_LEVELS
               .iter()
               .find(|(flag, _)| flags & flag != 0)
               .map(|(_, level)| *level),
         });
      });
   }
}

/// A thread that came with the account's `member` object in it.
pub fn thread_created(thread: &Value) {
   if let Some(member) = thread.get("member") {
      learn_thread(unsigned(thread, "id"), &member);
   }
}

pub fn thread_changed(member: &Value) {
   learn_thread(unsigned(member, "id"), member);
}

pub fn threads_listed(list: &Value) {
   items(list, "threads").iter().for_each(thread_created);
   items(list, "members").iter().for_each(thread_changed);
}

/// Forgets the thread of a `THREAD_MEMBERS_UPDATE` the account is no longer in.
pub fn thread_members(update: &Value) {
   if current_user().is_some_and(|me| ids(update, "removed_member_ids").contains(&me)) {
      thread_gone(update);
   }
}

pub fn thread_gone(thread: &Value) {
   if let Some(id) = unsigned(thread, "id") {
      THREADS.with_borrow_mut(|threads| threads.remove(&id));
   }
}

/// Starts over with the threads READY lists.
pub fn signed_in(ready: &Value) {
   THREADS.take();
   for guild in items(ready, "guilds") {
      items(&guild, "threads").iter().for_each(thread_created);
   }
}

fn mentions(message: &Value, me: u64) -> bool {
   items(message, "mentions")
      .iter()
      .any(|user| unsigned(user, "id") == Some(me))
}

/// Has the settings of `guild` at hand for [`could_notify`].
pub async fn learn(guild: u64) {
   let known = RULES.with_borrow(|rules| {
      rules
         .get(&Some(guild))
         .is_some_and(|rules| rules.default.is_some())
   });
   if !known {
      // One left unread is tried again with the next message.
      let _ = rules_of(Some(guild)).await;
   }
}

/// Whether a server's `message` could notify, by what is known without
/// reading the cache.
pub fn could_notify(message: &Value) -> bool {
   let Some(me) = current_user() else {
      return false;
   };
   let by = Mentioned {
      user:     mentions(message, me),
      everyone: on(message, "mention_everyone"),
      role:     !items(message, "mention_roles").is_empty(),
   };
   let own = unsigned(message, "channel_id").map_or_else(Override::default, thread);
   if own.level == Some(rules::NOTHING) || own.muted_until > now() {
      return false;
   }
   own.level == Some(rules::ALL)
      || RULES.with_borrow(|rules| {
         rules
            .get(&unsigned(message, "guild_id"))
            .map_or(by.user || by.everyone || by.role, |rules| {
               rules.could_notify(by, now())
            })
      })
}

async fn judged(message: &Value, channel: u64, me: u64) -> Result<bool, Unread> {
   let Some(author) = message
      .get("author")
      .and_then(|author| unsigned(&author, "id"))
   else {
      return Ok(false);
   };
   if author == me || unsigned(message, "flags").unwrap_or(0) & SUPPRESS_NOTIFICATIONS != 0 {
      return Ok(false);
   }
   let guild = unsigned(message, "guild_id");
   let rules = rules_of(guild).await?;
   let user = mentions(message, me);
   let by = Mentioned {
      user,
      everyone: on(message, "mention_everyone"),
      role: !user && has_role(guild, me, &ids(message, "mention_roles")).await?,
   };
   if thread(channel).level != Some(rules::ALL) && !rules.could_notify(by, now()) {
      return Ok(false);
   }
   let mut found = Channel::find(channel).await?;
   if found.is_none() && guild.is_none() {
      // Someone's first message comes with a DM that isn't in the cache yet.
      sleep(CACHE_LAG_MS).await;
      found = Channel::find(channel).await?;
   }
   // One the account in front doesn't have came for another account.
   let Some(found) = found else {
      return Ok(false);
   };
   Ok(
      rules.notifies(
         channel,
         found.parent,
         found.thread(),
         thread(channel),
         by,
         now(),
      )
         && !silenced(author).await?
         && !do_not_disturb().await?,
   )
}

/// Whether Discord notifies about `message`, which it doesn't while its channel
/// is being read.
pub async fn notifies(message: &Value) -> bool {
   let (Some(channel), Some(me)) = (unsigned(message, "channel_id"), current_user()) else {
      return false;
   };
   if current_place().channel == Some(channel) && window_focused() != Some(false) {
      return false;
   }
   judged(message, channel, me).await.unwrap_or(false)
}

/// Has every setting read again.
pub fn forget() {
   RULES.take();
}

pub fn switched() {
   ACCOUNT.set(ACCOUNT.get() + 1);
   THREADS.take();
   forget();
}

/// Takes new notification settings of a server, or of the private channels.
pub fn settings_changed(settings: &Value) {
   let guild = unsigned(settings, "guild_id");
   RULES.with_borrow_mut(|rules| {
      // One not known yet is read with the next message.
      let default = rules.get(&guild).and_then(|known| known.default);
      rules.insert(guild, read_rules(guild, Some(settings), default));
   });
}

pub fn server_changed(server: &Value) {
   if let Some(guild) = unsigned(server, "id") {
      set_default(
         Some(guild),
         unsigned(server, "default_message_notifications"),
      );
   }
}
