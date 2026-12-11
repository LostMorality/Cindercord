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
   json::Value,
   ui::toast,
};
use sunbird_sdk::Api;

/// Discord's limit on a message's length, in characters.
const MAX_CHARS: usize = 2000;
/// Attachment links per resent message, as Equicord groups them.
const LINKS_PER_MESSAGE: usize = 5;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Request,
   Response,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Preface {
   #[choice(value = ">", label = "> (quote)")]
   Quote,
   #[choice(value = "-#", label = "-# (small text)")]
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
      title = "Resend on fail",
      description = "Resends a forward that Discord refused as text with links to its files, and skips the NSFW check (Desktop). Could cause pings or spam",
      default = true,
      tweak = NoForwardNsfwCheck
   )]
   resend_on_fail:       bool,
   #[setting(
      key = "forwardPreface",
      title = "Forward preface",
      description = "What each line of a resent forward starts with",
      default = Preface::Quote
   )]
   forward_preface:      Preface,
   #[setting(
      key = "dontFollowForwards",
      title = "Don't follow forwards",
      description = "Stays in the current channel after forwarding a message to one place (Desktop)",
      default = false,
      tweak = StayAfterForward
   )]
   #[expect(dead_code, reason = "the host holds the tweak itself")]
   dont_follow_forwards: bool,
}

/// The message a forward points at.
#[derive(Clone, Copy)]
struct Source {
   channel: u64,
   message: u64,
}

#[derive(Default)]
struct State {
   _interceptors: Vec<Interceptor>,
   /// Forwards on their way, by destination channel, oldest first.
   pending:       BTreeMap<u64, Vec<Source>>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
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
async fn fetch(source: Source) -> Result<Value, String> {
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

/// The messages that stand in for the forward of `message` from `source_channel`.
fn messages(message: &Value, source_channel: u64, preface: Preface) -> Vec<String> {
   let snapshot = snapshot_of(message);
   let content = snapshot.as_ref().unwrap_or(message);
   let line = format!("\n{} ", preface.mark());
   let text = content
      .get("content")
      .and_then(|text| text.text())
      .unwrap_or_default();
   let mut head = format!("{} *Forwarded from <#{source_channel}>*", preface.mark());
   if !text.trim().is_empty() {
      head.push_str(&line);
      head.push_str(&text.trim().replace('\n', &line));
   }
   let links = content
      .get("attachments")
      .map(|list| {
         list
            .items()
            .iter()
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

async fn resend(destination: u64, source: Source) -> Result<(), String> {
   let message = fetch(source).await?;
   let preface = Options::load().forward_preface;
   for text in messages(&message, source.channel, preface) {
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
   }
   Ok(())
}

struct BetterForwards;

#[sunbird_sdk::plugin(
   settings: Options,
   grants: [discord_write],
   description: "Resends forwards Discord refuses as quoted text, and can keep you in the channel after forwarding",
   version: "1.0.0",
   author: "Cindercord",
   tags: Hook,
)]
impl Plugin for BetterForwards {
   async fn init() -> Result<(), String> {
      let interceptors = vec![
         intercept_requests(Hook::Request.into(), &route()),
         intercept_responses(Hook::Response.into(), &route()),
      ];
      STATE.with_borrow_mut(|state| state._interceptors = interceptors);
      Ok(())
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
      let field = |key: &str| reference.get(key).and_then(|value| value.unsigned());
      if let (Some(channel), Some(message)) = (field("channel_id"), field("message_id")) {
         STATE.with_borrow_mut(|state| {
            state
               .pending
               .entry(destination)
               .or_default()
               .push(Source { channel, message });
         });
      }
      RequestVerdict::Keep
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
      match resend(destination, source).await {
         Ok(()) => toast("Forward failed, sent it as text instead"),
         Err(err) => toast(&format!("Forward failed, and resending it did too ({err})")),
      }
      None
   }
}
