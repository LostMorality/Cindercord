use std::{
   cell::RefCell,
   collections::HashSet,
};

use sunbird::plugin::{
   discord::get,
   entities::Message,
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   ui::{
      Action,
      Choice,
      Decorator,
      MessageAction,
      Piece,
      Rendered,
      add_message_action,
      decorate,
   },
};
use sunbird_sdk::Decoration;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "maxNames",
      title = "Names per reaction",
      description = "How many names to list for each reaction before counting the rest (1 to 100)",
      default = 10.0
   )]
   max_names: f64,
   #[setting(
      key = "liveUpdate",
      title = "Live updates",
      description = "Refresh a shown list when someone adds or removes a reaction",
      default = true
   )]
   live_update: bool,
}

const MAX_SHOWN: usize = 256;
const REACTION_EVENTS: [&str; 4] = [
   "MESSAGE_REACTION_ADD",
   "MESSAGE_REACTION_REMOVE",
   "MESSAGE_REACTION_REMOVE_ALL",
   "MESSAGE_REACTION_REMOVE_EMOJI",
];

/// One reaction on a shown message, and who added it as far as Discord's
/// list goes.
#[derive(Clone)]
struct Reaction {
   /// The emoji as the reactions endpoint takes it: the character itself,
   /// or `name:id` for a custom one.
   key:   String,
   /// The emoji as Discord markup draws it.
   shown: String,
   count: u64,
   names: Vec<String>,
}

struct Shown {
   channel:   u64,
   reactions: Vec<Reaction>,
}

#[derive(Default)]
struct State {
   decorator: Option<Decorator>,
   markup:    bool,
   action:    Option<Action>,
   hooks:     Vec<Subscription>,
   shown:     Vec<(u64, Shown)>,
   /// Messages being fetched, so a burst of reaction events asks once.
   busy:      HashSet<u64>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
}

fn url_encode(value: &str) -> String {
   let mut out = String::with_capacity(value.len());
   for byte in value.as_bytes() {
      match *byte {
         b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b':' => {
            out.push(*byte as char)
         },
         _ => out.push_str(&format!("%{byte:02X}")),
      }
   }
   out
}

/// Keeps a name from turning into markup in the markup decoration.
fn escape_markup(text: &str) -> String {
   let mut out = String::with_capacity(text.len());
   for c in text.chars() {
      if matches!(c, '\\' | '*' | '_' | '~' | '|' | '`' | '<' | '>' | ':' | '#' | '@' | '[' | ']') {
         out.push('\\');
      }
      out.push(c);
   }
   out
}

/// The endpoint key and markup of a reaction's `emoji` object.
fn emoji(json: &Value, markup: bool) -> Option<(String, String)> {
   let name = json.get("name").and_then(|name| name.text()).unwrap_or_default();
   match json.get("id").and_then(|id| id.unsigned()) {
      Some(id) => {
         let name = if name.is_empty() { "emoji".to_owned() } else { name };
         let animated = json.get("animated").and_then(|flag| flag.boolean()) == Some(true);
         let shown = if markup {
            format!("<{}:{name}:{id}>", if animated { "a" } else { "" })
         } else {
            format!(":{name}:")
         };
         Some((format!("{name}:{id}"), shown))
      },
      None if !name.is_empty() => Some((name.clone(), name)),
      None => None,
   }
}

fn reactions_of(message: &Value, markup: bool) -> Vec<Reaction> {
   message
      .get("reactions")
      .map(|list| list.items())
      .unwrap_or_default()
      .into_iter()
      .filter_map(|reaction| {
         let (key, shown) = emoji(&reaction.get("emoji")?, markup)?;
         let count = reaction
            .get("count_details")
            .and_then(|details| details.get("normal"))
            .or_else(|| reaction.get("count"))
            .and_then(|count| count.unsigned())
            .unwrap_or(0);
         Some(Reaction {
            key,
            shown,
            count,
            names: Vec::new(),
         })
      })
      .collect()
}

async fn reactors(channel: u64, message: u64, key: &str) -> Result<Vec<String>, String> {
   let path = format!(
      "/channels/{channel}/messages/{message}/reactions/{}?limit=100&type=0",
      url_encode(key)
   );
   let response = get(path).await.map_err(|err| format!("{err:?}"))?;
   if response.status == 429 {
      return Err("Discord is rate limiting, try again in a moment".to_owned());
   }
   if response.status != 200 {
      return Err(format!("Discord answered HTTP {}", response.status));
   }
   let users = Value::parse(&response.body).ok_or("Discord answered something that is not JSON")?;
   Ok(users
      .items()
      .into_iter()
      .filter_map(|user| {
         user
            .get("global_name")
            .and_then(|name| name.text())
            .filter(|name| !name.is_empty())
            .or_else(|| user.get("username").and_then(|name| name.text()))
      })
      .collect())
}

fn invalidate(id: u64) {
   STATE.with_borrow(|state| {
      if let Some(decorator) = &state.decorator {
         decorator.invalidate(Some(id));
      }
   });
}

fn store(id: u64, shown: Shown) {
   STATE.with_borrow_mut(|state| {
      state.shown.retain(|(key, _)| *key != id);
      state.shown.push((id, shown));
      if state.shown.len() > MAX_SHOWN {
         state.shown.remove(0);
      }
   });
   invalidate(id);
}

/// Fetches who added each of `reactions` and draws the list under `id`.
async fn load(channel: u64, id: u64, mut reactions: Vec<Reaction>) {
   if STATE.with_borrow_mut(|state| !state.busy.insert(id)) {
      return;
   }
   for reaction in &mut reactions {
      match reactors(channel, id, &reaction.key).await {
         Ok(names) => reaction.names = names,
         Err(err) => {
            write(Level::Warn, &format!("reactions on {id}: {err}"));
            reaction.names.clear();
         },
      }
   }
   STATE.with_borrow_mut(|state| state.busy.remove(&id));
   store(id, Shown { channel, reactions });
}

fn line(reaction: &Reaction, limit: usize, markup: bool) -> String {
   let names = reaction
      .names
      .iter()
      .take(limit)
      .map(|name| if markup { escape_markup(name) } else { name.clone() })
      .collect::<Vec<_>>();
   let listed = names.len() as u64;
   let total = reaction.count.max(reaction.names.len() as u64);
   let mut text = format!("{} ", reaction.shown);
   if names.is_empty() {
      text.push_str(&format!("{total}"));
   } else {
      text.push_str(&names.join(", "));
      if total > listed {
         text.push_str(&format!(" +{}", total - listed));
      }
   }
   text
}

/// The reaction events carry the message and emoji; the list is fetched
/// again for that message rather than patched, since an event alone has no
/// display name in DMs.
async fn on_reaction(payload: &Payload) {
   let json = payload.json();
   let Some(id) = json.get("message_id").and_then(|id| id.unsigned()) else {
      return;
   };
   let Some((channel, markup)) = STATE.with_borrow(|state| {
      state
         .shown
         .iter()
         .find(|(key, _)| *key == id)
         .map(|(_, shown)| (shown.channel, state.markup))
   }) else {
      return;
   };
   let message = match get(format!("/channels/{channel}/messages?limit=1&around={id}")).await {
      Ok(response) if response.status == 200 => Value::parse(&response.body).and_then(|list| {
         list
            .items()
            .into_iter()
            .find(|found| found.get("id").and_then(|found| found.unsigned()) == Some(id))
      }),
      Ok(response) => {
         write(Level::Warn, &format!("re-reading {id}: HTTP {}", response.status));
         None
      },
      Err(err) => {
         write(Level::Warn, &format!("re-reading {id}: {err:?}"));
         None
      },
   };
   let Some(message) = message else {
      return;
   };
   let reactions = reactions_of(&message, markup);
   if reactions.is_empty() {
      STATE.with_borrow_mut(|state| state.shown.retain(|(key, _)| *key != id));
      invalidate(id);
      return;
   }
   load(channel, id, reactions).await;
}

struct WhoReacted;

#[sunbird_sdk::plugin(
   settings: Options,
   grants: [gateway, discord_read],
   description: "Lists who added each reaction under a message, from its message menu",
   version: "0.1.1",
   author: "Cindercord",
)]
impl Plugin for WhoReacted {
   async fn init() -> Result<(), String> {
      let (decorator, markup) = match decorate(0, Decoration::MessageContentMarkup.name(), 0) {
         Ok(decorator) => (decorator, true),
         Err(_) => (decorate(0, Decoration::MessageContent.name(), 0)?, false),
      };
      let action = add_message_action(0, &MessageAction {
         row:         Choice {
            label:  "Who Reacted".to_owned(),
            icon:   None,
            danger: false,
         },
         priority:    0,
         conditional: true,
         children:    vec![],
      })?;
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let mut hooks = Vec::new();
      for event in REACTION_EVENTS {
         match subscribe(0, event, all) {
            Ok(hook) => hooks.push(hook),
            Err(err) => write(Level::Warn, &format!("{event} is not tracked: {err:?}")),
         }
      }
      STATE.with_borrow_mut(|state| {
         state.decorator = Some(decorator);
         state.markup = markup;
         state.action = Some(action);
         state.hooks = hooks;
      });
      Ok(())
   }

   async fn gateway_event(_tag: u32, payload: &Payload) {
      if Options::load().live_update {
         on_reaction(payload).await;
      }
   }

   fn action_visible(_tag: u32, message: &Message) -> bool {
      message
         .json()
         .get("reactions")
         .is_some_and(|list| !list.items().is_empty())
   }

   async fn message_action(_tag: u32, _child: Option<u32>, message: &Message) {
      let (Some(id), Some(channel)) = (message.id(), message.channel()) else {
         return;
      };
      let markup = STATE.with_borrow(|state| state.markup);
      let reactions = reactions_of(&message.json(), markup);
      if reactions.is_empty() {
         return;
      }
      // A second press hides the list again.
      let hidden = STATE.with_borrow_mut(|state| {
         let before = state.shown.len();
         state.shown.retain(|(key, _)| *key != id);
         before != state.shown.len()
      });
      if hidden {
         invalidate(id);
         return;
      }
      load(channel, id, reactions).await;
   }

   #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped to 1..=100")]
   fn render(_tag: u32, id: u64) -> Option<Rendered> {
      let limit = Options::load().max_names.round().clamp(1.0, 100.0) as usize;
      STATE.with_borrow(|state| {
         let (_, shown) = state.shown.iter().find(|(key, _)| *key == id)?;
         let text = shown
            .reactions
            .iter()
            .map(|reaction| line(reaction, limit, state.markup))
            .collect::<Vec<_>>()
            .join("\n");
         Some(Rendered {
            pieces: vec![Piece {
               text,
               color: None,
               icons: vec![],
            }],
            tint:   None,
         })
      })
   }
}
