//! `Moyai`, a port of Equicord's.

mod audio;

use std::{
   cell::RefCell,
   collections::{
      HashMap,
      HashSet,
   },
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
use sunbird_sdk::Event;

const MOYAI: &str = "\u{1f5ff}";
const MOYAI_URL: &str =
   "https://raw.githubusercontent.com/Equicord/Equibored/main/sounds/moyai/moyai.mp3";
const MOYAI_URL_HD: &str =
   "https://raw.githubusercontent.com/Equicord/Equibored/main/sounds/moyai/moyai.wav";
const REACTION_ADD: &str = "MESSAGE_REACTION_ADD";
const VOICE_EFFECT: &str = "VOICE_CHANNEL_EFFECT_SEND";
const MOST: usize = 10;
const GAP_MS: u32 = 300;
/// `Relationship::type` of a blocked user.
const BLOCKED: u64 = 2;

/// A deferred call that plays one sound.
const BOOM: u32 = 0;
/// A deferred call that plays as many as its id says, one after another.
const BOOMS: u32 = 1;

#[derive(Clone, Copy, sunbird_sdk::Choice)]
enum Quality {
   #[choice(value = "Normal", label = "Normal")]
   Normal,
   #[choice(value = "HD", label = "HD")]
   Hd,
}

impl Quality {
   const fn url(self) -> &'static str {
      match self {
         Self::Normal => MOYAI_URL,
         Self::Hd => MOYAI_URL_HD,
      }
   }
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "marks:volume",
      title = "",
      description = "0,0.1,0.2,0.3,0.4,0.5,0.6,0.7,0.8,0.9,1"
   )]
   _volume_marks:          (),
   #[setting(
      key = "volume",
      title = "Volume",
      description = "Volume of the 🗿🗿🗿",
      min = 0.0,
      max = 1.0,
      step = 0.01,
      default = 0.5
   )]
   volume:                 f64,
   #[setting(
      key = "quality",
      title = "Quality",
      description = "Quality of the 🗿🗿🗿",
      default = Quality::Normal
   )]
   quality:                Quality,
   #[setting(
      key = "triggerWhenUnfocused",
      title = "Trigger When Unfocused",
      description = "Trigger the 🗿 even when the window is unfocused",
      default = true
   )]
   trigger_when_unfocused: bool,
   #[setting(
      key = "ignoreBots",
      title = "Ignore Bots",
      description = "Ignore bots",
      default = true
   )]
   ignore_bots:            bool,
   #[setting(
      key = "ignoreBlocked",
      title = "Ignore Blocked",
      description = "Ignore blocked users",
      default = true
   )]
   ignore_blocked:         bool,
}

thread_local! {
   static HOOKS: RefCell<Vec<Subscription>> = const { RefCell::new(Vec::new()) };
   /// Whether an account blocks a user, by what the gateway said since the
   /// start, which the client's cache takes a while to have.
   static CHANGED: RefCell<HashMap<(Option<u64>, u64), bool>> = RefCell::new(HashMap::new());
}

/// The length of the emoji `text` starts with, when it is one like
/// `/<a?:\w*moy?ai\w*:\d{17,20}>/i`.
fn custom_moyai(text: &str) -> Option<usize> {
   let rest = text.strip_prefix('<')?;
   let rest = rest.strip_prefix(['a', 'A']).unwrap_or(rest).strip_prefix(':')?;
   let (name, rest) = rest.split_once(':')?;
   let (id, rest) = rest.split_once('>')?;
   let lower = name.to_ascii_lowercase();
   (name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
      && (lower.contains("moai") || lower.contains("moyai"))
      && (17..=20).contains(&id.len())
      && id.bytes().all(|byte| byte.is_ascii_digit()))
   .then(|| text.len() - rest.len())
}

fn moyai_count(message: &str) -> usize {
   let custom = message
      .match_indices('<')
      .filter(|&(at, _)| custom_moyai(&message[at..]).is_some())
      .count();
   (message.matches(MOYAI).count() + custom).min(MOST)
}

fn is_moyai(emoji: Option<Value>) -> bool {
   emoji
      .and_then(|emoji| emoji.get("name")?.text())
      .map(|name| name.to_lowercase())
      .is_some_and(|name| name == MOYAI || name.contains("moyai") || name.contains("moai"))
}

/// The client's own row for `user` in `table`.
async fn row(table: &str, user: u64) -> Option<Value> {
   let query = format!("SELECT CAST(v AS TEXT) FROM {table} WHERE k = ? LIMIT 1");
   let rows = match sql(query, vec![user.to_string()]).await {
      Ok(rows) => rows.rows,
      Err(err) => {
         write(Level::Warn, &format!("reading {table}: {err}"));
         return None;
      },
   };
   match rows.into_iter().next()?.into_iter().next()? {
      Cell::Text(text) => Value::parse(&text),
      _ => None,
   }
}

async fn is_blocked(user: Option<u64>) -> bool {
   let Some(user) = user else {
      return false;
   };
   if let Some(blocked) =
      CHANGED.with_borrow(|changed| changed.get(&(current_user(), user)).copied())
   {
      return blocked;
   }
   row("relationships", user)
      .await
      .and_then(|row| row.get("type")?.unsigned())
      == Some(BLOCKED)
}

async fn is_bot(user: u64) -> bool {
   row("users", user).await.and_then(|row| row.get("bot")?.boolean()) == Some(true)
}

async fn boom() {
   let options = Options::load();
   if !options.trigger_when_unfocused && window_focused() == Some(false) {
      return;
   }
   let url = options.quality.url();
   if let Err(err) = audio::load(url).await {
      write(Level::Error, &err);
      return;
   }
   if let Err(err) = audio::play(url, options.volume).await {
      write(Level::Error, &format!("playing: {}", err.name()));
   }
}

fn relationship(event: &str, json: &Value) {
   let Some(user) = json.get("id").and_then(|id| id.unsigned()) else {
      return;
   };
   let blocked = event != Event::RelationshipRemove.name()
      && json.get("type").and_then(|kind| kind.unsigned()) == Some(BLOCKED);
   CHANGED.with_borrow_mut(|changed| changed.insert((current_user(), user), blocked));
}

/// Brings what [`CHANGED`] says of an account up to its READY, as another
/// device may have blocked or unblocked someone while this one was offline.
fn connected(json: &Value) {
   let account = json.get("user").and_then(|user| user.get("id")?.unsigned());
   let blocked = json.get("relationships").map(|relationships| {
      relationships
         .items()
         .iter()
         .filter(|one| one.get("type").and_then(|kind| kind.unsigned()) == Some(BLOCKED))
         .filter_map(|one| one.get("id")?.unsigned())
         .collect::<HashSet<_>>()
   });
   CHANGED.with_borrow_mut(|changed| {
      match blocked {
         Some(blocked) => {
            for ((of, user), known) in changed {
               if *of == account {
                  *known = blocked.contains(user);
               }
            }
         },
         None => changed.retain(|(of, _), _| *of != account),
      }
   });
}

async fn message(payload: &Payload) {
   let options = Options::load();
   let Some(message) = payload.message() else {
      return;
   };
   let author = message.author();
   if options.ignore_bots && author.as_ref().is_some_and(|author| author.bot()) {
      return;
   }
   let count = moyai_count(&message.content().unwrap_or_default());
   if count == 0
      || options.ignore_blocked && is_blocked(author.and_then(|author| author.id())).await
   {
      return;
   }
   defer(BOOMS, count as u64);
}

async fn reaction(json: &Value) {
   if !is_moyai(json.get("emoji")) {
      return;
   }
   let options = Options::load();
   if options.ignore_bots {
      let sent = json
         .get("member")
         .and_then(|member| member.get("user")?.get("bot")?.boolean());
      let bot = match (sent, json.get("user_id").and_then(|id| id.unsigned())) {
         (Some(bot), _) => bot,
         (None, Some(user)) => is_bot(user).await,
         (None, None) => false,
      };
      if bot {
         return;
      }
   }
   // The original asks about the message's author, not who reacted.
   let author = json.get("message_author_id").and_then(|id| id.unsigned());
   if options.ignore_blocked && is_blocked(author).await {
      return;
   }
   defer(BOOM, 0);
}

struct Moyai;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [gateway, http, surfaces],
   description: "Plays a 🗿 sound effect whenever a moyai emoji is sent, reacted, or used as a voice effect in your current channel.",
   version: "1.0.0",
   min_sunbird: "2026.12.24.1700",
   author: "Megumin, Nuckyz",
)]
impl Plugin for Moyai {
   async fn init() -> Result<(), String> {
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let messages = subscribe(0, Event::MessageCreate.name(), all)
         .map_err(|err| format!("no messages: {}", err.name()))?;
      let mut hooks = vec![messages];
      for event in [
         Event::Ready.name(),
         REACTION_ADD,
         VOICE_EFFECT,
         Event::RelationshipAdd.name(),
         Event::RelationshipUpdate.name(),
         Event::RelationshipRemove.name(),
      ] {
         match subscribe(0, event, all) {
            Ok(hook) => hooks.push(hook),
            Err(err) => write(Level::Warn, &format!("{event}: {}", err.name())),
         }
      }
      HOOKS.set(hooks);
      Ok(())
   }

   async fn deferred(tag: u32, id: u64) {
      if tag == BOOM {
         boom().await;
         return;
      }
      // Loaded up front, or every sound until it is here would ask for it. One
      // that fails is reported as it should play.
      let _ = audio::load(Options::load().quality.url()).await;
      for _ in 0..id {
         defer(BOOM, 0);
         sleep(GAP_MS).await;
      }
   }

   async fn gateway_event(_tag: u32, payload: &Payload) {
      let event = payload.event();
      if event == VOICE_EFFECT {
         if is_moyai(payload.json().get("emoji")) {
            defer(BOOM, 0);
         }
         return;
      }
      if event == Event::Ready.name() {
         connected(&payload.json());
         return;
      }
      if event.starts_with("RELATIONSHIP_") {
         relationship(&event, &payload.json());
         return;
      }
      let channel = payload.channel();
      if channel.is_none() || channel != current_place().channel {
         return;
      }
      if event == REACTION_ADD {
         reaction(&payload.json()).await;
      } else {
         message(payload).await;
      }
   }
}
