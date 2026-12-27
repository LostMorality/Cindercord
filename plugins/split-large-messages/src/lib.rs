//! Port of Equicord's SplitLargeMessages by Reycko and justjxke.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/splitLargeMessages

mod chunks;
mod permissions;

use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::{
      HashMap,
      HashSet,
      VecDeque,
   },
};

use exports::sunbird::plugin::{
   discord_write_handler::RequestVerdict,
   messages_handler::Verdict,
};
use permissions::{
   Slowmode,
   slowmode,
};
use sunbird::plugin::{
   discord::{
      Interceptor,
      Method,
      Request,
      Route,
   },
   discord_write::{
      Write,
      WriteMethod,
      intercept_requests,
      send,
   },
   entities::Body,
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
   messages::{
      SendHook,
      hook_send,
      is_preview,
      sent_as,
   },
   stores::{
      self,
      sql,
   },
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::Place,
   ui::{
      copy,
      current_place,
      insert_composer,
      toast,
   },
};
use sunbird_sdk::{
   Api,
   ComposerKind,
   ComposerOp,
   Event,
   NoticesOp,
   Surface,
   ToastKind,
   toast_args,
};

const MESSAGE_LIMIT: usize = 2_000;
const NITRO_MESSAGE_LIMIT: usize = 4_000;
/// `premium_type` of full Nitro.
const NITRO: u64 = 2;
const SLOWMODE_BUFFER_MS: f64 = 250.0;
/// Discord's error for a message sent during slowmode.
const IN_SLOWMODE: u64 = 20_016;
const TRIES: u32 = 5;
/// The most seconds Discord can ask to wait before the rest is given back.
const LONGEST_WAIT: f64 = 60.0;
/// How often the cache is asked for an account just switched to.
const ACCOUNT_TRIES: u32 = 10;
const ACCOUNT_RETRY_MS: u32 = 500;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum SplitMode {
   #[choice(value = "newlines", label = "Newlines")]
   Newlines,
   #[choice(value = "spaces", label = "Spaces")]
   Spaces,
   #[choice(value = "characters", label = "Strict character limit")]
   Characters,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "marks:sendDelay",
      title = "",
      description = "0.5,1,1.5,2,2.5,3,3.5,4,4.5,5,5.5,6,6.5,7,7.5,8,8.5,9,9.5,10"
   )]
   _send_delay_marks:   (),
   #[setting(
      key = "sendDelay",
      title = "Send Delay",
      description = "Minimum delay between each chunk in seconds.",
      min = 0.5,
      max = 10.0,
      step = 0.5,
      default = 1.0
   )]
   send_delay:          f64,
   #[setting(
      key = "splitMode",
      title = "Split Mode",
      description = "Prefer this boundary when splitting a message.",
      default = SplitMode::Newlines
   )]
   split_mode:          SplitMode,
   #[setting(
      key = "splitInSlowmode",
      title = "Split In Slowmode",
      description = "Allow splitting in slowmode when its delay is within the configured maximum.",
      default = false
   )]
   split_in_slowmode:   bool,
   #[setting(
      key = "marks:slowmodeMax",
      title = "",
      description = "1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,\
                     29,30"
   )]
   _slowmode_max_marks: (),
   #[setting(
      key = "slowmodeMax",
      title = "Slowmode Max",
      description = "Maximum slowmode duration allowed when splitting messages.",
      min = 1.0,
      max = 30.0,
      step = 1.0,
      default = 5.0
   )]
   slowmode_max:        f64,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Send,
   Split,
   Key,
   Paste,
   Autocomplete,
   Upload,
   Account,
}

struct Job {
   /// The account it goes out as.
   user:    Option<u64>,
   channel: u64,
   text:    String,
   /// The text is still in the message box.
   in_box:  bool,
}

/// A split text on its way out.
struct Parts {
   user:    Option<u64>,
   channel: u64,
   chunks:  Vec<String>,
   delay:   u32,
}

#[derive(Default)]
struct State {
   jobs:       VecDeque<Job>,
   /// Channels parts are being sent to, with the texts that go after those.
   sending:    HashMap<u64, VecDeque<Parts>>,
   /// Channels whose message box is about to be emptied.
   leaving:    HashSet<u64>,
   /// Channels files were uploaded to since their last message.
   uploaded:   HashSet<u64>,
   /// What the open suggestions complete, like `@name`.
   completing: Option<String>,
   _send:      Option<SendHook>,
   _uploads:   Option<Interceptor>,
   _listeners: Vec<Listener>,
   _account:   Vec<Subscription>,
}

struct Draft {
   channel: u64,
   text:    String,
   /// The text up to the caret.
   before:  String,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
   static LIMIT: Cell<usize> = const { Cell::new(MESSAGE_LIMIT) };
}

/// The most the account in front can send, as Discord's cache has it.
async fn cached_limit() -> Option<usize> {
   let rows = sql(
      "SELECT CAST(v AS TEXT) FROM meta WHERE k = 'me'".to_owned(),
      Vec::new(),
   )
   .await
   .ok()?;
   let stores::Cell::Text(row) = rows.rows.first()?.first()? else {
      return None;
   };
   let me = Value::parse(row)?;
   if me.get("id")?.unsigned() != current_user() {
      return None;
   }
   Some(limit_of(&me))
}

fn limit_of(user: &Value) -> usize {
   let premium = user.get("premium_type").and_then(|kind| kind.unsigned());
   if premium == Some(NITRO) {
      NITRO_MESSAGE_LIMIT
   } else {
      MESSAGE_LIMIT
   }
}

fn draft() -> Option<Draft> {
   let answer = call(Surface::Composer.name(), ComposerOp::GetDraft.name(), "{}").ok()?;
   let draft = Value::parse(&answer)?;
   let text = draft.get("text")?.text()?;
   let caret = draft
      .get("selection")
      .and_then(|selection| selection.items().get(1)?.unsigned())
      .and_then(|caret| usize::try_from(caret).ok())
      .unwrap_or(usize::MAX);
   let mut units = 0;
   let before = text
      .chars()
      .take_while(|letter| {
         units += letter.len_utf16();
         units <= caret
      })
      .collect();
   Some(Draft {
      channel: draft.get("channel")?.unsigned()?,
      text,
      before,
   })
}

/// Takes an Enter that would send too long a text over from Discord, which
/// only offers Nitro for one.
fn enter(payload: &Value) -> bool {
   let held = |key: &str| payload.get(key).and_then(|held| held.boolean()) == Some(true);
   if ["ctrl", "shift", "alt", "meta"].into_iter().any(held) {
      return false;
   }
   let Some(draft) = draft() else {
      return false;
   };
   STATE.with_borrow_mut(|state| {
      if state.leaving.contains(&draft.channel) {
         return true;
      }
      if state
         .completing
         .as_ref()
         .is_some_and(|completing| draft.before.ends_with(completing.as_str()))
         || draft.text.trim().is_empty()
         || chunks::length(&draft.text) <= LIMIT.get()
      {
         return false;
      }
      state.leaving.insert(draft.channel);
      state.jobs.push_back(Job {
         user:    current_user(),
         channel: draft.channel,
         text:    draft.text,
         in_box:  true,
      });
      defer(Hook::Split.into(), 0);
      true
   })
}

/// Pastes a long text as text, which Discord turns into a file.
fn paste(payload: &Value) -> Option<String> {
   let text = payload.get("text")?.text()?.replace("\r\n", "\n");
   (chunks::length(&text) > LIMIT.get()).then(|| format!(r#"{{"text":{}}}"#, text.to_json()))
}

fn can_split(slowmode: Slowmode, options: &Options) -> bool {
   #[expect(clippy::cast_precision_loss, reason = "slowmode is six hours at most")]
   let within = slowmode.seconds as f64 <= options.slowmode_max;
   slowmode.seconds == 0 || slowmode.bypassed || options.split_in_slowmode && within
}

#[expect(
   clippy::cast_possible_truncation,
   clippy::cast_precision_loss,
   clippy::cast_sign_loss,
   reason = "a few seconds"
)]
fn send_delay(slowmode: Slowmode, options: &Options) -> u32 {
   let configured = options.send_delay * 1000.0;
   let delay = if slowmode.bypassed {
      configured
   } else {
      configured.max(slowmode.seconds as f64 * 1000.0 + SLOWMODE_BUFFER_MS)
   };
   delay as u32
}

/// Sends `text`, waiting as long as Discord asks to when it is too soon.
async fn send_chunk(user: Option<u64>, channel: u64, text: &str) -> Result<(), String> {
   for _ in 0..TRIES {
      // A request goes out as whichever account is in front.
      if current_user() != user {
         return Err("the account was switched".to_owned());
      }
      let response = send(Write {
         method: WriteMethod::Post,
         path:   format!("/channels/{channel}/messages"),
         body:   Some(format!(r#"{{"content":{}}}"#, text.to_owned().to_json())),
      })
      .await
      .map_err(|err| format!("{err:?}"))?;
      if (200..300).contains(&response.status) {
         return Ok(());
      }
      let body = Value::parse(&response.body);
      let field = |key: &str| body.as_ref()?.get(key)?.number();
      let in_slowmode =
         body.as_ref().and_then(|body| body.get("code")?.unsigned()) == Some(IN_SLOWMODE);
      let wait = field("retry_after")
         .filter(|&wait| response.status == 429 && !in_slowmode && wait <= LONGEST_WAIT);
      let Some(wait) = wait else {
         return Err(format!("HTTP {}", response.status));
      };
      #[expect(
         clippy::cast_possible_truncation,
         clippy::cast_sign_loss,
         reason = "a minute at most"
      )]
      sleep((wait.max(0.0) * 1000.0) as u32 + 1).await;
   }
   Err("rate limited".to_owned())
}

async fn send_chunks(parts: &Parts) -> usize {
   for (sent, chunk) in parts.chunks.iter().enumerate() {
      if sent > 0 {
         sleep(parts.delay).await;
      }
      if let Err(err) = send_chunk(parts.user, parts.channel, chunk).await {
         write(
            Level::Error,
            &format!(
               "Failed after sending {sent}/{} message parts: {err}",
               parts.chunks.len()
            ),
         );
         return sent;
      }
   }
   parts.chunks.len()
}

/// Sends `parts` once those of earlier texts in its channel are out.
async fn deliver(parts: Parts) {
   let channel = parts.channel;
   let first = STATE.with_borrow_mut(|state| {
      if let Some(waiting) = state.sending.get_mut(&channel) {
         waiting.push_back(parts);
         return None;
      }
      state.sending.insert(channel, VecDeque::new());
      Some(parts)
   });
   let Some(mut parts) = first else {
      return;
   };
   loop {
      let (sent, all) = (send_chunks(&parts).await, parts.chunks.len());
      if sent != all {
         restore(parts.user, channel, &parts.chunks[sent..].concat());
         notify(
            &format!("Only {sent}/{all} message parts were sent."),
            ToastKind::Critical,
         );
      }
      let next = STATE.with_borrow_mut(|state| {
         let next = state.sending.get_mut(&channel)?.pop_front();
         if next.is_none() {
            state.sending.remove(&channel);
         }
         next
      });
      let Some(next) = next else {
         return;
      };
      parts = next;
      sleep(parts.delay).await;
   }
}

fn notify(text: &str, kind: ToastKind) {
   if call(
      Surface::Notices.name(),
      NoticesOp::Toast.name(),
      &toast_args(text, kind),
   )
   .is_err()
   {
      toast(text);
   }
}

/// Gives `text` back to the account `user` in the message box it was typed
/// in, or on the clipboard when another one is on screen.
fn restore(user: Option<u64>, channel: u64, text: &str) {
   if current_user() == user
      && current_place().channel == Some(channel)
      && insert_composer(text).is_ok()
   {
      return;
   }
   copy(text);
   notify(
      "Unsent message parts copied to clipboard.",
      ToastKind::Success,
   );
}

/// Takes the text of `job` out of the message box, `None` when it has to stay
/// there. The other plugins' send hooks have not seen it, as Discord never did.
async fn take(job: &Job) -> Option<String> {
   let place = Place {
      channel: Some(job.channel),
      guild:   None,
   };
   let Some(text) = sent_as(place, job.text.clone()).await else {
      write(
         Level::Warn,
         "another plugin kept the message from going out",
      );
      return None;
   };
   // Emptying a box that changed since would lose what is in it now.
   draft().filter(|draft| {
      current_user() == job.user && draft.channel == job.channel && draft.text == job.text
   })?;
   call(
      Surface::Composer.name(),
      ComposerOp::SetDraft.name(),
      r#"{"text":""}"#,
   )
   .inspect_err(|err| write(Level::Warn, &format!("the text stays: {}", err.name())))
   .ok()?;
   Some(text)
}

async fn split(job: Job) {
   let options = Options::load();
   let slowmode = slowmode(job.channel).await;
   let allowed = can_split(slowmode, &options);
   let taken = if allowed && job.in_box {
      take(&job).await
   } else {
      Some(job.text.clone())
   };
   if job.in_box {
      STATE.with_borrow_mut(|state| state.leaving.remove(&job.channel));
   }
   if !allowed {
      notify(
         "Cannot split this message because of the channel's slowmode.",
         ToastKind::Critical,
      );
      if !job.in_box {
         restore(job.user, job.channel, &job.text);
      }
      return;
   }
   let Some(text) = taken else {
      return;
   };
   deliver(Parts {
      user:    job.user,
      channel: job.channel,
      chunks:  chunks::split(&text, LIMIT.get(), options.split_mode),
      delay:   send_delay(slowmode, &options),
   })
   .await;
}

struct SplitLargeMessages;

#[sunbird_sdk::plugin(
   platform: "desktop",
   tags: Hook,
   settings: Options,
   grants: [messages, surfaces, gateway, discord_write],
   description: "Splits oversized messages into Discord-sized chunks before sending.",
   version: "1.0.1",
   min_sunbird: "2026.12.24.1700",
   author: "Reycko, justjxke",
)]
impl Plugin for SplitLargeMessages {
   async fn init() -> Result<(), String> {
      let mut listeners = Vec::new();
      for (hook, kind) in [
         (Hook::Key, ComposerKind::Key),
         (Hook::Paste, ComposerKind::Paste),
         (Hook::Autocomplete, ComposerKind::Autocomplete),
      ] {
         match listen(hook.into(), Surface::Composer.name(), kind.name(), "null") {
            Ok(listener) => listeners.push(listener),
            Err(err) => {
               write(
                  Level::Warn,
                  &format!("the message box's {}: {}", kind.name(), err.name()),
               );
            },
         }
      }
      let account = [Event::Ready, Event::UserUpdate]
         .into_iter()
         .filter_map(|event| {
            subscribe(Hook::Account.into(), event.name(), Filter {
               channel: None,
               guild:   None,
               author:  None,
            })
            .ok()
         })
         .collect();
      STATE.set(State {
         _send: Some(hook_send(Hook::Send.into())),
         _uploads: Some(intercept_requests(Hook::Upload.into(), &Route {
            method:   Some(Method::Post),
            endpoint: Api::Attachments.into(),
         })),
         _listeners: listeners,
         _account: account,
         ..State::default()
      });
      if let Some(limit) = cached_limit().await {
         LIMIT.set(limit);
      }
      Ok(())
   }

   async fn account_switched(user: u64) {
      LIMIT.set(MESSAGE_LIMIT);
      for _ in 0..ACCOUNT_TRIES {
         let limit = cached_limit().await;
         if current_user() != Some(user) {
            return;
         }
         if let Some(limit) = limit {
            LIMIT.set(limit);
            return;
         }
         sleep(ACCOUNT_RETRY_MS).await;
      }
   }

   async fn gateway_event(_tag: Hook, payload: &Payload) {
      let json = payload.json();
      let user = json.get("user").unwrap_or(json);
      if user.get("id").and_then(|id| id.unsigned()) == current_user()
         && user.get("premium_type").is_some()
      {
         LIMIT.set(limit_of(&user));
      }
   }

   /// Texts another plugin made too long, and those of a client whose keys
   /// can't be read.
   fn send(_tag: Hook, text: String, place: Place) -> Verdict {
      let Some(channel) = place.channel.filter(|_| !is_preview()) else {
         return Verdict::Keep;
      };
      STATE.with_borrow_mut(|state| {
         // One with files can't be left out, as they would be lost with it.
         if state.uploaded.remove(&channel) || chunks::length(&text) <= LIMIT.get() {
            return Verdict::Keep;
         }
         state.jobs.push_back(Job {
            user: current_user(),
            channel,
            text,
            in_box: false,
         });
         defer(Hook::Split.into(), 0);
         Verdict::Drop
      })
   }

   fn discord_request(_tag: Hook, request: Request, _body: &Body) -> RequestVerdict {
      if let Some(channel) = request.channel {
         STATE.with_borrow_mut(|state| state.uploaded.insert(channel));
      }
      RequestVerdict::Keep
   }

   async fn deferred(_tag: Hook, _id: u64) {
      if let Some(job) = STATE.with_borrow_mut(|state| state.jobs.pop_front()) {
         split(job).await;
      }
   }

   fn surface_filter(tag: Hook, _area: String, _kind: String, payload: String) -> Option<String> {
      let payload = Value::parse(&payload)?;
      match tag {
         Hook::Key => {
            let key = payload.get("key")?.text()?;
            if key == "escape" {
               STATE.with_borrow_mut(|state| state.completing = None);
            }
            (key == "enter" && enter(&payload)).then(|| r#"{"handled":true}"#.to_owned())
         },
         Hook::Paste => paste(&payload),
         Hook::Autocomplete => {
            let found = payload
               .get("items")
               .is_some_and(|items| !items.items().is_empty());
            let completing = if found {
               Some(format!(
                  "{}{}",
                  payload.get("prefix")?.text()?,
                  payload.get("query")?.text()?
               ))
            } else {
               None
            };
            STATE.with_borrow_mut(|state| state.completing = completing);
            None
         },
         _ => None,
      }
   }
}
