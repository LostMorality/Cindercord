use std::{
   cell::RefCell,
   collections::BTreeMap,
};

use exports::sunbird::plugin::discord_write_handler::RequestVerdict;
use sunbird::plugin::{
   discord::{
      Endpoint,
      Interceptor,
      Method,
      Pattern,
      Request,
      Route,
   },
   discord_write::{
      Write,
      WriteMethod,
      intercept_requests,
      send,
   },
   entities::{
      Body,
      Message,
   },
   host::{
      defer,
      now,
   },
   json::{
      Kind,
      Value,
   },
   log::{
      Level,
      write,
   },
   messages::{
      PickHook,
      hook_sticker_picks,
   },
   storage,
   types::Place,
   ui::{
      Action,
      Choice,
      MessageAction,
      add_message_action,
      toast,
   },
};

/// Discord's "Wumpus waves hello", the sticker its wave button sends.
const WUMPUS_WAVE: u64 = 749_054_660_769_218_631;
const MEMBER_JOIN: u64 = 7;
const DEFAULT_KEY: &str = "defaultSticker";
const WELCOME_KEY: &str = "welcomeStickers";
const PICK_WINDOW_MS: u64 = 2 * 60 * 1000;
const MAX_WELCOME: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   GreetRequest,
   GreetWith,
   SetDefault,
   ClearDefault,
   Pick,
   Send,
   Disarm,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum GreetMode {
   #[choice(value = "Greet", label = "Greet (max 3)")]
   Greet,
   #[choice(value = "Message", label = "Normal message")]
   NormalMessage,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "greetMode",
      title = "Greet Mode",
      description = "How welcome stickers are sent. Greet is Discord's real greet, limited to 3 per message; Normal message sends a reply with no limit. Other stickers always go out as a reply.",
      default = GreetMode::Greet
   )]
   greet_mode: GreetMode,
}

/// The submenu rows of "Greet with sticker", by index.
const SEND_DEFAULT: u32 = 0;
const SEND_WAVE: u32 = 1;
const PICK_AND_SEND: u32 = 2;
const PICK_DEFAULT: u32 = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Armed {
   Greet,
   Default,
}

#[derive(Clone, Copy)]
struct Target {
   channel: u64,
   guild:   Option<u64>,
   message: Option<u64>,
}

struct Pending {
   target:  Target,
   sticker: u64,
   /// The reply body Discord's own greet carried, kept as sent.
   reference: Option<String>,
}

struct Pick {
   hook:   PickHook,
   armed:  Armed,
   target: Target,
   until:  u64,
}

#[derive(Default)]
struct State {
   hooks:   Vec<Interceptor>,
   actions: Vec<Action>,
   pick:    Option<Pick>,
   pending: BTreeMap<u64, Pending>,
   next:    u64,
   /// Set while this plugin's own greet is in flight, so its request hook leaves it alone.
   own_greet: bool,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

fn default_sticker() -> Option<u64> {
   storage::get(DEFAULT_KEY)
      .and_then(|text| Value::parse(&text))
      .and_then(|value| value.text().or_else(|| value.unsigned().map(|id| id.to_string())))
      .and_then(|id| id.parse().ok())
}

fn save_default(sticker: Option<u64>) {
   match sticker {
      Some(id) => {
         if let Err(err) = storage::set(DEFAULT_KEY, &format!("\"{id}\"")) {
            write(Level::Warn, &format!("saving the default sticker: {}", err.name()));
            toast("Couldn't save the greet sticker");
            return;
         }
         toast("Greet sticker set");
      },
      None => {
         storage::delete(DEFAULT_KEY);
         toast("Greet sticker cleared, the wave button sends Wumpus again");
      },
   }
}

/// Welcome stickers seen in Discord's own greets. Only these may go through the greet endpoint.
fn welcome_stickers() -> Vec<u64> {
   let mut list = storage::get(WELCOME_KEY)
      .and_then(|text| Value::parse(&text))
      .map(|value| {
         value
            .items()
            .iter()
            .filter_map(|item| item.text().and_then(|id| id.parse().ok()))
            .collect::<Vec<u64>>()
      })
      .unwrap_or_default();
   if !list.contains(&WUMPUS_WAVE) {
      list.insert(0, WUMPUS_WAVE);
   }
   list
}

fn learn_welcome(ids: &[u64]) {
   let mut list = welcome_stickers();
   let before = list.len();
   for id in ids {
      if !list.contains(id) {
         list.push(*id);
      }
   }
   if list.len() == before {
      return;
   }
   list.truncate(MAX_WELCOME);
   let text = format!(
      "[{}]",
      list.iter().map(|id| format!("\"{id}\"")).collect::<Vec<_>>().join(",")
   );
   if let Err(err) = storage::set(WELCOME_KEY, &text) {
      write(Level::Warn, &format!("saving welcome stickers: {}", err.name()));
   }
}

fn snowflake(value: &Value) -> Option<u64> {
   value
      .text()
      .and_then(|text| text.parse().ok())
      .or_else(|| value.unsigned())
}

fn sticker_ids(data: &Value) -> Vec<u64> {
   data
      .get("sticker_ids")
      .map(|ids| ids.items().iter().filter_map(snowflake).collect())
      .unwrap_or_default()
}

fn reference_json(target: &Target) -> Option<String> {
   let message = target.message?;
   let guild = target
      .guild
      .map(|guild| format!(",\"guild_id\":\"{guild}\""))
      .unwrap_or_default();
   Some(format!(
      "{{\"message_id\":\"{message}\",\"channel_id\":\"{}\"{guild}}}",
      target.channel
   ))
}

fn uses_greet(sticker: u64) -> bool {
   Options::load().greet_mode == GreetMode::Greet && welcome_stickers().contains(&sticker)
}

async fn send_sticker(target: Target, sticker: u64, reference: Option<String>) {
   let reference = reference.or_else(|| reference_json(&target));
   let reply = reference
      .as_ref()
      .map(|reference| format!(",\"message_reference\":{reference}"))
      .unwrap_or_default();
   let request = if uses_greet(sticker) {
      Write {
         method: WriteMethod::Post,
         path:   format!("/channels/{}/greet", target.channel),
         body:   Some(format!("{{\"sticker_ids\":[\"{sticker}\"]{reply}}}")),
      }
   } else {
      let mentions = if reference.is_some() {
         ",\"allowed_mentions\":{\"replied_user\":true}"
      } else {
         ""
      };
      Write {
         method: WriteMethod::Post,
         path:   format!("/channels/{}/messages", target.channel),
         body:   Some(format!(
            "{{\"content\":\"\",\"tts\":false,\"sticker_ids\":[\"{sticker}\"]{reply}{mentions}}}"
         )),
      }
   };
   let greet = matches!(request.path.rsplit('/').next(), Some("greet"));
   if greet {
      STATE.with_borrow_mut(|state| state.own_greet = true);
   }
   let result = send(request).await;
   if greet {
      STATE.with_borrow_mut(|state| state.own_greet = false);
   }
   match result {
      Ok(response) if (200..300).contains(&response.status) => {},
      Ok(response) if response.status == 429 => toast("Rate limited, try again in a moment."),
      Ok(response) if response.status == 403 => toast("You can't send that sticker here"),
      Ok(response) => {
         write(Level::Warn, &format!("greet sticker send: HTTP {}", response.status));
         toast("Couldn't send the greet sticker");
      },
      Err(err) => {
         write(Level::Warn, &format!("greet sticker send: {}", err.name()));
         toast("Couldn't reach Discord");
      },
   }
}

fn queue(target: Target, sticker: u64, reference: Option<String>) {
   let key = STATE.with_borrow_mut(|state| {
      let key = state.next;
      state.next = state.next.wrapping_add(1);
      state.pending.insert(key, Pending {
         target,
         sticker,
         reference,
      });
      key
   });
   defer(Hook::Send.into(), key);
}

fn target_of(message: &Message) -> Option<Target> {
   Some(Target {
      channel: message.channel()?,
      guild:   message.guild(),
      message: message.id(),
   })
}

fn first_sticker(message: &Message) -> Option<u64> {
   message.sticker_items().first().map(|item| item.id)
}

fn is_member_join(message: &Message) -> bool {
   let json = message.json();
   json.kind() == Kind::Object
      && json.get("type").and_then(|kind| kind.unsigned()) == Some(MEMBER_JOIN)
}

fn arm(armed: Armed, target: Target) {
   let hook = hook_sticker_picks(Hook::Pick.into());
   STATE.with_borrow_mut(|state| {
      state.pick = Some(Pick {
         hook,
         armed,
         target,
         until: now() + PICK_WINDOW_MS,
      });
   });
   toast(match armed {
      Armed::Greet => "Pick a sticker in the sticker picker to greet with",
      Armed::Default => "Pick a sticker in the sticker picker to make it the default",
   });
}

fn channel_of(path: &str) -> Option<u64> {
   path.strip_prefix("/channels/")?.split('/').next()?.parse().ok()
}

fn choice(label: &str) -> Choice {
   Choice {
      label:  label.to_owned(),
      icon:   None,
      danger: false,
   }
}

fn action(label: &str, priority: i32, children: &[&str]) -> MessageAction {
   MessageAction {
      row: choice(label),
      priority,
      conditional: true,
      children: children.iter().map(|label| choice(label)).collect(),
   }
}

struct GreetStickerPickerPlus;

#[sunbird_sdk::plugin(
   tags: Hook,
   settings: Options,
   grants: [discord_write, messages],
   description: "Pick which sticker the wave button sends, greet join messages with any sticker, and send greets as normal replies",
   version: "0.1.1",
   author: "Cindercord",
)]
impl Plugin for GreetStickerPickerPlus {
   async fn init() -> Result<(), String> {
      let greet = intercept_requests(Hook::GreetRequest.into(), &Route {
         method:   Some(Method::Post),
         endpoint: Endpoint::Path(Pattern {
            prefix: "/channels/".to_owned(),
            suffix: Some("/greet".to_owned()),
         }),
      });
      let greet_with = add_message_action(
         Hook::GreetWith.into(),
         &action("Greet with sticker", 5, &[
            "Send default sticker",
            "Send Wumpus wave",
            "Pick from picker",
            "Pick new default",
         ]),
      )?;
      let set_default = add_message_action(
         Hook::SetDefault.into(),
         &action("Use as greet sticker", 0, &[]),
      )?;
      let clear_default = add_message_action(
         Hook::ClearDefault.into(),
         &action("Clear greet sticker", 0, &[]),
      )?;
      STATE.with_borrow_mut(|state| {
         state.hooks = vec![greet];
         state.actions = vec![greet_with, set_default, clear_default];
      });
      Ok(())
   }

   fn action_visible(tag: Hook, message: &Message) -> bool {
      match tag {
         Hook::GreetWith => is_member_join(message),
         Hook::SetDefault => {
            first_sticker(message).is_some_and(|id| Some(id) != default_sticker())
         },
         Hook::ClearDefault => {
            first_sticker(message).is_some_and(|id| Some(id) == default_sticker())
         },
         _ => false,
      }
   }

   async fn message_action(tag: Hook, child: Option<u32>, message: &Message) {
      match tag {
         Hook::GreetWith => {
            let Some(target) = target_of(message) else {
               toast("This message can't be greeted");
               return;
            };
            match child {
               Some(SEND_DEFAULT) => match default_sticker() {
                  Some(sticker) => send_sticker(target, sticker, None).await,
                  None => toast("No default greet sticker yet"),
               },
               Some(SEND_WAVE) => send_sticker(target, WUMPUS_WAVE, None).await,
               Some(PICK_AND_SEND) => arm(Armed::Greet, target),
               Some(PICK_DEFAULT) => arm(Armed::Default, target),
               _ => {},
            }
         },
         Hook::SetDefault => {
            if let Some(sticker) = first_sticker(message) {
               save_default(Some(sticker));
            }
         },
         Hook::ClearDefault => save_default(None),
         _ => {},
      }
   }

   fn sticker_picked(_tag: Hook, sticker: u64, place: Place) -> bool {
      let taken = STATE.with_borrow_mut(|state| {
         let pick = state.pick.as_ref()?;
         if now() > pick.until {
            return Some(None);
         }
         if place.channel.is_some_and(|channel| channel != pick.target.channel) {
            return None;
         }
         Some(Some((pick.armed, pick.target)))
      });
      // The hook is dropped from a deferred call, never from inside its own callback.
      let Some(taken) = taken else {
         return false;
      };
      defer(Hook::Disarm.into(), 0);
      let Some((armed, target)) = taken else {
         return false;
      };
      match armed {
         Armed::Greet => queue(target, sticker, None),
         Armed::Default => save_default(Some(sticker)),
      }
      true
   }

   async fn deferred(tag: Hook, id: u64) {
      match tag {
         Hook::Disarm => {
            let pick = STATE.with_borrow_mut(|state| state.pick.take());
            drop(pick.map(|pick| pick.hook));
         },
         Hook::Send => {
            let Some(pending) = STATE.with_borrow_mut(|state| state.pending.remove(&id)) else {
               return;
            };
            send_sticker(pending.target, pending.sticker, pending.reference).await;
         },
         _ => {},
      }
   }

   fn discord_request(tag: Hook, request: Request, body: &Body) -> RequestVerdict {
      if tag != Hook::GreetRequest || STATE.with_borrow(|state| state.own_greet) {
         return RequestVerdict::Keep;
      }
      let Some(data) = body.json() else {
         return RequestVerdict::Keep;
      };
      let sent = sticker_ids(&data);
      learn_welcome(&sent);
      let Some(sticker) = default_sticker() else {
         return RequestVerdict::Keep;
      };
      if uses_greet(sticker) {
         if sent.contains(&sticker) {
            return RequestVerdict::Keep;
         }
         if data.set("sticker_ids", &format!("[\"{sticker}\"]")) {
            return RequestVerdict::Replace(data.to_text());
         }
         return RequestVerdict::Keep;
      }
      let Some(channel) = request.channel.or_else(|| channel_of(&request.path)) else {
         return RequestVerdict::Keep;
      };
      let reference = data
         .get("message_reference")
         .filter(|reference| reference.kind() == Kind::Object)
         .map(|reference| reference.to_text());
      queue(
         Target {
            channel,
            guild: request.guild,
            message: None,
         },
         sticker,
         reference,
      );
      RequestVerdict::Drop
   }
}
