//! Port of Equicord's BetterForwards by thororen, sadan, nin0dev,
//! VillainsRule and Davri.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/betterForwards

mod dialog;
mod footer;
mod look;
mod lookup;

use std::{
   cell::RefCell,
   collections::BTreeMap,
};

use exports::sunbird::plugin::{
   discord_write_handler::RequestVerdict,
   ui_handler::Event,
};
use sunbird::plugin::{
   discord::{
      Endpoint,
      Interceptor,
      Method,
      Request,
      Response,
      Route,
      get,
   },
   discord_write::{
      Write,
      WriteMethod,
      intercept_requests,
      intercept_responses,
      send,
   },
   entities::Body,
   host::defer,
   json::Value,
   log::{
      Level,
      write,
   },
   settings::define,
   surfaces::{
      Listener,
      call,
      listen,
   },
   tweaks::{
      Held,
      take,
   },
   types::Place,
   ui::{
      keys_held,
      toast,
   },
};
use sunbird_sdk::{
   Api,
   DecorationPart,
   DecorationParts,
   DecorationsKind,
   DecorationsOp,
   Surface,
   Tweak,
};

/// Discord's limit on a message's length, in characters.
const MAX_CHARS: usize = 2000;
/// Attachment links per resent message, as Equicord groups them.
const LINKS_PER_MESSAGE: usize = 5;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hook {
   Request,
   Response,
   Still,
   Footers,
   Dialog,
   Preview,
   Sent,
   Card,
   Everything,
   /// A file or an embed of the message in the dialog, by its place.
   File(u32),
   Embed(u32),
   /// The server and the channel message with this ID was forwarded from.
   Server(u64),
   Channel(u64),
}

/// The tags from here on are places and messages.
const PLACES: u32 = 16;
/// The places a file or an embed can have, far past what a message holds.
const MOST_PLACES: u32 = 1024;

thread_local! {
   /// The messages tags stand for, which are too large for one.
   static ORIGINALS: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
}

impl Hook {
   const PLAIN: [Self; 9] = [
      Self::Request,
      Self::Response,
      Self::Still,
      Self::Footers,
      Self::Dialog,
      Self::Preview,
      Self::Sent,
      Self::Card,
      Self::Everything,
   ];
}

fn original(id: u64) -> u32 {
   ORIGINALS.with_borrow_mut(|known| {
      let at = known.iter().position(|known| *known == id).unwrap_or_else(|| {
         known.push(id);
         known.len() - 1
      });
      u32::try_from(at).unwrap_or(0)
   })
}

impl From<Hook> for u32 {
   fn from(hook: Hook) -> Self {
      match hook {
         Hook::Request => 0,
         Hook::Response => 1,
         Hook::Still => 2,
         Hook::Footers => 3,
         Hook::Dialog => 4,
         Hook::Preview => 5,
         Hook::Sent => 6,
         Hook::Card => 7,
         Hook::Everything => 8,
         Hook::File(at) => PLACES + at.min(MOST_PLACES - 1),
         Hook::Embed(at) => PLACES + MOST_PLACES + at.min(MOST_PLACES - 1),
         Hook::Server(id) => PLACES + 2 * MOST_PLACES + 2 * original(id),
         Hook::Channel(id) => PLACES + 2 * MOST_PLACES + 2 * original(id) + 1,
      }
   }
}

impl TryFrom<u32> for Hook {
   type Error = ();

   fn try_from(tag: u32) -> Result<Self, ()> {
      let Some(place) = tag.checked_sub(PLACES) else {
         return Self::PLAIN.get(tag as usize).copied().ok_or(());
      };
      if place < MOST_PLACES {
         return Ok(Self::File(place));
      }
      if place < 2 * MOST_PLACES {
         return Ok(Self::Embed(place - MOST_PLACES));
      }
      let at = place - 2 * MOST_PLACES;
      let id = ORIGINALS
         .with_borrow(|known| known.get(at as usize / 2).copied())
         .ok_or(())?;
      Ok(if at % 2 == 0 {
         Self::Server(id)
      } else {
         Self::Channel(id)
      })
   }
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Preface {
   #[choice(value = ">", label = ">")]
   Quote,
   #[choice(value = "-#", label = "-#")]
   Subtext,
}

impl Preface {
   const fn mark(self) -> &'static str {
      match self {
         Self::Quote => ">",
         Self::Subtext => "-#",
      }
   }
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "resendOnFail",
      title = "Resend On Fail",
      description = "This will attempt to resend a forwarded message if the forward fails. Could cause unintentional pings or text spam. Bypasses NSFW restrictions.",
      default = true,
      tweak = NoForwardNsfwCheck
   )]
   resend_on_fail:       bool,
   #[setting(
      key = "forwardPreface",
      title = "Forward Preface",
      description = "What should the forwarded message be prefaced with",
      default = Preface::Quote
   )]
   forward_preface:      Preface,
   #[setting(
      key = "dontFollowForwards",
      title = "Don't Follow Forwards",
      description = "After forwarding a single message, don't jump to it. Hold shift to ignore \
                     this behavior.",
      default = false
   )]
   dont_follow_forwards: bool,
   #[setting(
      key = "selfForward",
      title = "Self Forward",
      description = "Show the current channel in the forward list popup.",
      default = false,
      tweak = ForwardToSelf
   )]
   #[expect(dead_code, reason = "the host holds the tweak itself")]
   self_forward:         bool,
}

/// The message a forward points at.
#[derive(Clone)]
struct Source {
   channel:     u64,
   message:     u64,
   /// The attachments picked for it, or all of them.
   attachments: Option<Vec<u64>>,
}

#[derive(Default)]
struct State {
   _interceptors: Vec<Interceptor>,
   /// Forwards on their way, by destination channel, oldest first.
   pending:       BTreeMap<u64, Vec<Source>>,
   /// Keeps the open channel after a forward while it is held.
   stay:          Option<Held>,
   _listeners:    Vec<Listener>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

/// Puts the settings page up, with the preface only while it does something.
fn define_page(options: &Options) {
   let mut specs = Options::specs().to_vec();
   if !options.resend_on_fail {
      specs.retain(|spec| spec.key != "forwardPreface");
   }
   define(&specs);
}

/// Stays in the open channel after the next forward, or lets Discord follow it.
fn set_stay(on: bool) {
   let held = STATE.with_borrow(|state| state.stay.is_some());
   if on == held {
      return;
   }
   let stay = if on {
      match take(Tweak::StayAfterForward.name()) {
         Ok(held) => Some(held),
         Err(err) => {
            write(
               Level::Warn,
               &format!("can't stay in the channel after a forward: {}", err.name()),
            );
            None
         },
      }
   } else {
      None
   };
   STATE.with_borrow_mut(|state| state.stay = stay);
}

fn route() -> Route {
   Route {
      method:   Some(Method::Post),
      endpoint: Endpoint::Named(Api::Messages.name().to_owned()),
   }
}

/// The first message `message` forwards itself, if it is a forward.
fn snapshot_of(message: &Value) -> Option<Value> {
   message
      .get("message_snapshots")
      .and_then(|snapshots| snapshots.items().into_iter().next())
      .and_then(|snapshot| snapshot.get("message"))
}

/// Message `source.message`, read from a page around it.
async fn fetch(source: &Source) -> Result<Value, String> {
   let response = get(format!(
      "/channels/{}/messages?around={}&limit=5",
      source.channel, source.message
   ))
   .await
   .map_err(|err| format!("{err:?}"))?;
   if !(200..300).contains(&response.status) {
      return Err(format!("HTTP {}", response.status));
   }
   Value::parse(&response.body)
      .and_then(|list| {
         list
            .items()
            .into_iter()
            .find(|message| {
               message.get("id").and_then(|id| id.unsigned()) == Some(source.message)
            })
      })
      .ok_or_else(|| "the message is gone".to_owned())
}

/// `text` cut into pieces Discord takes, at line ends where it can.
fn split(text: &str) -> Vec<String> {
   let mut out = Vec::new();
   let mut current = String::new();
   let mut count = 0;
   for line in text.split_inclusive('\n') {
      let length = line.chars().count();
      if count + length > MAX_CHARS && !current.is_empty() {
         out.push(std::mem::take(&mut current));
         count = 0;
      }
      if length > MAX_CHARS {
         for char in line.chars() {
            if count == MAX_CHARS {
               out.push(std::mem::take(&mut current));
               count = 0;
            }
            current.push(char);
            count += 1;
         }
      } else {
         current.push_str(line);
         count += length;
      }
   }
   if !current.trim().is_empty() {
      out.push(current);
   }
   out
}

/// The messages that stand in for the forward of `message` from `source`.
fn messages(message: &Value, source: &Source, preface: Preface) -> Vec<String> {
   let snapshot = snapshot_of(message);
   let content = snapshot.as_ref().unwrap_or(message);
   let line = format!("\n{} ", preface.mark());
   let text = content
      .get("content")
      .and_then(|text| text.text())
      .unwrap_or_default();
   let head = format!(
      "{} *Forwarded from <#{}>*{line}{}",
      preface.mark(),
      source.channel,
      text.trim().replace('\n', &line)
   );
   let links = content
      .get("attachments")
      .map(|list| {
         list
            .items()
            .iter()
            .filter(|attachment| {
               source.attachments.as_ref().is_none_or(|picked| {
                  attachment
                     .get("id")
                     .and_then(|id| id.unsigned())
                     .is_some_and(|id| picked.contains(&id))
               })
            })
            .filter_map(|attachment| attachment.get("url")?.text())
            .collect::<Vec<_>>()
      })
      .unwrap_or_default();
   let mut out = Vec::new();
   for (index, group) in links.chunks(LINKS_PER_MESSAGE).enumerate() {
      let mut text = if index == 0 {
         format!("{head}{line}Attachments:{line}")
      } else {
         format!("{} ", preface.mark())
      };
      text.push_str(&group.join(&line));
      out.extend(split(&text));
   }
   if links.is_empty() {
      out.extend(split(&head));
   }
   out
}

/// Sends `source` as text, and answers what Discord made of the last message.
async fn resend(destination: u64, source: &Source) -> Result<Response, String> {
   let message = fetch(source).await?;
   let preface = Options::load().forward_preface;
   let mut sent = None;
   for text in messages(&message, source, preface) {
      let response = send(Write {
         method: WriteMethod::Post,
         path:   format!("/channels/{destination}/messages"),
         body:   Some(format!(r#"{{"content":{}}}"#, text.to_json())),
      })
      .await
      .map_err(|err| format!("{err:?}"))?;
      if !(200..300).contains(&response.status) {
         return Err(
            Value::parse(&response.body)
               .and_then(|body| body.get("message")?.text())
               .unwrap_or_else(|| format!("HTTP {}", response.status)),
         );
      }
      sent = Some(response);
   }
   sent.ok_or_else(|| "there is no text to send".to_owned())
}

/// Hears of footers and forward dialogs, where the client can draw in them.
fn watch() -> Vec<Listener> {
   let area = Surface::Decorations.name();
   let parts = call(area, DecorationsOp::Supports.name(), "null")
      .map(DecorationParts::new)
      .unwrap_or_default();
   if !parts.has(DecorationPart::Boxes) {
      return Vec::new();
   }
   let on_box = |tag: Hook, name: &str| {
      listen(
         tag.into(),
         area,
         DecorationsKind::Box.name(),
         &format!(r#"{{"on":"{name}"}}"#),
      )
   };
   let dialog = if parts.has(DecorationPart::ForwardDialog) {
      listen(
         Hook::Dialog.into(),
         area,
         DecorationsKind::ForwardDialog.name(),
         "null",
      )
   } else {
      on_box(Hook::Preview, dialog::PREVIEW)
   };
   [on_box(Hook::Footers, "forward-footer"), dialog]
      .into_iter()
      .filter_map(|listener| {
         listener
            .inspect_err(|err| {
               write(Level::Warn, &format!("part of forwards stays as it is: {}", err.name()));
            })
            .ok()
      })
      .collect()
}

struct BetterForwards;

#[sunbird_sdk::plugin(
   settings: Options,
   grants: [discord_write, gateway, surfaces],
   description: "Message forward utilities including NSFW bypass and UI improvements.",
   version: "1.2.0",
   min_sunbird: "2027.01.02.0130",
   author: "thororen, sadan, nin0dev, VillainsRule, Davri",
   tags: Hook,
)]
impl Plugin for BetterForwards {
   async fn init() -> Result<(), String> {
      let options = Options::load();
      define_page(&options);
      set_stay(options.dont_follow_forwards);
      let interceptors = vec![
         intercept_requests(Hook::Request.into(), &route()),
         intercept_responses(Hook::Response.into(), &route()),
      ];
      let listeners = watch();
      STATE.with_borrow_mut(|state| {
         state._interceptors = interceptors;
         state._listeners = listeners;
      });
      Ok(())
   }

   async fn setting_changed(key: OptionsKey, options: Options) {
      match key {
         OptionsKey::ResendOnFail => define_page(&options),
         OptionsKey::DontFollowForwards => set_stay(options.dont_follow_forwards),
         OptionsKey::ForwardPreface | OptionsKey::SelfForward => {},
      }
   }

   fn discord_request(_tag: Hook, request: Request, body: &Body) -> RequestVerdict {
      let Some(destination) = request.channel else {
         return RequestVerdict::Keep;
      };
      let Some(reference) = body.json().and_then(|json| json.get("message_reference")) else {
         return RequestVerdict::Keep;
      };
      // Type 1 is a forward; replies leave it out or send 0.
      if reference.get("type").and_then(|kind| kind.integer()) != Some(1) {
         return RequestVerdict::Keep;
      }
      // Discord opens the channel only once the forward is through, so shift
      // counts as it goes out.
      set_stay(Options::load().dont_follow_forwards && !keys_held().is_some_and(|keys| keys.shift));
      let field = |key: &str| reference.get(key).and_then(|value| value.unsigned());
      if let Some(message) = field("message_id")
         && let Some(picks) = dialog::picks(message)
      {
         reference.set("forward_only", &picks.json());
         defer(Hook::Sent.into(), message);
      }
      let attachments = reference
         .get("forward_only")
         .and_then(|only| only.get("attachment_ids"))
         .map(|ids| ids.items().iter().filter_map(Value::unsigned).collect());
      if let (Some(channel), Some(message)) = (field("channel_id"), field("message_id")) {
         STATE.with_borrow_mut(|state| {
            state
               .pending
               .entry(destination)
               .or_default()
               .push(Source {
                  channel,
                  message,
                  attachments,
               });
         });
      }
      RequestVerdict::Keep
   }

   async fn surface_event(tag: Hook, _area: String, _kind: String, payload: String) {
      let Some(said) = Value::parse(&payload) else {
         return;
      };
      let ids = said
         .get("ids")
         .map(|ids| ids.items().iter().filter_map(Value::unsigned).collect::<Vec<_>>())
         .unwrap_or_default();
      match tag {
         Hook::Footers => {
            for id in ids {
               footer::show(id).await;
            }
         },
         Hook::Preview => {
            if let Some(id) = ids.first() {
               dialog::opened(*id, false).await;
            }
         },
         Hook::Dialog => {
            let picked = said.get("picked").and_then(|picked| picked.boolean()) == Some(true);
            match said.get("message").and_then(|id| id.unsigned()) {
               // Discord's own request then says what was picked.
               Some(id) if !picked => dialog::opened(id, true).await,
               _ => dialog::close(),
            }
         },
         _ => {},
      }
   }

   async fn ui_event(tag: Hook, event: Event, _place: Place) {
      match (tag, event) {
         (Hook::Everything, Event::Toggled(on)) => dialog::everything(on),
         (Hook::File(at), Event::Press) => dialog::file(at),
         (Hook::Embed(at), Event::Press) => dialog::embed(at),
         (Hook::Server(id), Event::Press) => footer::server_card(id).await,
         (Hook::Channel(id), Event::Press) => footer::jump(id),
         (Hook::Card, Event::Dismissed) => footer::close_card(),
         _ => {},
      }
   }

   async fn deferred(tag: Hook, id: u64) {
      if tag == Hook::Sent {
         dialog::sent(id).await;
      }
   }

   async fn discord_rewrite_response(
      _tag: Hook,
      request: Request,
      status: u16,
      body: &Body,
   ) -> Option<Response> {
      let destination = request.channel?;
      let ok = (200..300).contains(&status);
      // A sent forward names its source, so the comment sent with it never takes its place.
      let sent = ok
         .then(|| body.json())
         .flatten()
         .and_then(|json| json.get("message_reference"))
         .filter(|reference| reference.get("type").and_then(|kind| kind.integer()) == Some(1))
         .and_then(|reference| reference.get("message_id")?.unsigned());
      if ok && sent.is_none() {
         return None;
      }
      let source = STATE.with_borrow_mut(|state| {
         let queue = state.pending.get_mut(&destination)?;
         let at = match sent {
            Some(id) => queue.iter().position(|source| source.message == id)?,
            None => 0,
         };
         let source = (at < queue.len()).then(|| queue.remove(at));
         if queue.is_empty() {
            state.pending.remove(&destination);
         }
         source
      })?;
      if ok || !Options::load().resend_on_fail {
         return None;
      }
      match resend(destination, &source).await {
         // As the original, which takes the forward for sent and says nothing
         // of it having failed.
         Ok(sent) => Some(sent),
         Err(err) => {
            toast(&format!("Forward failed, and resending it did too ({err})"));
            None
         },
      }
   }
}
