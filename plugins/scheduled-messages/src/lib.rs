//! Port of Equicord's ScheduledMessages by mmeta and prism.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/scheduledMessages

mod dialogs;
mod places;
mod time;

use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::BTreeMap,
};

use dialogs::{
   CALENDAR,
   List,
   When,
};
use exports::sunbird::plugin::{
   messages_handler::Verdict,
   ui_handler::Event,
};
use sunbird::plugin::{
   discord::RequestError,
   discord_write::{
      Write,
      WriteMethod,
      send as ask_discord,
   },
   host::{
      current_user,
      defer,
      now,
      sleep,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   messages::{
      LocalMessage,
      SendHook,
      hook_send,
      is_preview,
      show_local_as_self,
   },
   storage,
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::{
      Icon,
      Place,
   },
   ui::{
      Button,
      ButtonStyle,
      Component,
      Mounted,
      Node,
      UiError,
      current_place,
      mount,
      toast,
   },
};
use sunbird_sdk::{
   ComposerKind,
   ComposerOp,
   NoticesOp,
   Slot,
   Surface,
   ToastKind,
   WindowKind,
   toast_args,
};

const QUEUE: &str = "ScheduledMessages_queue";
const MINUTE_MS: u64 = 60_000;
/// The seconds to wait when Discord limits a message without saying how long.
const LIMITED_S: f64 = 5.0;
/// The start of Discord's ids, in milliseconds since the epoch.
const EPOCH_MS: u64 = 1_420_070_400_000;
/// The green Discord marks someone online with.
const POSITIVE: u32 = 0xFF23_A55A;

const BUTTON: u32 = 1;
const CONTEXT: u32 = 2;
const SEND: u32 = 3;
const WHEN: u32 = 4;
const LIST: u32 = 5;
const CANCEL: u32 = 6;
const SCHEDULE: u32 = 7;
const DELAY: u32 = 8;
const SPECIFIC: u32 = 9;
const FIELD: u32 = 10;
const CLEAR: u32 = 11;
const ASK: u32 = 12;
const CHECK: u32 = 13;
const CLOSE: u32 = 14;
const MOVED: u32 = 15;
const SETTLED: u32 = 16;
const PUT_BACK: u32 = 17;
/// How long a chat that opens gets to show its messages.
const SETTLE_MS: u32 = 700;
/// The first listed message's Delete button, the others after it.
const DELETE: u32 = 1_000;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "marks:maxMessagesPerMinute",
      title = "",
      description = "1,2,3,4,5"
   )]
   _most_marks: (),
   #[setting(
      key = "maxMessagesPerMinute",
      title = "Max Messages Per Minute",
      description = "Max scheduled messages per channel that can fire in the same minute.",
      min = 1.0,
      max = 5.0,
      step = 1.0,
      default = 3.0
   )]
   most:        f64,
   #[setting(
      key = "marks:checkIntervalSeconds",
      title = "",
      description = "5,10,15,30,60"
   )]
   _wait_marks: (),
   #[setting(
      key = "checkIntervalSeconds",
      title = "Check Interval Seconds",
      description = "How often to check for messages to send (seconds).",
      min = 5.0,
      max = 60.0,
      step = 5.0,
      default = 10.0
   )]
   wait:        f64,
   #[setting(
      key = "showNotifications",
      title = "Show Notifications",
      description = "Show toast notifications when messages are sent.",
      default = true
   )]
   notify:      bool,
   #[setting(
      key = "showPhantomMessages",
      title = "Show Phantom Messages",
      description = "Show scheduled messages as phantom messages in chat.",
      default = true
   )]
   phantoms:    bool,
}

#[expect(
   clippy::cast_possible_truncation,
   clippy::cast_sign_loss,
   reason = "clamped to a slider's few steps first"
)]
fn whole(value: f64, least: f64, most: f64) -> u32 {
   value.round().clamp(least, most) as u32
}

/// A message that waits, for the account that scheduled it.
#[derive(Clone, sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
struct Queued {
   id:      String,
   account: String,
   #[json(rename = "channelId")]
   channel: String,
   content: String,
   #[json(rename = "scheduledTime")]
   at:      u64,
   #[json(rename = "createdAt")]
   created: u64,
   /// Set before it goes out. One that keeps it may have reached Discord, so
   /// it stays listed and is never sent again.
   #[json(default)]
   sending: bool,
}

impl Queued {
   fn channel(&self) -> u64 {
      self.channel.parse().unwrap_or_default()
   }

   fn mine(&self) -> bool {
      current_user().is_some_and(|me| self.account == me.to_string())
   }

   /// Whether Discord has yet to answer for it.
   fn flying(&self) -> bool {
      FLYING.with_borrow(|flying| flying.as_ref() == Some(&self.id))
   }

   /// Whether Discord asked to wait before it takes another message there.
   fn held(&self) -> bool {
      HELD.with_borrow_mut(|held| {
         held.retain(|_, until| *until > now());
         held.contains_key(&(self.account.clone(), None))
            || held.contains_key(&(self.account.clone(), Some(self.channel.clone())))
      })
   }
}

#[derive(sunbird_sdk::ToJson)]
struct Message {
   content: String,
   nonce:   String,
}

enum Sent {
   Done,
   /// Discord took no message and never will.
   Refused,
   /// Discord took no message for being asked too often, and takes none
   /// before `until`, in any chat when `global`.
   Limited {
      until:  u64,
      global: bool,
   },
   /// Discord isn't signed in yet, so nothing went out.
   NotYet,
   /// No clear answer came, so it may have gone out.
   Unknown,
}

/// A message that was held back to be scheduled.
struct Asked {
   account: Option<u64>,
   place:   Place,
   text:    String,
}

struct ChatButton {
   node:     Node,
   _mounted: Mounted,
}

thread_local! {
   static ON: Cell<bool> = const { Cell::new(false) };
   static CHAT_BUTTON: RefCell<Option<ChatButton>> = const { RefCell::new(None) };
   static HOOK: RefCell<Option<SendHook>> = const { RefCell::new(None) };
   static LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
   static WAITING: RefCell<Vec<Queued>> = const { RefCell::new(Vec::new()) };
   /// The messages shown in chat for what waits, by its id.
   static PHANTOMS: RefCell<BTreeMap<String, LocalMessage>> = const { RefCell::new(BTreeMap::new()) };
   /// The message that was held back, until its dialog opens.
   static ASKED: RefCell<Option<Asked>> = const { RefCell::new(None) };
   static WHEN_OPEN: RefCell<Option<When>> = const { RefCell::new(None) };
   static LIST_OPEN: RefCell<Option<List>> = const { RefCell::new(None) };
   /// Counts the schedulers started, so that only the last goes on.
   static RUN: Cell<u32> = const { Cell::new(0) };
   static SENDING: Cell<bool> = const { Cell::new(false) };
   /// The id of the message Discord has yet to answer for.
   static FLYING: RefCell<Option<String>> = const { RefCell::new(None) };
   /// Until when Discord takes no message, by account and channel, with no
   /// channel for all of an account's.
   static HELD: RefCell<BTreeMap<(String, Option<String>), u64>> = const { RefCell::new(BTreeMap::new()) };
}

fn show_toast(text: &str, kind: ToastKind) {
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

fn log(what: &str, result: Result<(), UiError>) {
   if let Err(err) = result {
      write(Level::Warn, &format!("{what}: {}", err.name()));
   }
}

fn save(queue: &[Queued]) -> bool {
   let queue = queue.iter().map(ToJson::to_json).collect::<Vec<_>>();
   let saved = storage::set(QUEUE, &format!("[{}]", queue.join(",")));
   if let Err(err) = saved {
      write(
         Level::Warn,
         &format!("the queue was not saved: {}", err.name()),
      );
   }
   saved.is_ok()
}

/// Changes the queue, or leaves it as it was when it can't be saved.
fn change(edit: impl FnOnce(&mut Vec<Queued>)) -> bool {
   let before = WAITING.with_borrow(Clone::clone);
   let mut after = before.clone();
   edit(&mut after);
   if save(&after) {
      WAITING.set(after);
      return true;
   }
   // The store can hold on to what it failed to write and write it later.
   save(&before);
   false
}

/// Changes the queue by what Discord answered, which holds even when it can't
/// be saved: the message is then still saved as sending.
fn settle(edit: impl FnOnce(&mut Vec<Queued>)) {
   WAITING.with_borrow_mut(edit);
   WAITING.with_borrow(|waiting| save(waiting));
}

/// Marks message `id` in `queue` as going out or not.
fn mark(queue: &mut [Queued], id: &str, sending: bool) {
   if let Some(queued) = queue.iter_mut().find(|queued| queued.id == id) {
      queued.sending = sending;
   }
}

fn load() -> Vec<Queued> {
   storage::get(QUEUE)
      .and_then(|saved| Value::parse(&saved))
      .map(|saved| {
         saved
            .items()
            .into_iter()
            .filter_map(Queued::from_json)
            .collect()
      })
      .unwrap_or_default()
}

/// Shows `queued` in its chat, on this device only. One in another chat shows
/// once that opens, as Discord has none of its messages before.
fn show_phantom(queued: &Queued) {
   let place = current_place();
   if place.channel != Some(queued.channel())
      || !Options::load().phantoms
      || !queued.mine()
      || queued.flying()
   {
      return;
   }
   let text = format!(
      "{}\n-# Scheduled for {}{}",
      queued.content,
      time::stamp(queued.at),
      time::left(queued.at, now()),
   );
   if let Some(message) = show_local_as_self(place, &text) {
      PHANTOMS.with_borrow_mut(|phantoms| phantoms.insert(queued.id.clone(), message));
   }
}

/// Shows what waits in the open chat again, with the time left now.
fn show_phantoms() {
   let here = current_place().channel;
   let waiting = WAITING.with_borrow(Clone::clone);
   for queued in waiting
      .iter()
      .filter(|queued| Some(queued.channel()) == here)
   {
      drop(PHANTOMS.with_borrow_mut(|phantoms| phantoms.remove(&queued.id)));
      show_phantom(queued);
   }
}

/// What the message box holds and the channel it is in.
fn in_box() -> Option<(u64, String)> {
   let draft = call(Surface::Composer.name(), ComposerOp::GetDraft.name(), "{}").ok()?;
   let draft = Value::parse(&draft)?;
   Some((
      draft.get("channel")?.unsigned()?,
      draft.get("text")?.text()?,
   ))
}

fn set_box(text: &str) {
   if let Err(err) = call(
      Surface::Composer.name(),
      ComposerOp::SetDraft.name(),
      &format!(r#"{{"text":{}}}"#, text.to_json()),
   ) {
      write(Level::Warn, &format!("the message box: {}", err.name()));
   }
}

/// Puts `text` back in the message box, which Discord emptied to send it.
fn put_back(channel: u64, text: &str) {
   if !text.is_empty() && in_box().is_some_and(|(place, held)| place == channel && held.is_empty())
   {
      set_box(text);
   }
}

fn hide_phantom(id: &str) {
   drop(PHANTOMS.with_borrow_mut(|phantoms| phantoms.remove(id)));
}

/// Takes this account's messages that `gone` tells out of the queue and their
/// chats, then says `done`, or `failed` when they stay. One that is going out
/// can't be taken back.
fn remove(gone: impl Fn(&Queued) -> bool, done: &str, failed: &str) {
   let ids = WAITING.with_borrow(|waiting| {
      waiting
         .iter()
         .filter(|queued| queued.mine() && !queued.flying() && gone(queued))
         .map(|queued| queued.id.clone())
         .collect::<Vec<_>>()
   });
   if ids.is_empty() {
      return;
   }
   if !change(|waiting| waiting.retain(|queued| !ids.contains(&queued.id))) {
      show_toast(failed, ToastKind::Critical);
      return;
   }
   for id in &ids {
      hide_phantom(id);
   }
   show_toast(done, ToastKind::Success);
}

/// Queues a message, else says why it can't be.
fn add(channel: u64, content: &str, at: u64) -> Result<(), String> {
   let account = current_user()
      .ok_or("Failed to schedule message")?
      .to_string();
   let most = whole(Options::load().most, 1.0, 5.0);
   let channel = channel.to_string();
   let same = WAITING.with_borrow(|waiting| {
      waiting
         .iter()
         .filter(|queued| queued.channel == channel && queued.at / MINUTE_MS == at / MINUTE_MS)
         .count()
   });
   if same >= most as usize {
      return Err(format!(
         "Maximum of {most} messages per channel per minute reached"
      ));
   }
   let created = now();
   // Only another scheduled in the same millisecond has the same start.
   let id = WAITING
      .with_borrow(|waiting| {
         (0..)
            .map(|number| format!("{created}-{number}"))
            .find(|id| waiting.iter().all(|queued| queued.id != *id))
      })
      .ok_or("Failed to schedule message")?;
   let queued = Queued {
      id,
      account,
      channel,
      content: content.to_owned(),
      at,
      created,
      sending: false,
   };
   let saved = change(|waiting| {
      waiting.push(queued.clone());
      waiting.sort_by_key(|queued| queued.at);
   });
   if !saved {
      return Err("Failed to schedule message".to_owned());
   }
   show_phantom(&queued);
   Ok(())
}

/// How long the `body` of a 429 asks to wait.
fn limited(body: &str) -> Sent {
   let body = Value::parse(body);
   let seconds = body
      .as_ref()
      .and_then(|body| body.get("retry_after")?.number())
      .unwrap_or(LIMITED_S);
   Sent::Limited {
      until:  now().saturating_add(wait_ms(seconds)),
      global: body.and_then(|body| body.get("global")?.boolean()) == Some(true),
   }
}

#[expect(
   clippy::cast_possible_truncation,
   clippy::cast_sign_loss,
   reason = "never negative, and a cast stops at the most"
)]
fn wait_ms(seconds: f64) -> u64 {
   (seconds.max(0.0) * 1000.0).ceil() as u64
}

async fn post(queued: &Queued) -> Sent {
   let message = Message {
      content: queued.content.clone(),
      nonce:   (now().saturating_sub(EPOCH_MS) << 22).to_string(),
   };
   let answer = ask_discord(Write {
      method: WriteMethod::Post,
      path:   format!("/channels/{}/messages", queued.channel()),
      body:   Some(message.to_json()),
   })
   .await;
   match answer {
      Ok(answer) if (200..300).contains(&answer.status) => Sent::Done,
      Ok(answer) => {
         write(
            Level::Warn,
            &format!("Discord answered HTTP {}", answer.status),
         );
         match answer.status {
            429 => limited(&answer.body),
            // A request that timed out may have been taken all the same.
            408 => Sent::Unknown,
            400..500 => Sent::Refused,
            _ => Sent::Unknown,
         }
      },
      Err(RequestError::NoSessionYet) => Sent::NotYet,
      Err(err) => {
         write(Level::Warn, &format!("asking Discord: {}", err.name()));
         match err {
            RequestError::BadPath => Sent::Refused,
            _ => Sent::Unknown,
         }
      },
   }
}

/// Sends what is due. What another account scheduled waits for it.
async fn check() {
   if SENDING.replace(true) {
      return;
   }
   let due = WAITING.with_borrow(|waiting| {
      waiting
         .iter()
         .filter(|queued| !queued.sending && queued.at <= now())
         .cloned()
         .collect::<Vec<_>>()
   });
   for queued in due {
      let name = places::info(queued.channel()).await.name;
      // It can be deleted, or the account changed, while another goes out.
      let waits = WAITING.with_borrow(|waiting| waiting.iter().any(|other| other.id == queued.id));
      if !waits || !queued.mine() || queued.held() {
         continue;
      }
      // Saved first, so that no restart sends it twice.
      if !change(|waiting| mark(waiting, &queued.id, true)) {
         break;
      }
      FLYING.set(Some(queued.id.clone()));
      hide_phantom(&queued.id);
      let sent = post(&queued).await;
      drop(FLYING.take());
      match sent {
         Sent::Done | Sent::Refused => {
            settle(|waiting| waiting.retain(|other| other.id != queued.id));
         },
         Sent::Limited { .. } | Sent::NotYet => {
            settle(|waiting| mark(waiting, &queued.id, false));
            show_phantom(&queued);
         },
         Sent::Unknown => show_phantom(&queued),
      }
      let (text, kind) = match sent {
         Sent::Done => {
            (
               format!("Scheduled message sent to {name}"),
               ToastKind::Success,
            )
         },
         Sent::Refused | Sent::Unknown => {
            (
               "Failed to send scheduled message".to_owned(),
               ToastKind::Critical,
            )
         },
         Sent::Limited { until, global } => {
            let channel = (!global).then_some(queued.channel);
            HELD.with_borrow_mut(|held| held.insert((queued.account, channel), until));
            continue;
         },
         Sent::NotYet => break,
      };
      if Options::load().notify {
         show_toast(&text, kind);
      }
   }
   SENDING.set(false);
}

fn start() {
   let run = RUN.get() + 1;
   RUN.set(run);
   defer(CHECK, u64::from(run));
}

fn component() -> Component {
   let on = ON.get();
   Component::Button(Button {
      label:    if on {
         "Schedule Mode ON (click to disable, right-click for list)"
      } else {
         "Schedule Mode OFF (click to enable, right-click for list)"
      }
      .to_owned(),
      icon:     Some(Icon::Svg(CALENDAR.to_owned())),
      style:    ButtonStyle::Icon,
      active:   on,
      disabled: false,
   })
}

fn chat_button() -> Result<ChatButton, UiError> {
   let node = Node::create(BUTTON, &component())?;
   let _ = node.set_active_color(Some(POSITIVE));
   Ok(ChatButton {
      _mounted: mount(Slot::ComposerActions.name(), &node)?,
      node,
   })
}

fn turn(on: bool) {
   ON.set(on);
   CHAT_BUTTON.with_borrow(|button| {
      if let Some(button) = button {
         log("the button", button.node.update(&component()));
      }
   });
}

/// What the message being sent carries besides its text.
enum Carries {
   Files(u64),
   /// A voice message, a forward or a poll, which the message box doesn't
   /// send.
   Other,
   /// The client didn't say.
   Unknown,
}

fn carries() -> Carries {
   let unknown = |why: &str| {
      write(
         Level::Warn,
         &format!("what the message carries is not known: {why}"),
      );
      Carries::Unknown
   };
   let sending = match call(Surface::Composer.name(), ComposerOp::Sending.name(), "{}") {
      Ok(sending) => sending,
      Err(err) => return unknown(err.name()),
   };
   // A plugin's own message, which is text alone.
   if sending == "null" {
      return Carries::Files(0);
   }
   let Some(sending) = Value::parse(&sending) else {
      return unknown("the answer is not JSON");
   };
   let is = |key: &str| sending.get(key).and_then(|on| on.boolean()) == Some(true);
   if is("voice") || is("forward") || is("poll") {
      return Carries::Other;
   }
   sending
      .get("files")
      .and_then(|files| files.unsigned())
      .map_or_else(|| unknown("no count of files"), Carries::Files)
}

async fn listed() -> Vec<(Queued, places::Info)> {
   let mut items = Vec::new();
   for queued in WAITING.with_borrow(Clone::clone) {
      if queued.mine() && !queued.flying() {
         let info = places::info(queued.channel()).await;
         items.push((queued, info));
      }
   }
   items
}

async fn open_list() {
   let items = listed().await;
   drop(LIST_OPEN.take());
   match List::open(&items) {
      Ok(list) => LIST_OPEN.set(Some(list)),
      Err(err) => write(Level::Warn, &format!("no list: {}", err.name())),
   }
}

/// Draws the open list again.
async fn relist() {
   let items = listed().await;
   LIST_OPEN.with_borrow_mut(|list| {
      if let Some(list) = list {
         log("the list", list.show(&items));
      }
   });
}

fn schedule() {
   if WHEN_OPEN.with_borrow(|when| {
      when
         .as_ref()
         .is_some_and(|when| when.account != current_user())
   }) {
      drop(WHEN_OPEN.take());
      return;
   }
   let added = WHEN_OPEN.with_borrow_mut(|when| {
      let when = when.as_mut()?;
      let added = when
         .at()
         .map_err(str::to_owned)
         .and_then(|at| add(when.channel, &when.text, at));
      if let Err(error) = added {
         log("the dialog", when.fail(error));
         return None;
      }
      Some(())
   });
   if added.is_none() {
      return;
   }
   if let Some(when) = WHEN_OPEN.take()
      && !when.text.is_empty()
      && in_box().is_some_and(|(place, held)| place == when.channel && held == when.text)
   {
      set_box("");
   }
   show_toast("Message scheduled!", ToastKind::Success);
}

fn with_when(change: impl FnOnce(&mut When) -> Result<(), UiError>) {
   WHEN_OPEN.with_borrow_mut(|when| {
      if let Some(when) = when {
         log("the dialog", change(when));
      }
   });
}

struct ScheduledMessages;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [gateway, messages, discord_write, surfaces],
   settings: Options,
   description: "Schedule messages to be sent at a specific time or after a delay.",
   version: "1.0.0",
   min_sunbird: "2026.12.25.1200",
   author: "mmeta, prism",
)]
impl Plugin for ScheduledMessages {
   async fn init() -> Result<(), String> {
      let button = chat_button().map_err(|err| format!("no chat bar button: {}", err.name()))?;
      CHAT_BUTTON.set(Some(button));
      for (tag, area, kind) in [
         (
            CONTEXT,
            Surface::Composer.name(),
            ComposerKind::ButtonContext.name(),
         ),
         (
            MOVED,
            Surface::Window.name(),
            WindowKind::ChannelChanged.name(),
         ),
      ] {
         match listen(tag, area, kind, "null") {
            Ok(listener) => LISTENERS.with_borrow_mut(|listeners| listeners.push(listener)),
            Err(err) => write(Level::Warn, &format!("no {kind}: {}", err.name())),
         }
      }
      HOOK.set(Some(hook_send(SEND)));
      WAITING.set(load());
      start();
      show_phantoms();
      Ok(())
   }

   fn send(_tag: u32, text: String, place: Place) -> Verdict {
      if !ON.get() || is_preview() || place.channel.is_none() {
         return Verdict::Keep;
      }
      let ask = match carries() {
         Carries::Other => return Verdict::Keep,
         Carries::Files(0) if text.trim().is_empty() => return Verdict::Keep,
         Carries::Files(0) => ASK,
         // The contents of files can't be read, and what was to wait must not
         // go out now.
         Carries::Files(_) | Carries::Unknown => {
            show_toast("Failed to schedule message", ToastKind::Critical);
            PUT_BACK
         },
      };
      ASKED.set(Some(Asked {
         account: current_user(),
         place,
         text,
      }));
      defer(ask, 0);
      Verdict::Drop
   }

   async fn deferred(tag: u32, id: u64) {
      match tag {
         PUT_BACK => {
            if let Some(asked) = ASKED.take()
               && asked.account == current_user()
               && let Some(channel) = asked.place.channel
            {
               put_back(channel, &asked.text);
            }
         },
         SETTLED => {
            sleep(SETTLE_MS).await;
            if current_place().channel == Some(id) {
               show_phantoms();
            }
         },
         ASK => {
            turn(false);
            let Some(Asked {
               account,
               place,
               text,
            }) = ASKED.take()
            else {
               return;
            };
            let Some(channel) = place.channel else {
               return;
            };
            if account != current_user() {
               return;
            }
            put_back(channel, &text);
            let info = places::info(channel).await;
            if account != current_user() {
               return;
            }
            drop(WHEN_OPEN.take());
            match When::open(account, channel, text, &info) {
               Ok(when) => WHEN_OPEN.set(Some(when)),
               Err(err) => write(Level::Warn, &format!("no dialog: {}", err.name())),
            }
         },
         CHECK => {
            while u64::from(RUN.get()) == id {
               check().await;
               sleep(whole(Options::load().wait, 5.0, 60.0) * 1000).await;
            }
         },
         _ => {},
      }
   }

   async fn account_switched(_user: u64) {
      drop(WHEN_OPEN.take());
      drop(PHANTOMS.take());
      show_phantoms();
      relist().await;
   }

   async fn setting_changed(key: OptionsKey, _options: Options) {
      if key == OptionsKey::Wait {
         start();
      }
   }

   async fn surface_event(tag: u32, _area: String, _kind: String, payload: String) {
      if tag == MOVED {
         if let Some(channel) = current_place().channel {
            defer(SETTLED, channel);
         }
         return;
      }
      let right = Value::parse(&payload)
         .and_then(|press| press.get("mouse")?.text())
         .is_some_and(|mouse| mouse == "right");
      if tag == CONTEXT && right {
         open_list().await;
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match (tag, event) {
         (BUTTON, Event::Press) => turn(!ON.get()),
         (WHEN, Event::Dismissed) | (CANCEL, Event::Press) => drop(WHEN_OPEN.take()),
         (LIST, Event::Dismissed) | (CLOSE, Event::Press) => drop(LIST_OPEN.take()),
         (SCHEDULE, Event::Press) => schedule(),
         (DELAY | SPECIFIC, Event::Press) => with_when(|when| when.choose(tag == SPECIFIC)),
         (FIELD, Event::Input(text)) => {
            with_when(|when| {
               when.typed(text);
               Ok(())
            });
         },
         (CLEAR, Event::Press) => {
            remove(
               |_| true,
               "All scheduled messages cleared",
               "Failed to clear scheduled messages",
            );
            relist().await;
         },
         (DELETE.., Event::Press) => {
            let id = LIST_OPEN.with_borrow(|list| {
               let index = usize::try_from(tag - DELETE).ok()?;
               list.as_ref()?.ids.get(index).cloned()
            });
            if let Some(id) = id {
               remove(
                  |queued| queued.id == id,
                  "Scheduled message removed",
                  "Failed to remove scheduled message",
               );
               relist().await;
            }
         },
         _ => {},
      }
   }
}
