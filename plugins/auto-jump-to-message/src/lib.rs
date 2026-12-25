//! Port of Equicord's AutoJumpToMessage by k304.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/autoJumpToMessage
//!
//! The original follows the event Discord raises for each message it notifies
//! about. Plugins here don't get that one, so `rules` decides it from the
//! account's notification settings.

mod rules;

use std::{
   cell::{
      Cell as Flag,
      RefCell,
   },
   collections::HashMap,
};

use rules::{
   Mentioned,
   Override,
   Rules,
   time,
};
use sunbird::plugin::{
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      current_user,
      defer,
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
      open_url,
      window_focused,
   },
};
use sunbird_sdk::Event;

const SUPPRESS_NOTIFICATIONS: u64 = 1 << 12;
const BLOCKED: u64 = 2;
/// Discord writes a change to its cache within a few seconds.
const CACHE_LAG_MS: u32 = 5_000;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "onlyWhenUnfocused",
      title = "Only When Unfocused",
      description = "Only automatically jump to messages when Discord's window is unfocused.",
      default = true
   )]
   only_when_unfocused: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Message,
   Ready,
   Settings,
   Server,
}

thread_local! {
   static HOOKS: RefCell<Vec<Subscription>> = const { RefCell::new(Vec::new()) };
   /// The settings of each server a message came from, private channels under
   /// `None`.
   static RULES: RefCell<HashMap<Option<u64>, Rules>> = RefCell::new(HashMap::new());
   /// Goes up with every account switch, so reads for the last one are dropped.
   static ACCOUNT: Flag<u64> = const { Flag::new(0) };
}

/// The cache could not be read, which [`cell`] logged. What it would have said
/// is unknown, unlike a row it lacks.
struct Unread;

fn unsigned(value: &Value, key: &str) -> Option<u64> {
   value.get(key)?.unsigned()
}

fn on(value: &Value, key: &str) -> bool {
   value.get(key).and_then(|found| found.boolean()) == Some(true)
}

fn items(value: &Value, key: &str) -> Vec<Value> {
   value.get(key).map(|found| found.items()).unwrap_or_default()
}

fn ids(value: &Value, key: &str) -> Vec<u64> {
   items(value, key).iter().filter_map(Value::unsigned).collect()
}

/// The first cell `query` finds.
async fn cell(query: &str, args: Vec<String>) -> Result<Option<Cell>, Unread> {
   match sql(query.to_owned(), args).await {
      Ok(found) => Ok(found.rows.into_iter().next().and_then(|row| row.into_iter().next())),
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
            set_default(guild, known.default);
         }
      }
      return Ok(known);
   }
   let settings = row(
      "SELECT CAST(v AS TEXT) FROM user_guild_settings WHERE \
       coalesce(json_extract(CAST(v AS TEXT), '$.guild_id'), '') || '' = ? LIMIT 1",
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
   guild:  Option<u64>,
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
            guild:  unsigned(&channel, "guild_id"),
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
   Ok(member.is_some_and(|member| ids(&member, "roles").iter().any(|role| roles.contains(role))))
}

async fn silenced(author: u64) -> Result<bool, Unread> {
   let known = row(
      "SELECT CAST(v AS TEXT) FROM relationships WHERE k = ? LIMIT 1",
      format!("{author:020}"),
   )
   .await?;
   Ok(known.is_some_and(|known| {
      unsigned(&known, "type") == Some(BLOCKED) || on(&known, "user_ignored")
   }))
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

fn open_already(channel: u64) -> bool {
   current_place().channel == Some(channel)
}

/// The server of `channel` when Discord notifies about `message` in it.
async fn notified(message: &Value, channel: u64, me: u64) -> Result<Option<Option<u64>>, Unread> {
   let Some(author) = message.get("author").and_then(|author| unsigned(&author, "id")) else {
      return Ok(None);
   };
   if author == me || unsigned(message, "flags").unwrap_or(0) & SUPPRESS_NOTIFICATIONS != 0 {
      return Ok(None);
   }
   let guild = unsigned(message, "guild_id");
   let rules = rules_of(guild).await?;
   let user = items(message, "mentions")
      .iter()
      .any(|mention| unsigned(mention, "id") == Some(me));
   let by = Mentioned {
      user,
      everyone: on(message, "mention_everyone"),
      role: !user && has_role(guild, me, &ids(message, "mention_roles")).await?,
   };
   if !rules.could_notify(by, now()) {
      return Ok(None);
   }
   let mut found = Channel::find(channel).await?;
   if found.is_none() && guild.is_none() {
      // Someone's first message comes with a DM that isn't in the cache yet.
      sleep(CACHE_LAG_MS).await;
      found = Channel::find(channel).await?;
   }
   // One the account in front doesn't have came for another account.
   let Some(found) = found else {
      return Ok(None);
   };
   if !rules.notifies(channel, found.parent, found.thread(), by, now())
      || silenced(author).await?
      || do_not_disturb().await?
   {
      return Ok(None);
   }
   Ok(Some(found.guild))
}

async fn follow(message: &Value) {
   let (Some(channel), Some(me)) = (unsigned(message, "channel_id"), current_user()) else {
      return;
   };
   if open_already(channel) {
      return;
   }
   let Ok(Some(guild)) = notified(message, channel, me).await else {
      return;
   };
   // Where it can't be told, a jump could move someone who is reading.
   if Options::load().only_when_unfocused && window_focused() != Some(false) {
      return;
   }
   if open_already(channel) || current_user() != Some(me) {
      return;
   }
   let guild = guild.map_or_else(|| "@me".to_owned(), |guild| guild.to_string());
   if let Err(err) = open_url(&format!("discord://-/channels/{guild}/{channel}")) {
      write(Level::Warn, &format!("opening channel: {}", err.name()));
   }
}

struct AutoJumpToMessage;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [gateway],
   settings: Options,
   description: "Automatically opens the channel from new messages.",
   version: "1.0.0",
   min_sunbird: "2026.12.24.1700",
   author: "k304",
   tags: Hook,
)]
impl Plugin for AutoJumpToMessage {
   async fn init() -> Result<(), String> {
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let mut hooks = vec![
         subscribe(Hook::Message.into(), Event::MessageCreate.name(), all)?,
         subscribe(Hook::Ready.into(), Event::Ready.name(), all)?,
         subscribe(Hook::Settings.into(), "USER_GUILD_SETTINGS_UPDATE", all)?,
      ];
      match subscribe(Hook::Server.into(), "GUILD_UPDATE", all) {
         Ok(hook) => hooks.push(hook),
         Err(err) => write(Level::Warn, &format!("GUILD_UPDATE: {}", err.name())),
      }
      HOOKS.set(hooks);
      Ok(())
   }

   async fn deferred(_tag: Hook, _id: u64) {
      sleep(CACHE_LAG_MS).await;
      RULES.take();
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      match tag {
         Hook::Message => follow(&payload.json()).await,
         // The settings may have changed on another device meanwhile.
         Hook::Ready => {
            RULES.take();
            defer(Hook::Ready.into(), 0);
         },
         Hook::Settings => {
            let settings = payload.json();
            let guild = unsigned(&settings, "guild_id");
            let account = ACCOUNT.get();
            // One left unknown is read again with the next message.
            let default = default_level(guild).await.unwrap_or(None);
            if ACCOUNT.get() == account {
               RULES.with_borrow_mut(|rules| {
                  rules.insert(guild, read_rules(guild, Some(&settings), default));
               });
            }
         },
         Hook::Server => {
            let server = payload.json();
            if let Some(guild) = unsigned(&server, "id") {
               set_default(Some(guild), unsigned(&server, "default_message_notifications"));
            }
         },
      }
   }

   async fn account_switched(_user: u64) {
      ACCOUNT.set(ACCOUNT.get() + 1);
      RULES.take();
   }
}
