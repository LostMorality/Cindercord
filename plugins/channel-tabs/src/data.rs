//! What Discord's cache says about the channels in the bar: names, pictures and
//! what is unread.

use std::collections::{
   BTreeMap,
   HashMap,
   HashSet,
};

use crate::{
   sunbird::plugin::{
      json::{
         Kind,
         Value,
      },
      stores::{
         Cell,
         sql,
      },
   },
   tabs::{
      HOME,
      Tab,
   },
};

/// The permission to see a channel.
const VIEW: u64 = 1 << 10;
const DISCORD_EPOCH: u64 = 1_420_070_400_000;
const DM: u64 = 1;
const GROUP: u64 = 3;
const NO_PICTURE: &str = "https://discord.com/assets/c6851bd0b03f1cca5a8c1e720ea6ea17.png";

#[derive(Clone, Default)]
pub struct Channel {
   pub kind:    u64,
   pub guild:   u64,
   pub name:    String,
   /// The icon of its type.
   pub glyph:   &'static str,
   /// The person's or group's.
   pub picture: Option<String>,
   /// The person a DM is with.
   pub person:  Option<u64>,
   /// The user name of the first person in a DM or group.
   pub account: Option<String>,
   last:        u64,
}

impl Channel {
   pub const fn is_dm(&self) -> bool {
      self.kind == DM
   }

   pub const fn is_group(&self) -> bool {
      self.kind == GROUP
   }
}

#[derive(Clone, Default)]
pub struct Guild {
   pub name:    String,
   pub picture: Option<String>,
   joined:      u64,
}

#[derive(Clone, Copy, Default)]
struct Read {
   acked:    u64,
   last:     u64,
   mentions: u64,
   /// Up to where it was read before marked unread by hand, which the cache
   /// may not have yet.
   undone:   u64,
}

#[derive(Default)]
pub struct Data {
   channels:   HashMap<String, Channel>,
   guilds:     HashMap<String, Guild>,
   reads:      HashMap<String, Read>,
   /// The messages that came since a channel was last read, which the cache
   /// doesn't count.
   pub counts: HashMap<String, u32>,
   /// The last count each unread channel had, which outlives a restart.
   pub known:  BTreeMap<String, u32>,
}

/// The messages of some channels that are waiting.
#[derive(Clone, Copy, Default)]
pub struct Waiting {
   pub count:   u64,
   pub mention: bool,
   /// Whether there may be more than `count`.
   pub more:    bool,
}

impl Waiting {
   pub fn text(self) -> Option<String> {
      match self.count {
         0 => None,
         count if self.more => Some(format!("{count}+")),
         count => Some(count.to_string()),
      }
   }
}

fn number(value: &Value, key: &str) -> u64 {
   value
      .get(key)
      .and_then(|value| value.unsigned())
      .unwrap_or(0)
}

fn words(value: &Value, key: &str) -> Option<String> {
   value.get(key)?.text().filter(|text| !text.is_empty())
}

fn yes(value: &Value, key: &str) -> bool {
   value
      .get(key)
      .and_then(|value| value.boolean())
      .unwrap_or(false)
}

/// The rows of `table` with these keys.
async fn rows(table: &str, keys: Vec<String>) -> Vec<(String, Value)> {
   if keys.is_empty() {
      return Vec::new();
   }
   let marks = vec!["?"; keys.len()].join(",");
   let query = format!("SELECT k, CAST(v AS TEXT) FROM {table} WHERE k IN ({marks})");
   let Ok(found) = sql(query, keys).await else {
      return Vec::new();
   };
   found
      .rows
      .into_iter()
      .filter_map(|row| {
         let mut cells = row.into_iter();
         let key = match cells.next()? {
            Cell::Text(key) => key,
            Cell::Integer(key) => key.to_string(),
            _ => return None,
         };
         let Cell::Text(text) = cells.next()? else {
            return None;
         };
         Some((key, Value::parse(&text)?))
      })
      .collect()
}

fn last_id(key: &str) -> String {
   let last = key.rsplit(':').next().unwrap_or(key);
   last.trim_start_matches('0').to_owned()
}

fn padded(id: &str) -> String {
   format!("{id:0>20}")
}

fn is_id(text: &str) -> bool {
   !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

pub fn avatar(person: u64, hash: Option<&str>) -> String {
   match hash {
      Some(hash) => format!("https://cdn.discordapp.com/avatars/{person}/{hash}.webp?size=48"),
      None => {
         format!(
            "https://cdn.discordapp.com/embed/avatars/{}.png",
            (person >> 22) % 6
         )
      },
   }
}

/// The first letter of each word, as Discord shows a server without a picture.
pub fn acronym(name: &str) -> String {
   let mut out = String::new();
   let mut within = false;
   for ch in name.replace("'s ", " ").chars() {
      let word = ch.is_ascii_alphanumeric() || ch == '_';
      if !(word && within) && !ch.is_whitespace() {
         out.push(ch);
      }
      within = word;
   }
   out
}

/// Discord's icon for a channel of type `kind`.
fn glyph(value: &Value, kind: u64, private: bool, rules: bool, parent: u64) -> &'static str {
   const FORUM: u64 = 15;
   const MEDIA: u64 = 16;
   let grown = yes(value, "nsfw");
   if rules {
      return "BookCheck";
   }
   match kind {
      DM | GROUP => "At",
      2 if grown => "VoiceWarning",
      2 if private => "VoiceLock",
      2 => "VoiceNormal",
      4 => "Folder",
      5 | 10 if grown => "AnnouncementsWarning",
      5 | 10 if private => "AnnouncementsLock",
      5 => "Announcements",
      6 => "Tag",
      12 => "ThreadLock",
      11 if parent == MEDIA => "Clips",
      11 if parent == FORUM => "Chat",
      10 | 11 => "Thread",
      13 if private => "StageLock",
      13 => "Stage",
      14 => "Hub",
      FORUM if grown => "ForumWarning",
      FORUM if private => "ForumLock",
      FORUM => "Forum",
      MEDIA if grown => "ImageWarning",
      MEDIA if private => "ImageLock",
      MEDIA => "Image",
      _ if grown => "TextWarning",
      _ if private => "TextLock",
      _ => "Text",
   }
}

/// Whether what `overwrites` says hides a channel from everyone, None when it
/// says nothing.
fn hidden(overwrites: &Value, guild: u64) -> Option<bool> {
   let list = if overwrites.kind() == Kind::Array {
      overwrites.items()
   } else {
      overwrites.get("permission_overwrites")?.items()
   };
   let everyone = list.iter().find(|entry| number(entry, "id") == guild)?;
   if number(everyone, "allow") & VIEW != 0 {
      Some(false)
   } else {
      (number(everyone, "deny") & VIEW != 0).then_some(true)
   }
}

fn person(value: &Value) -> (Option<String>, Option<String>, Option<String>) {
   (
      words(value, "global_name"),
      words(value, "username"),
      words(value, "avatar"),
   )
}

impl Data {
   pub fn channel(&self, id: &str) -> Option<&Channel> {
      self.channels.get(id)
   }

   pub fn guild(&self, id: &str) -> Option<&Guild> {
      self.guilds.get(id)
   }

   /// Whether anything in the channel is unread.
   pub fn unread(&self, id: &str) -> bool {
      let read = self.reads.get(id).copied().unwrap_or_default();
      if read.mentions > 0 || self.counts.get(id).is_some_and(|count| *count > 0) {
         return true;
      }
      let Some(channel) = self.channels.get(id) else {
         return false;
      };
      let last = channel.last.max(read.last);
      let from = if read.acked > 0 {
         read.acked
      } else {
         let joined = self
            .guilds
            .get(&channel.guild.to_string())
            .map_or(0, |guild| guild.joined);
         if joined == 0 {
            return false;
         }
         joined.saturating_sub(DISCORD_EPOCH) << 22
      };
      last > from
   }

   /// What waits in `channels`. A channel unread without a known count counts
   /// as the most it was known to have when `fallback`.
   pub fn waiting<'a>(&self, channels: impl Iterator<Item = &'a str>, fallback: bool) -> Waiting {
      let mut mentions = 0;
      let mut count = 0;
      let mut more = false;
      for id in channels {
         mentions += self.reads.get(id).map_or(0, |read| read.mentions);
         match self.counts.get(id) {
            Some(held) if *held > 0 => count += u64::from(*held),
            _ if fallback && self.unread(id) => {
               count += u64::from(self.known.get(id).copied().unwrap_or(0).max(1));
               more = true;
            },
            _ => {},
         }
      }
      if mentions > 0 {
         Waiting {
            count:   mentions,
            mention: true,
            more:    false,
         }
      } else {
         Waiting {
            count,
            mention: false,
            more,
         }
      }
   }

   /// Notes the counts of `channels`, and drops those of channels that were
   /// read since. Says whether that changed any.
   pub fn keep<'a>(&mut self, channels: impl Iterator<Item = &'a str>) -> bool {
      let mut changed = false;
      for id in channels {
         match self.counts.get(id).copied() {
            Some(count) if count > 0 => {
               changed |= self.known.insert(id.to_owned(), count) != Some(count);
            },
            _ if self.channels.contains_key(id) && !self.unread(id) => {
               changed |= self.known.remove(id).is_some();
            },
            _ => {},
         }
      }
      changed
   }

   /// The last message known in the channel.
   pub fn last(&self, id: &str) -> Option<u64> {
      let last = self
         .channels
         .get(id)
         .map_or(0, |channel| channel.last)
         .max(self.reads.get(id).map_or(0, |read| read.last));
      (last > 0).then_some(last)
   }

   /// A message by someone else came in.
   pub fn arrived(&mut self, id: &str, message: u64) {
      *self.counts.entry(id.to_owned()).or_default() += 1;
      if let Some(channel) = self.channels.get_mut(id) {
         channel.last = channel.last.max(message);
      }
   }

   /// The channel was read up to `message`.
   pub fn read(&mut self, id: &str, message: u64) {
      self.counts.remove(id);
      let read = self.reads.entry(id.to_owned()).or_default();
      read.acked = read.acked.max(message);
      read.mentions = 0;
      read.undone = 0;
   }

   /// Marked unread by hand from after `message` on.
   pub fn unread_from(&mut self, id: &str, message: u64, mentions: u64) {
      self.counts.remove(id);
      let newest = self.last(id).unwrap_or_default();
      let read = self.reads.entry(id.to_owned()).or_default();
      read.last = read.last.max(read.acked);
      // Reading up to any message known by now came before this. With none
      // known, everything the cache has did.
      let known = newest.max(read.acked).max(read.undone);
      read.undone = if known == 0 { u64::MAX } else { known };
      read.acked = message;
      read.mentions = mentions;
   }

   /// Takes over what `fresh` found. The cache is written a little late, so
   /// what was read or said since stays.
   pub fn update(&mut self, fresh: Self) {
      for (id, mut channel) in fresh.channels {
         if let Some(held) = self.channels.get(&id) {
            channel.last = channel.last.max(held.last);
         }
         self.channels.insert(id, channel);
      }
      self.guilds.extend(fresh.guilds);
      for (id, mut read) in fresh.reads {
         if let Some(held) = self.reads.get(&id)
            && (held.acked > read.acked || (held.acked < read.acked && read.acked <= held.undone))
         {
            read.undone = held.undone;
            read.acked = held.acked;
            read.mentions = held.mentions;
         }
         self.reads.insert(id, read);
      }
   }
}

/// Reads what the cache says about the channels of `places`.
pub async fn load(places: Vec<Tab>) -> Data {
   let mut data = Data::default();
   let places = places
      .into_iter()
      .filter(|place| is_id(&place.channel))
      .map(|place| {
         (
            if place.guild == HOME {
               "0".to_owned()
            } else {
               place.guild
            },
            place.channel,
         )
      })
      .collect::<HashSet<_>>();
   let keys = places
      .iter()
      .map(|(guild, channel)| format!("{}:{}", padded(guild), padded(channel)))
      .collect::<Vec<_>>();
   let guilds = places
      .iter()
      .filter(|(guild, _)| guild != "0" && is_id(guild))
      .map(|(guild, _)| guild.clone())
      .collect::<HashSet<_>>();
   let guild_keys = guilds.iter().map(|guild| padded(guild)).collect::<Vec<_>>();
   let everyone = guilds
      .iter()
      .map(|guild| format!("{0}:{0}", padded(guild)))
      .collect();

   let mut rules = HashSet::new();
   for (key, value) in rows("guilds", guild_keys).await {
      let id = last_id(&key);
      let Some(about) = value.get("properties") else {
         continue;
      };
      let picture = words(&about, "icon")
         .map(|hash| format!("https://cdn.discordapp.com/icons/{id}/{hash}.webp?size=48"));
      rules.insert(number(&about, "rules_channel_id"));
      data.guilds.insert(id, Guild {
         name: words(&about, "name").unwrap_or_default(),
         picture,
         joined: number(&value, "joined_at_ms"),
      });
   }
   let closed = rows("roles", everyone)
      .await
      .into_iter()
      .filter(|(_, role)| {
         role.get("permissions").is_some() && number(role, "permissions") & VIEW == 0
      })
      .map(|(key, _)| last_id(&key))
      .collect::<HashSet<_>>();
   let overwrites = rows("channel_overwrites", keys.clone())
      .await
      .into_iter()
      .map(|(key, value)| (last_id(&key), value))
      .collect::<HashMap<_, _>>();
   let channels = rows("channels", keys).await;
   let parents = channels
      .iter()
      .filter(|(_, value)| number(value, "type") == 11)
      .map(|(_, value)| {
         let guild = number(value, "guild_id");
         let parent = number(value, "parent_id");
         format!("{guild:020}:{parent:020}")
      })
      .collect();
   let parents = rows("channels", parents)
      .await
      .into_iter()
      .map(|(key, value)| (last_id(&key), number(&value, "type")))
      .collect::<HashMap<_, _>>();
   let people = people(&channels).await;
   for (key, value) in &channels {
      let id = last_id(key);
      let guild = number(value, "guild_id");
      let private = overwrites
         .get(&id)
         .and_then(|held| hidden(held, guild))
         .or_else(|| hidden(value, guild))
         .unwrap_or_else(|| closed.contains(&guild.to_string()));
      let parent = parents
         .get(&number(value, "parent_id").to_string())
         .copied()
         .unwrap_or(0);
      let kind = number(value, "type");
      let mut channel = Channel {
         kind,
         guild,
         name: words(value, "name").unwrap_or_default(),
         glyph: glyph(
            value,
            kind,
            private,
            id.parse().is_ok_and(|id| rules.contains(&id)),
            parent,
         ),
         last: number(value, "last_message_id"),
         ..Channel::default()
      };
      fill_person(&mut channel, &id, value, &people);
      data.channels.insert(id, channel);
   }
   let reads = places.iter().map(|(_, channel)| padded(channel)).collect();
   for (key, value) in rows("read_states", reads).await {
      data.reads.insert(last_id(&key), Read {
         acked:    number(&value, "ack_message_id"),
         last:     number(&value, "last_message_id"),
         mentions: number(&value, "mention_count"),
         undone:   0,
      });
   }
   data
}

/// The ids of who a DM is with.
fn recipients(value: &Value) -> Vec<u64> {
   if let Some(list) = value.get("recipient_ids").map(|list| list.items())
      && !list.is_empty()
   {
      return list.iter().filter_map(Value::unsigned).collect();
   }
   value
      .get("recipients")
      .map(|list| {
         list
            .items()
            .iter()
            .map(|person| number(person, "id"))
            .collect()
      })
      .unwrap_or_default()
}

async fn people(channels: &[(String, Value)]) -> HashMap<u64, Value> {
   let ids = channels
      .iter()
      .filter(|(_, value)| matches!(number(value, "type"), DM | GROUP))
      .flat_map(|(_, value)| recipients(value))
      .collect::<HashSet<_>>();
   let mut found = HashMap::new();
   for (_, value) in channels {
      for person in value
         .get("recipients")
         .map(|list| list.items())
         .unwrap_or_default()
      {
         found.insert(number(&person, "id"), person);
      }
   }
   for (key, value) in rows("users", ids.iter().map(|id| format!("{id:020}")).collect()).await {
      if let Ok(id) = last_id(&key).parse() {
         found.insert(id, value);
      }
   }
   found
}

fn fill_person(channel: &mut Channel, id: &str, value: &Value, people: &HashMap<u64, Value>) {
   if channel.is_group() {
      channel.picture = Some(words(value, "icon").map_or_else(
         || NO_PICTURE.to_owned(),
         |hash| format!("https://cdn.discordapp.com/channel-icons/{id}/{hash}.png?size=80"),
      ));
   }
   if !channel.is_dm() && !channel.is_group() {
      return;
   }
   let Some(&with) = recipients(value).first() else {
      return;
   };
   let (shown, account, hash) = people.get(&with).map(person).unwrap_or_default();
   if channel.is_group() {
      channel.account = account;
      return;
   }
   channel.person = Some(with);
   channel.picture = Some(avatar(with, hash.as_deref()));
   channel.name = shown.or_else(|| account.clone()).unwrap_or_default();
   channel.account = account;
}

/// The server a channel is in, "@me" for a DM.
pub async fn guild_of(channel: u64) -> Option<String> {
   let query = "SELECT k FROM channels WHERE k LIKE ? LIMIT 1".to_owned();
   let found = sql(query, vec![format!("%:{channel:020}")]).await.ok()?;
   let Some(Cell::Text(key)) = found.rows.first()?.first() else {
      return None;
   };
   let guild = key.split(':').next()?.trim_start_matches('0');
   Some(if guild.is_empty() { HOME } else { guild }.to_owned())
}

/// The DM with each person there is one with.
pub async fn dms() -> HashMap<u64, String> {
   let query = "SELECT k, CAST(v AS TEXT) FROM channels WHERE k LIKE ?".to_owned();
   let Ok(found) = sql(query, vec![format!("{:020}:%", 0)]).await else {
      return HashMap::new();
   };
   found
      .rows
      .iter()
      .filter_map(|row| {
         let [Cell::Text(key), Cell::Text(text)] = row.as_slice() else {
            return None;
         };
         let value = Value::parse(text)?;
         let person = *recipients(&value).first()?;
         (number(&value, "type") == DM).then(|| (person, last_id(key)))
      })
      .collect()
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn a_server_is_shortened_as_discord_does() {
      assert_eq!(acronym("Pop's Test Server"), "PTS");
      assert_eq!(acronym("DTF Group"), "DG");
      assert_eq!(acronym("a-b c"), "a-bc");
   }

   #[test]
   fn a_mention_wins_over_the_rest() {
      let mut data = Data::default();
      data.counts.insert("1".to_owned(), 4);
      assert_eq!(
         data.waiting(["1", "2"].into_iter(), true).text().as_deref(),
         Some("4")
      );
      data.reads.insert("2".to_owned(), Read {
         mentions: 2,
         ..Read::default()
      });
      let waiting = data.waiting(["1", "2"].into_iter(), true);
      assert_eq!(
         (waiting.text().as_deref(), waiting.mention),
         (Some("2"), true)
      );
   }
}
