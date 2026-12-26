use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::BTreeMap,
};

use exports::sunbird::plugin::messages_handler::Verdict;
use sunbird::plugin::{
   discord::get,
   discord_write::{
      Write,
      WriteMethod,
      send as write,
   },
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      defer,
      sleep,
   },
   json::Value,
   messages::{
      SendHook,
      hook_send,
   },
   stores::{
      self,
      sql,
   },
   types::Place,
   ui::toast,
};
use sunbird_sdk::Event;

/// Discord returns at most this many messages per page.
const MAX_BACK: usize = 100;
/// The host answers a dropped send with a stand-in message and queues its
/// removal 400 ms later, run on the next gateway event. Writing after that
/// makes the reaction's own event the one that takes the stand-in off, so it
/// goes at once even in a channel with nothing else going on.
const AFTER_STAND_IN_MS: u32 = 600;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Send,
   Emojis,
   React,
}

#[derive(Clone)]
enum Emoji {
   /// Ready for the reaction path: `name:id` or the emoji itself.
   Resolved(String),
   /// `:name:`, a custom emoji to look up.
   Named(String),
}

struct Pending {
   channel: u64,
   guild:   Option<u64>,
   back:    usize,
   emoji:   Emoji,
   text:    String,
}

struct CustomEmoji {
   name: String,
   id:   u64,
}

#[derive(Default)]
struct State {
   _send:   Option<SendHook>,
   _hooks:  Vec<Subscription>,
   /// Each server's custom emojis, by server id.
   emojis:  BTreeMap<u64, Vec<CustomEmoji>>,
   pending: BTreeMap<u64, Pending>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
   static NEXT: Cell<u64> = const { Cell::new(0) };
}

fn valid_name(name: &str) -> bool {
   (2..=32).contains(&name.len())
      && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

/// The plusses and emoji of `+:name:`, `++<:name:id>` or `+++👍`.
fn parse(text: &str) -> Option<(usize, Emoji)> {
   let text = text.trim();
   let rest = text.trim_start_matches('+');
   let back = text.len() - rest.len();
   if back == 0 || back > MAX_BACK || rest.is_empty() {
      return None;
   }
   if let Some(inner) = rest.strip_prefix('<').and_then(|inner| inner.strip_suffix('>')) {
      let inner = inner.strip_prefix("a:").or_else(|| inner.strip_prefix(':'))?;
      let (name, id) = inner.split_once(':')?;
      let id: u64 = id.parse().ok()?;
      return valid_name(name).then(|| (back, Emoji::Resolved(format!("{name}:{id}"))));
   }
   if let Some(name) = rest.strip_prefix(':').and_then(|name| name.strip_suffix(':')) {
      return valid_name(name).then(|| (back, Emoji::Named(name.to_owned())));
   }
   let unicode = rest.chars().count() <= 16
      && !rest
         .chars()
         .any(|char| char.is_ascii() && (char.is_ascii_alphanumeric() || !char.is_ascii_graphic()))
      && !rest.contains(['<', '>', ':', '+', '*', '_', '`', '~', '|']);
   unicode.then(|| (back, Emoji::Resolved(rest.to_owned())))
}

fn read_emojis(list: &Value) -> Vec<CustomEmoji> {
   list
      .items()
      .iter()
      .filter_map(|emoji| {
         Some(CustomEmoji {
            name: emoji.get("name")?.text()?,
            id:   emoji.get("id")?.unsigned()?,
         })
      })
      .collect()
}

/// Remembers the custom emojis of the server object `guild`, when it lists
/// them.
fn learn_guild(guild: &Value) {
   let id = guild.get("id").and_then(|id| id.unsigned());
   if let (Some(id), Some(list)) = (id, guild.get("emojis")) {
      learn(id, read_emojis(&list));
   }
}

fn learn(guild: u64, emojis: Vec<CustomEmoji>) {
   STATE.with_borrow_mut(|state| {
      state.emojis.insert(guild, emojis);
   });
}

/// `name:id` of the custom emoji `name`, from the open server first.
fn lookup(name: &str, guild: Option<u64>) -> Option<String> {
   STATE.with_borrow(|state| {
      let from = |list: &Vec<CustomEmoji>| {
         list
            .iter()
            .find(|emoji| emoji.name == name)
            .map(|emoji| format!("{}:{}", emoji.name, emoji.id))
      };
      guild
         .and_then(|guild| state.emojis.get(&guild))
         .and_then(from)
         .or_else(|| state.emojis.values().find_map(from))
   })
}

/// Reads the servers Discord already cached, so emojis resolve before any gateway event.
async fn seed() {
   // Older builds keep a server's emojis in its own row.
   let queries = [
      "SELECT k, CAST(v AS TEXT) FROM guild_emojis",
      "SELECT k, json_extract(CAST(v AS TEXT), '$.emojis') FROM guilds",
   ];
   let mut found = sql(queries[0].to_owned(), Vec::new()).await;
   if found.is_err() {
      found = sql(queries[1].to_owned(), Vec::new()).await;
   }
   let Ok(rows) = found else {
      return;
   };
   for row in rows.rows {
      let mut cells = row.into_iter();
      let id = match cells.next() {
         Some(stores::Cell::Integer(id)) => u64::try_from(id).ok(),
         Some(stores::Cell::Text(id)) => id.parse().ok(),
         _ => None,
      };
      let json = match cells.next() {
         Some(stores::Cell::Text(text)) => Value::parse(&text),
         _ => None,
      };
      if let (Some(id), Some(list)) = (id, json) {
         // What an event said meanwhile is newer.
         STATE.with_borrow_mut(|state| {
            state
               .emojis
               .entry(id)
               .or_insert_with(|| read_emojis(&list));
         });
      }
   }
}

fn encode(text: &str) -> String {
   text
      .bytes()
      .map(|byte| {
         if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b':') {
            char::from(byte).to_string()
         } else {
            format!("%{byte:02X}")
         }
      })
      .collect()
}

/// Sends `request`, waiting out one rate limit.
async fn send(request: Write) -> Result<(), String> {
   let attempt = || {
      Write {
         method: request.method,
         path:   request.path.clone(),
         body:   request.body.clone(),
      }
   };
   let mut response = write(attempt()).await.map_err(|err| format!("{err:?}"))?;
   if response.status == 429 {
      let wait = Value::parse(&response.body)
         .and_then(|body| body.get("retry_after")?.number())
         .unwrap_or(1.0)
         .clamp(0.0, 10.0);
      #[expect(
         clippy::cast_possible_truncation,
         clippy::cast_sign_loss,
         reason = "clamped to ten seconds"
      )]
      sleep((wait * 1000.0) as u32).await;
      response = write(attempt()).await.map_err(|err| format!("{err:?}"))?;
   }
   if (200..300).contains(&response.status) {
      return Ok(());
   }
   Err(
      Value::parse(&response.body)
         .and_then(|body| body.get("message")?.text())
         .unwrap_or_else(|| format!("HTTP {}", response.status)),
   )
}

/// The custom emoji `name` from the open server's list, fetched now.
async fn fetch_named(name: &str, guild: u64) -> Option<String> {
   let response = get(format!("/guilds/{guild}/emojis")).await.ok()?;
   if !(200..300).contains(&response.status) {
      return None;
   }
   let list = Value::parse(&response.body)?;
   let emojis = read_emojis(&list);
   let found = emojis
      .iter()
      .find(|emoji| emoji.name == name)
      .map(|emoji| format!("{}:{}", emoji.name, emoji.id));
   learn(guild, emojis);
   found
}

/// The id of the message `back` places up from the newest in `channel`.
async fn nth_latest(channel: u64, back: usize) -> Result<u64, String> {
   let response = get(format!("/channels/{channel}/messages?limit={back}"))
      .await
      .map_err(|err| format!("{err:?}"))?;
   if !(200..300).contains(&response.status) {
      return Err(format!("HTTP {}", response.status));
   }
   Value::parse(&response.body)
      .and_then(|list| list.items().into_iter().nth(back - 1))
      .and_then(|message| message.get("id")?.unsigned())
      .ok_or_else(|| format!("there is no message {back} up"))
}

async fn react(pending: Pending) {
   let emoji = match &pending.emoji {
      Emoji::Resolved(emoji) => Some(emoji.clone()),
      Emoji::Named(name) => {
         match lookup(name, pending.guild) {
            Some(found) => Some(found),
            None => {
               match pending.guild {
                  Some(guild) => fetch_named(name, guild).await,
                  None => None,
               }
            },
         }
      },
   };
   let Some(emoji) = emoji else {
      // Not an emoji after all, so it goes out as the text it was.
      sleep(AFTER_STAND_IN_MS).await;
      let body = format!(r#"{{"content":{}}}"#, pending.text.to_json());
      if let Err(err) = send(Write {
         method: WriteMethod::Post,
         path:   format!("/channels/{}/messages", pending.channel),
         body:   Some(body),
      })
      .await
      {
         toast(&format!("Could not send the message ({err})"));
      }
      return;
   };
   let message = match nth_latest(pending.channel, pending.back).await {
      Ok(message) => message,
      Err(err) => {
         toast(&format!("Could not react: {err}"));
         return;
      },
   };
   sleep(AFTER_STAND_IN_MS).await;
   let path = format!(
      "/channels/{}/messages/{message}/reactions/{}/@me",
      pending.channel,
      encode(&emoji)
   );
   if let Err(err) = send(Write {
      method: WriteMethod::Put,
      path,
      body: None,
   })
   .await
   {
      toast(&format!("Could not react: {err}"));
   }
}

struct BetterPlusReacts;

#[sunbird_sdk::plugin(
   grants: [messages, discord_write, gateway],
   description: "The amount of plus before :emoji: is the message to add it to",
   version: "1.0.3",
   author: "Cindercord",
   tags: Hook,
)]
impl Plugin for BetterPlusReacts {
   async fn init() -> Result<(), String> {
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let hooks = [Event::Ready, Event::GuildCreate, Event::GuildEmojisUpdate]
         .into_iter()
         .filter_map(|event| subscribe(Hook::Emojis.into(), event.name(), all).ok())
         .collect();
      STATE.with_borrow_mut(|state| {
         state._send = Some(hook_send(Hook::Send.into()));
         state._hooks = hooks;
      });
      seed().await;
      Ok(())
   }

   fn send(_tag: Hook, text: String, place: Place) -> Verdict {
      let Some(channel) = place.channel else {
         return Verdict::Keep;
      };
      let Some((back, emoji)) = parse(&text) else {
         return Verdict::Keep;
      };
      // Discord's own single plus already reacts to the newest message.
      if back == 1 && matches!(emoji, Emoji::Named(_)) {
         return Verdict::Keep;
      }
      let id = NEXT.get();
      NEXT.set(id.wrapping_add(1));
      STATE.with_borrow_mut(|state| {
         state.pending.insert(id, Pending {
            channel,
            guild: place.guild,
            back,
            emoji,
            text,
         });
      });
      defer(Hook::React.into(), id);
      Verdict::Drop
   }

   async fn deferred(_tag: Hook, id: u64) {
      if let Some(pending) = STATE.with_borrow_mut(|state| state.pending.remove(&id)) {
         react(pending).await;
      }
   }

   async fn gateway_event(_tag: Hook, payload: &Payload) {
      let json = payload.json();
      match payload.event().as_str() {
         "READY" => {
            if let Some(guilds) = json.get("guilds") {
               for guild in guilds.items() {
                  learn_guild(&guild);
               }
            }
         },
         "GUILD_CREATE" => learn_guild(&json),
         "GUILD_EMOJIS_UPDATE" => {
            let id = json.get("guild_id").and_then(|id| id.unsigned());
            if let (Some(id), Some(list)) = (id, json.get("emojis")) {
               learn(id, read_emojis(&list));
            }
         },
         _ => {},
      }
   }
}
