//! What Discord's cache and its API say about where a message was forwarded
//! from.

use std::{
   cell::RefCell,
   collections::HashMap,
};

use crate::sunbird::plugin::{
   discord::get,
   json::Value,
   stores::{
      Cell,
      sql,
   },
};

/// The permission to see a channel.
const VIEW: u64 = 1 << 10;
const DM: u64 = 1;
const GROUP: u64 = 3;

pub struct Channel {
   pub name:    String,
   /// The icon of its type, for one of a server.
   pub glyph:   &'static str,
   /// The person's or group's.
   pub picture: Option<String>,
}

#[derive(Clone)]
pub struct Guild {
   pub name:  String,
   /// Its icon's hash.
   pub icon:  Option<String>,
   /// Whether the account is in it, so Discord has it at hand.
   pub known: bool,
}

thread_local! {
   /// What the API said about servers the account isn't in.
   static ASKED: RefCell<HashMap<u64, Option<Guild>>> = RefCell::default();
}

fn number(value: &Value, key: &str) -> u64 {
   value
      .get(key)
      .and_then(|value| value.unsigned())
      .unwrap_or(0)
}

pub fn words(value: &Value, key: &str) -> Option<String> {
   value.get(key)?.text().filter(|text| !text.is_empty())
}

fn yes(value: &Value, key: &str) -> bool {
   value
      .get(key)
      .and_then(|value| value.boolean())
      .unwrap_or(false)
}

/// The row of `table` under `key`.
async fn row(table: &str, key: String) -> Option<Value> {
   let query = format!("SELECT CAST(v AS TEXT) FROM {table} WHERE k = ? LIMIT 1");
   let found = sql(query, vec![key]).await.ok()?;
   match found.rows.first()?.first()? {
      Cell::Text(text) => Value::parse(text),
      _ => None,
   }
}

/// The server `channel` is in, `None` for a DM and where that isn't known.
pub async fn guild_of(channel: u64) -> Option<u64> {
   let query = "SELECT k FROM channels WHERE k LIKE ? LIMIT 1".to_owned();
   let found = sql(query, vec![format!("%:{channel:020}")]).await.ok()?;
   let Some(Cell::Text(key)) = found.rows.first()?.first() else {
      return None;
   };
   key.split(':')
      .next()?
      .parse()
      .ok()
      .filter(|guild| *guild != 0)
}

/// Whether what `overwrites` says hides a channel from everyone, `None` when it
/// says nothing.
fn hidden(overwrites: &Value, guild: u64) -> Option<bool> {
   let list = overwrites
      .get("permission_overwrites")
      .map_or_else(|| overwrites.items(), |list| list.items());
   let everyone = list.iter().find(|entry| number(entry, "id") == guild)?;
   if number(everyone, "allow") & VIEW != 0 {
      Some(false)
   } else {
      (number(everyone, "deny") & VIEW != 0).then_some(true)
   }
}

/// Discord's icon for a channel of a server.
fn glyph(kind: u64, grown: bool, private: bool) -> &'static str {
   match kind {
      2 if grown => "VoiceWarning",
      2 if private => "VoiceLock",
      2 => "VoiceNormal",
      5 | 10 if grown => "AnnouncementsWarning",
      5 | 10 if private => "AnnouncementsLock",
      5 => "Announcements",
      10 | 11 => "Thread",
      12 => "ThreadLock",
      13 if private => "StageLock",
      13 => "Stage",
      15 if grown => "ForumWarning",
      15 if private => "ForumLock",
      15 => "Forum",
      16 if grown => "ImageWarning",
      16 if private => "ImageLock",
      16 => "Image",
      _ if grown => "TextWarning",
      _ if private => "TextLock",
      _ => "Text",
   }
}

/// Who a DM or group is with, each with what is known of them.
async fn people(value: &Value) -> Vec<(u64, Value)> {
   let within = value
      .get("recipients")
      .map(|list| list.items())
      .unwrap_or_default();
   let mut ids = value
      .get("recipient_ids")
      .map(|list| {
         list
            .items()
            .iter()
            .filter_map(Value::unsigned)
            .collect::<Vec<_>>()
      })
      .unwrap_or_default();
   if ids.is_empty() {
      ids = within.iter().map(|person| number(person, "id")).collect();
   }
   let mut found = Vec::new();
   for id in ids {
      let known = match row("users", format!("{id:020}")).await {
         Some(person) => Some(person),
         None => {
            within
               .iter()
               .find(|person| number(person, "id") == id)
               .and_then(|person| Value::parse(&person.to_text()))
         },
      };
      found.extend(known.map(|person| (id, person)));
   }
   found
}

fn shown(person: &Value) -> Option<String> {
   words(person, "global_name").or_else(|| words(person, "username"))
}

/// Channel `id` of `guild`, when the account can see it.
pub async fn channel(guild: Option<u64>, id: u64) -> Option<Channel> {
   let key = format!("{:020}:{id:020}", guild.unwrap_or(0));
   let value = row("channels", key.clone()).await?;
   let kind = number(&value, "type");
   if !matches!(kind, DM | GROUP) {
      let guild = guild.unwrap_or(0);
      let private = match row("channel_overwrites", key).await {
         Some(held) => hidden(&held, guild),
         None => None,
      }
      .or_else(|| hidden(&value, guild));
      let private = match private {
         Some(private) => private,
         None => {
            row("roles", format!("{guild:020}:{guild:020}"))
               .await
               .is_some_and(|role| {
                  role.get("permissions").is_some() && number(&role, "permissions") & VIEW == 0
               })
         },
      };
      return Some(Channel {
         name:    words(&value, "name")?,
         glyph:   glyph(kind, yes(&value, "nsfw"), private),
         picture: None,
      });
   }
   let people = people(&value).await;
   if kind == GROUP {
      let picture = words(&value, "icon")
         .map(|hash| format!("https://cdn.discordapp.com/channel-icons/{id}/{hash}.webp?size=32"));
      let names = || {
         people
            .iter()
            .filter_map(|(_, person)| shown(person))
            .collect::<Vec<_>>()
            .join(", ")
      };
      return Some(Channel {
         name: words(&value, "name").unwrap_or_else(names),
         glyph: "At",
         picture,
      });
   }
   let (id, person) = people.first()?;
   let picture = words(person, "avatar").map_or_else(
      || {
         format!(
            "https://cdn.discordapp.com/embed/avatars/{}.png",
            (id >> 22) % 6
         )
      },
      |hash| format!("https://cdn.discordapp.com/avatars/{id}/{hash}.webp?size=32"),
   );
   Some(Channel {
      name:    shown(person)?,
      glyph:   "At",
      picture: Some(picture),
   })
}

/// The API's object at `path`, when it gives one.
pub async fn asked(path: String) -> Option<Value> {
   let response = get(path).await.ok()?;
   (200..300)
      .contains(&response.status)
      .then(|| Value::parse(&response.body))
      .flatten()
}

/// Server `id`, from the cache or, once, the API.
pub async fn guild(id: u64) -> Option<Guild> {
   if let Some(about) = row("guilds", format!("{id:020}"))
      .await
      .and_then(|value| value.get("properties"))
      && let Some(name) = words(&about, "name")
   {
      return Some(Guild {
         name,
         icon: words(&about, "icon"),
         known: true,
      });
   }
   if let Some(held) = ASKED.with_borrow(|asked| asked.get(&id).cloned()) {
      return held;
   }
   let found = asked(format!("/guilds/{id}/basic")).await.and_then(|about| {
      Some(Guild {
         name:  words(&about, "name")?,
         icon:  words(&about, "icon"),
         known: false,
      })
   });
   ASKED.with_borrow_mut(|asked| asked.insert(id, found.clone()));
   found
}

/// What the API's profile of server `id` said, for later drawings of its name.
pub fn learned(id: u64, guild: Guild) {
   ASKED.with_borrow_mut(|asked| asked.insert(id, Some(guild)));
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
