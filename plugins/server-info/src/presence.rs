//! Who is online and what they do, as Discord's connection tells of them.

use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::{
      HashMap,
      HashSet,
   },
};

use crate::sunbird::plugin::{
   host::current_user,
   json::Value,
};

/// The events that carry presences. A build refuses one its registry lacks.
pub const EVENTS: [&str; 9] = [
   "PRESENCE_UPDATE",
   "PRESENCES_REPLACE",
   "READY",
   "READY_SUPPLEMENTAL",
   "GUILD_CREATE",
   "INITIAL_GUILD",
   "GUILD_MEMBERS_CHUNK",
   "GUILD_MEMBER_LIST_UPDATE",
   "SESSIONS_REPLACE",
];

/// The most people kept.
const MOST: usize = 20_000;

/// Discord's numbers for what an activity is.
const STREAMING: u64 = 1;
const LISTENING: u64 = 2;
const WATCHING: u64 = 3;
const CUSTOM: u64 = 4;
const COMPETING: u64 = 5;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
   Online,
   /// Online, on a phone alone.
   Mobile,
   Idle,
   Busy,
   #[default]
   Offline,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Presence {
   pub status: Status,
   /// The picture of a custom emoji before the line.
   pub emoji:  Option<String>,
   /// What the person does, empty for nothing.
   pub line:   String,
}

thread_local! {
   static KNOWN: RefCell<HashMap<u64, Presence>> = RefCell::default();
   static COMPLETE: Cell<bool> = const { Cell::new(false) };
}

/// Whether Discord told of everyone, which it does only as it connects.
pub fn complete() -> bool {
   COMPLETE.get()
}

/// Whoever isn't told of is offline, as in Discord.
pub fn of(user: u64) -> Presence {
   KNOWN.with_borrow(|known| known.get(&user).cloned().unwrap_or_default())
}

fn id(value: &Value) -> Option<u64> {
   value
      .text()
      .and_then(|id| id.parse().ok())
      .or_else(|| value.unsigned())
}

fn text(value: &Value, key: &str) -> Option<String> {
   value
      .get(key)
      .and_then(|text| text.text())
      .filter(|text| !text.is_empty())
}

fn status(value: &Value) -> Status {
   let on = |device: &str| {
      value
         .get("client_status")
         .and_then(|devices| text(&devices, device))
         .is_some_and(|status| status == "online")
   };
   match text(value, "status").as_deref() {
      Some("online") if on("mobile") && !on("desktop") => Status::Mobile,
      Some("online") => Status::Online,
      Some("idle") => Status::Idle,
      Some("dnd") => Status::Busy,
      _ => Status::Offline,
   }
}

/// The picture and the text of the line about `activities`: the custom status,
/// else the first of the others.
fn line(activities: &[Value]) -> (Option<String>, String) {
   let kind = |activity: &Value| activity.get("type").and_then(|kind| kind.unsigned());
   let custom = activities
      .iter()
      .find(|activity| kind(activity) == Some(CUSTOM));
   if let Some(custom) = custom {
      let words = text(custom, "state").unwrap_or_default();
      let emoji = custom.get("emoji");
      let picture = emoji.as_ref().and_then(|emoji| {
         let animated = emoji
            .get("animated")
            .and_then(|on| on.boolean())
            .unwrap_or(false);
         let kind = if animated { "gif" } else { "webp" };
         let id = emoji.get("id").as_ref().and_then(id)?;
         Some(format!("https://cdn.discordapp.com/emojis/{id}.{kind}?size=48"))
      });
      let plain = emoji
         .as_ref()
         .filter(|_| picture.is_none())
         .and_then(|emoji| text(emoji, "name"));
      let words = match plain {
         Some(emoji) if words.is_empty() => emoji,
         Some(emoji) => format!("{emoji} {words}"),
         None => words,
      };
      if picture.is_some() || !words.is_empty() {
         return (picture, words);
      }
   }
   let doing = activities.iter().find_map(|activity| {
      let kind = kind(activity)?;
      let name = text(activity, "name")?;
      Some(match kind {
         0 => format!("Playing {name}"),
         STREAMING => {
            format!(
               "Streaming {}",
               text(activity, "details").unwrap_or(name)
            )
         },
         LISTENING => format!("Listening to {name}"),
         WATCHING => format!("Watching {name}"),
         COMPETING => format!("Competing in {name}"),
         _ => return None,
      })
   });
   (None, doing.unwrap_or_default())
}

#[derive(Default)]
struct Reading {
   changed: Vec<u64>,
   seen:    HashSet<u64>,
}

impl Reading {
   fn keep(&mut self, user: u64, presence: Presence) {
      self.seen.insert(user);
      KNOWN.with_borrow_mut(|known| {
         let before = known.get(&user).cloned().unwrap_or_default();
         if before == presence {
            return;
         }
         if presence == Presence::default() {
            known.remove(&user);
         } else {
            if known.len() >= MOST
               && let Some(some) = known.keys().next().copied()
            {
               known.remove(&some);
            }
            known.insert(user, presence);
         }
         self.changed.push(user);
      });
   }

   /// Reads `raw`, the presence of `user` where it doesn't say whose it is.
   fn presence(&mut self, raw: &Value, user: Option<u64>) {
      let whose = raw
         .get("user")
         .and_then(|user| user.get("id"))
         .or_else(|| raw.get("user_id"))
         .as_ref()
         .and_then(id)
         .or(user);
      let Some(user) = whose.filter(|_| text(raw, "status").is_some()) else {
         return;
      };
      let status = status(raw);
      // Discord leaves out the activities of a presence that only says how the
      // person is.
      let (emoji, line) = if status == Status::Offline {
         (None, String::new())
      } else if let Some(activities) = raw.get("activities") {
         line(&activities.items())
      } else {
         let known = of(user);
         (known.emoji, known.line)
      };
      self.keep(user, Presence {
         status,
         emoji,
         line,
      });
   }

   fn presences(&mut self, raw: Option<&Value>) {
      for presence in raw.map(|list| list.items()).unwrap_or_default() {
         self.presence(&presence, None);
      }
   }

   /// Everyone who wasn't told of went offline while the client was away.
   fn forget_the_rest(&mut self) {
      let me = current_user();
      KNOWN.with_borrow_mut(|known| {
         known.retain(|user, _| {
            let stays = self.seen.contains(user) || Some(*user) == me;
            if !stays {
               self.changed.push(*user);
            }
            stays
         });
      });
   }

   fn member(&mut self, member: &Value) {
      let user = member
         .get("user")
         .and_then(|user| user.get("id"))
         .or_else(|| member.get("user_id"))
         .as_ref()
         .and_then(id);
      if let Some(presence) = member.get("presence") {
         self.presence(&presence, user);
      }
   }

   /// The account's own sessions, which no presence tells of.
   fn sessions(&mut self, sessions: &[Value]) {
      let Some(user) = current_user() else {
         return;
      };
      let all = sessions
         .iter()
         .find(|session| text(session, "session_id").as_deref() == Some("all"))
         .or_else(|| {
            sessions
               .iter()
               .find(|session| session.get("active").and_then(|on| on.boolean()) == Some(true))
         })
         .or_else(|| sessions.first());
      if let Some(session) = all {
         self.presence(session, Some(user));
      }
   }
}

/// Takes what the event `raw` tells and returns whose presence changed.
pub fn read(raw: &Value) -> Vec<u64> {
   let mut reading = Reading::default();
   let list = raw.items();
   if !list.is_empty() {
      if list
         .iter()
         .all(|session| session.get("session_id").is_some())
      {
         reading.sessions(&list);
      } else {
         reading.presences(Some(raw));
      }
      return reading.changed;
   }
   if let Some(sessions) = raw.get("sessions") {
      reading.sessions(&sessions.items());
   }
   for guild in raw
      .get("guilds")
      .map(|guilds| guilds.items())
      .unwrap_or_default()
   {
      reading.presences(guild.get("presences").as_ref());
   }
   reading.presences(raw.get("presences").as_ref());
   if let Some(merged) = raw.get("merged_presences") {
      reading.presences(merged.get("friends").as_ref());
      for guild in merged
         .get("guilds")
         .map(|guilds| guilds.items())
         .unwrap_or_default()
      {
         reading.presences(Some(&guild));
      }
      reading.forget_the_rest();
      COMPLETE.set(true);
   }
   for op in raw.get("ops").map(|ops| ops.items()).unwrap_or_default() {
      let items = op
         .get("items")
         .map_or_else(|| op.get("item").into_iter().collect(), |items| items.items());
      for member in items.iter().filter_map(|item| item.get("member")) {
         reading.member(&member);
      }
   }
   for member in raw
      .get("members")
      .map(|members| members.items())
      .unwrap_or_default()
   {
      reading.member(&member);
   }
   reading.presence(raw, None);
   reading.changed
}
