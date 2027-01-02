//! Messages shown only on this device, fed to Phoenix's own message handlers.

use std::{
   sync::atomic::{
      AtomicU64,
      Ordering,
   },
   time::{
      SystemTime,
      UNIX_EPOCH,
   },
};

use serde::Serialize;
use serde_json::{
   Map,
   Value,
   value::RawValue,
};

use crate::gateway;

const DISCORD_EPOCH_MS: u64 = 1_420_070_400_000;
const EPHEMERAL: u32 = 1 << 6;
/// Fills the snowflake's low 22 bits, so messages added in one millisecond
/// get distinct ids.
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Who a local message shows as.
#[derive(Clone, Copy)]
pub enum Author<'a> {
   /// A bot of this name.
   Named(&'a str),
   /// A user object, from [`shown_user`].
   User(&'a Map<String, Value>),
}

/// The fields of a user that a message's author shows.
const SHOWN: [&str; 10] = [
   "id",
   "username",
   "global_name",
   "discriminator",
   "avatar",
   "avatar_decoration_data",
   "collectibles",
   "display_name_styles",
   "primary_guild",
   "public_flags",
];

/// The user in `json` with only what a message shows of it, `None` without a
/// name or an id.
#[must_use]
pub fn shown_user(json: &str) -> Option<Map<String, Value>> {
   let mut user = serde_json::from_str::<Map<String, Value>>(json).ok()?;
   user.retain(|field, value| SHOWN.contains(&field.as_str()) && !value.is_null());
   let id = match user.get("id")? {
      Value::String(id) => id.parse::<u64>().ok()?,
      id => id.as_u64()?,
   };
   user.insert("id".to_owned(), id.to_string().into());
   user.get("username")?.as_str()?;
   user.entry("discriminator").or_insert_with(|| "0".into());
   user.entry("avatar").or_insert(Value::Null);
   Some(user)
}

#[derive(Serialize)]
#[serde(untagged)]
enum Sender<'a> {
   Bot(Named<'a>),
   User(&'a Map<String, Value>),
}

#[derive(Serialize)]
struct Named<'a> {
   id:            &'static str,
   username:      &'a str,
   global_name:   &'a str,
   discriminator: &'static str,
   avatar:        Option<()>,
   bot:           bool,
   public_flags:  u32,
}

#[derive(Serialize)]
struct LocalMessage<'a> {
   id:               &'a str,
   nonce:            &'a str,
   channel_id:       &'a str,
   #[serde(skip_serializing_if = "Option::is_none")]
   guild_id:         Option<&'a str>,
   content:          &'a str,
   #[serde(rename = "type")]
   kind:             u32,
   flags:            u32,
   tts:              bool,
   mention_everyone: bool,
   mentions:         [(); 0],
   mention_roles:    [(); 0],
   attachments:      &'a RawValue,
   embeds:           &'a RawValue,
   components:       [(); 0],
   pinned:           bool,
   timestamp:        &'a str,
   edited_timestamp: Option<()>,
   author:           Sender<'a>,
   #[serde(skip_serializing_if = "Option::is_none")]
   reactions:        Option<&'a RawValue>,
}

/// What else a local message has, as `show-local-with` takes it.
#[derive(Default, serde::Deserialize)]
#[serde(default)]
pub struct Rest {
   flags:       Option<u32>,
   attachments: Option<Box<RawValue>>,
   reactions:   Option<Box<RawValue>>,
}

impl Rest {
   /// The object in `json`, `None` where a field is not what a message has.
   #[must_use]
   pub fn read(json: &str) -> Option<Self> {
      let rest = serde_json::from_str::<Self>(json).ok()?;
      let sound = [&rest.attachments, &rest.reactions]
         .into_iter()
         .flatten()
         .all(|list| serde_json::from_str::<Vec<Map<String, Value>>>(list.get()).is_ok());
      sound.then_some(rest)
   }
}

#[derive(Serialize)]
struct Deleted<'a> {
   id:         &'a str,
   channel_id: &'a str,
}

/// Who a local message shows as, and where.
pub struct Options<'a> {
   pub author:   Author<'a>,
   pub guild_id: Option<&'a str>,
   /// A JSON array of embed objects.
   pub embeds:   &'a RawValue,
}

/// Shows `content` in `channel_id` as an ephemeral message from `author` and
/// returns its id. Nothing is sent to Discord.
#[must_use]
pub fn add(channel_id: &str, content: &str, options: &Options<'_>) -> Option<String> {
   add_for(channel_id, content, options, &Rest::default(), None)
}

pub(crate) fn add_for(
   channel_id: &str,
   content: &str,
   options: &Options<'_>,
   rest: &Rest,
   target: Option<gateway::Destination>,
) -> Option<String> {
   let event = gateway::event("MESSAGE_CREATE")?;
   let now = SystemTime::now()
      .duration_since(UNIX_EPOCH)
      .unwrap_or_default();
   let millis = u64::try_from(now.as_millis()).unwrap_or(u64::MAX);
   let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed) & 0x3F_FFFF;
   let id = (millis.saturating_sub(DISCORD_EPOCH_MS) << 22 | sequence).to_string();
   let timestamp = iso8601(now.as_secs(), now.subsec_millis());
   let none = RawValue::from_string("[]".to_owned()).ok()?;
   let message = LocalMessage {
      id: &id,
      nonce: &id,
      channel_id,
      guild_id: options.guild_id,
      content,
      kind: 0,
      flags: rest.flags.unwrap_or(EPHEMERAL),
      tts: false,
      mention_everyone: false,
      mentions: [],
      mention_roles: [],
      attachments: rest.attachments.as_deref().unwrap_or(&none),
      embeds: options.embeds,
      components: [],
      pinned: false,
      timestamp: &timestamp,
      edited_timestamp: None,
      author: match options.author {
         Author::User(user) => Sender::User(user),
         Author::Named(name) => {
            Sender::Bot(Named {
               id:            "0",
               username:      name,
               global_name:   name,
               discriminator: "0000",
               avatar:        None,
               bot:           true,
               public_flags:  0,
            })
         },
      },
      reactions: rest.reactions.as_deref(),
   };
   let json = serde_json::to_string(&message).expect("a local message serializes");
   gateway::enqueue_for(event, json, target);
   Some(id)
}

/// Feeds `message`, a JSON message object, to Phoenix as an edit.
#[must_use]
pub fn update(message: String) -> bool {
   let Some(event) = gateway::event("MESSAGE_UPDATE") else {
      return false;
   };
   gateway::enqueue(event, message);
   true
}

#[must_use]
pub fn delete(channel_id: &str, id: &str) -> bool {
   delete_for(channel_id, id, None)
}

pub(crate) fn delete_for(channel_id: &str, id: &str, target: Option<gateway::Destination>) -> bool {
   let Some(event) = gateway::event("MESSAGE_DELETE") else {
      return false;
   };
   let json = serde_json::to_string(&Deleted { id, channel_id }).expect("a delete serializes");
   gateway::enqueue_for(event, json, target);
   true
}

/// Now as a message timestamp, like `2026-11-22T12:30:00.000Z`.
#[must_use]
pub fn timestamp_now() -> String {
   let now = SystemTime::now()
      .duration_since(UNIX_EPOCH)
      .unwrap_or_default();
   iso8601(now.as_secs(), now.subsec_millis())
}

/// `2026-11-22T12:30:00.000Z` for a Unix time.
fn iso8601(secs: u64, millis: u32) -> String {
   let days = secs / 86_400;
   let rest = secs % 86_400;
   // Howard Hinnant's civil_from_days, for days since 1970-01-01.
   let shifted = days + 719_468;
   let era = shifted / 146_097;
   let day_of_era = shifted % 146_097;
   let year_of_era =
      (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
   let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
   let month_index = (5 * day_of_year + 2) / 153;
   let day = day_of_year - (153 * month_index + 2) / 5 + 1;
   let month = if month_index < 10 {
      month_index + 3
   } else {
      month_index - 9
   };
   let year = year_of_era + era * 400 + u64::from(month <= 2);
   format!(
      "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{millis:03}Z",
      rest / 3600,
      rest % 3600 / 60,
      rest % 60
   )
}

#[cfg(test)]
mod tests {
   use super::shown_user;

   #[test]
   fn an_author_shows_no_private_field() {
      let me = r#"{"id":7,"username":"me","avatar":"abc","email":"a@b.c","phone":null,"premium_type":2}"#;
      let user = shown_user(me).unwrap();
      assert_eq!(
         serde_json::to_string(&user).unwrap(),
         r#"{"avatar":"abc","discriminator":"0","id":"7","username":"me"}"#
      );
      assert!(shown_user(r#"{"id":"7"}"#).is_none());
      assert!(shown_user("null").is_none());
   }

   #[test]
   fn the_rest_of_a_message_is_lists_of_objects() {
      let read = super::Rest::read;
      let rest = read(r#"{"flags":0,"reactions":[{"count":1}]}"#).unwrap();
      assert_eq!(rest.flags, Some(0));
      assert_eq!(rest.reactions.unwrap().get(), r#"[{"count":1}]"#);
      assert!(read("{}").is_some_and(|rest| rest.attachments.is_none()));
      assert!(read(r#"{"attachments":"no"}"#).is_none());
      assert!(read(r#"{"reactions":[1]}"#).is_none());
      assert!(read("no").is_none());
   }
}
