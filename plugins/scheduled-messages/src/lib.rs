//! Port of Equicord's ScheduledMessages by mmeta and prism.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/scheduledMessages

mod dialogs;
mod files;
mod picker;
mod places;
mod time;

use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::{
      BTreeMap,
      HashMap,
      VecDeque,
   },
};

use dialogs::{
   CALENDAR,
   List,
   When,
};
use exports::sunbird::plugin::{
   discord_write_handler::RequestVerdict,
   messages_handler::Verdict,
   ui_handler::Event,
};
use files::Loaded;
use sunbird::plugin::{
   discord::{
      Interceptor,
      Method,
      Request,
      RequestError,
      Route,
   },
   discord_write::{
      Write,
      WriteMethod,
      intercept_requests,
      send as ask_discord,
   },
   entities::Body,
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
      show_local_with,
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
      Decorator,
      Glyph,
      GlyphArt,
      Mounted,
      Node,
      Piece,
      Rendered,
      UiError,
      current_place,
      decorate,
      mount,
      toast,
   },
};
use sunbird_sdk::{
   Api,
   Chip,
   ComposerKind,
   ComposerOp,
   Decoration,
   DecorationsOp,
   Detail,
   NoticesOp,
   PieceDetail,
   PluginStoreKind,
   PluginStoreOp,
   SettingsPagesOp,
   Slot,
   Surface,
   ToastKind,
   WindowKind,
   toast_args,
};

/// Its sliders only stop on their marks, as the original's.
const FIELDS: &str =
   r#"{"fields":{"checkIntervalSeconds":{"stick":true},"maxMessagesPerMinute":{"stick":true}}}"#;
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
const FADED: u32 = 18;
const TIMER: u32 = 19;
const REACTED: u32 = 20;
const TIDY: u32 = 22;
const REACT: u32 = 23;
const TIMER_ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M15 1H9v2h6V1zm-4 13h2V8h-2v6zm8.03-6.61l1.42-1.42c-.43-.51-.9-.99-1.41-1.41l-1.42 1.42A8.962 8.962 0 0 0 12 4c-4.97 0-9 4.03-9 9s4.03 9 9 9 9-4.03 9-9c0-2.12-.74-4.07-1.97-5.61zM12 20c-3.87 0-7-3.13-7-7s3.13-7 7-7 7 3.13 7 7-3.13 7-7 7z"/></svg>"#;
/// How long the original waits for more reactions before it draws the message
/// with them, and between two it puts on what was sent.
const REACTED_MS: u32 = 300;
const REACT_MS: u32 = 350;
const REACT_TRIES: u32 = 5;
const TOOLBOX: u32 = 21;
/// How long a chat that opens gets to show its messages.
const SETTLE_MS: u32 = 700;
/// What of the date and time field is pressed, which has the tags up to
/// [`DELETE`]. Days are counted from the start of 1970.
const PICKER: u32 = 100;
const HOUR: u32 = 200;
const MINUTE: u32 = 300;
const DAY: u32 = 400;
/// The first listed message's Delete button, the others after it.
const DELETE: u32 = 4_000_000;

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
   /// Put on the message once it is sent.
   #[json(default)]
   reactions: Vec<Reaction>,
   #[json(default)]
   attachments: Vec<files::Kept>,
}

#[derive(Clone, PartialEq, sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
struct Reaction {
   name:  String,
   #[json(default)]
   id:    Option<String>,
   count: u64,
}

impl Reaction {
   /// What the path of a request about a reaction names.
   fn in_path(path: &str) -> Option<Self> {
      let (_, rest) = path.split_once("/reactions/")?;
      let emoji = unescape(rest.split(['/', '?']).next()?)?;
      let (name, id) = match emoji.rsplit_once(':') {
         Some((name, id)) if id.parse::<u64>().is_ok() => (name.to_owned(), Some(id.to_owned())),
         _ => (emoji, None),
      };
      (!name.is_empty()).then_some(Self { name, id, count: 1 })
   }

   fn same(&self, other: &Self) -> bool {
      self.name == other.name && self.id == other.id
   }

   /// As it stands in a request's path.
   fn path(&self) -> String {
      match &self.id {
         Some(id) => format!("{}:{id}", self.name),
         None => self.name.bytes().map(|byte| format!("%{byte:02X}")).collect(),
      }
   }

   /// As a message from Discord has it.
   fn json(&self) -> String {
      let id = self.id.as_ref().map_or_else(|| "null".to_owned(), |id| format!("\"{id}\""));
      let (name, count) = (self.name.to_json(), self.count);
      format!(
         r#"{{"emoji":{{"id":{id},"name":{name}}},"count":{count},"count_details":{{"burst":0,"normal":{count}}},"me":true,"me_burst":false,"burst_count":0,"burst_colors":[]}}"#
      )
   }
}

/// `text` without its `%` escapes, `None` for a broken one.
fn unescape(text: &str) -> Option<String> {
   let mut bytes = text.bytes();
   let mut out = Vec::with_capacity(text.len());
   while let Some(byte) = bytes.next() {
      out.push(if byte == b'%' {
         let mut digit = || char::from(bytes.next()?).to_digit(16);
         u8::try_from(digit()? * 16 + digit()?).ok()?
      } else {
         byte
      });
   }
   String::from_utf8(out).ok()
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

/// What the original adds to a message with files.
#[derive(sunbird_sdk::ToJson)]
struct MessageWithFiles {
   content:     String,
   nonce:       String,
   channel_id:  String,
   sticker_ids: Vec<String>,
   #[json(rename = "type")]
   kind:        u32,
   attachments: Vec<files::Uploaded>,
}

enum Sent {
   /// Went out as the message of this id.
   Done(Option<u64>),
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
   files:   Vec<files::Sending>,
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
   /// What waits by the id its message has in the chat.
   static SHOWN: RefCell<HashMap<u64, String>> = RefCell::new(HashMap::new());
   static DRAWN: RefCell<Vec<Decorator>> = const { RefCell::new(Vec::new()) };
   /// Whether the client draws the box with the time under a message.
   static TIMED: Cell<bool> = const { Cell::new(false) };
   static REACTIONS: RefCell<Vec<Interceptor>> = const { RefCell::new(Vec::new()) };
   /// Counts the reactions, for the last to have the message drawn anew.
   static REACTED_LAST: Cell<u64> = const { Cell::new(0) };
   /// What went out and the id it got, whose reactions are yet to be put on.
   static UNREACTED: RefCell<VecDeque<(Queued, u64)>> = const { RefCell::new(VecDeque::new()) };
   static REACTING: Cell<bool> = const { Cell::new(false) };
   /// The message that was held back, until its dialog opens.
   static ASKED: RefCell<Option<Asked>> = const { RefCell::new(None) };
   static WHEN_OPEN: RefCell<Option<When>> = const { RefCell::new(None) };
   static LIST_OPEN: RefCell<Option<List>> = const { RefCell::new(None) };
   /// Counts the schedulers started, so that only the last goes on.
   static RUN: Cell<u32> = const { Cell::new(0) };
   static SENDING: Cell<bool> = const { Cell::new(false) };
   /// The messages whose files are being kept, which the queue has yet to hold.
   static KEEPING: RefCell<Vec<Queued>> = const { RefCell::new(Vec::new()) };
   /// The files of messages that went, whose pictures are still kept.
   static GONE: RefCell<Vec<files::Kept>> = const { RefCell::new(Vec::new()) };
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
      let_go(before);
      return true;
   }
   // The store can hold on to what it failed to write and write it later.
   save(&before);
   false
}

/// Changes the queue by what Discord answered, which holds even when it can't
/// be saved: the message is then still saved as sending.
fn settle(edit: impl FnOnce(&mut Vec<Queued>)) {
   let before = WAITING.with_borrow(Clone::clone);
   WAITING.with_borrow_mut(edit);
   WAITING.with_borrow(|waiting| save(waiting));
   let_go(before);
}

/// Has the files of what is no longer in the queue it was `before` go.
fn let_go(before: Vec<Queued>) {
   let gone = WAITING.with_borrow(|waiting| {
      before
         .into_iter()
         .filter(|old| waiting.iter().all(|queued| queued.id != old.id))
         .flat_map(|old| old.attachments)
         .collect::<Vec<_>>()
   });
   if !gone.is_empty() {
      GONE.with_borrow_mut(|files| files.extend(gone));
      defer(TIDY, 0);
   }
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
   let reactions = queued.reactions.iter().map(Reaction::json).collect::<Vec<_>>();
   let rest = format!(
      r#"{{"flags":0,"attachments":{},"reactions":[{}]}}"#,
      files::shown(&queued.attachments),
      reactions.join(",")
   );
   let text = if TIMED.get() {
      queued.content.clone()
   } else {
      format!(
         "{}\n-# Scheduled for {}{}",
         queued.content,
         time::stamp(queued.at),
         time::left(queued.at, now()),
      )
   };
   if let Some(message) = show_local_with(place, &text, &rest) {
      let id = message.id();
      SHOWN.with_borrow_mut(|shown| {
         shown.retain(|_, held| *held != queued.id);
         shown.insert(id, queued.id.clone());
      });
      DRAWN.with_borrow(|drawn| drawn.iter().for_each(|drawn| drawn.invalidate(Some(id))));
      PHANTOMS.with_borrow_mut(|phantoms| phantoms.insert(queued.id.clone(), message));
   }
}

/// Draws the box under the waiting message `id`, or fades its row.
fn draw(tag: u32, id: u64) -> Option<Rendered> {
   let held = SHOWN.with_borrow(|shown| shown.get(&id).cloned())?;
   let at = WAITING.with_borrow(|waiting| {
      waiting.iter().find(|queued| queued.id == held).map(|queued| queued.at)
   })?;
   let detail = if tag == FADED {
      Detail {
         opacity: Some([50, 70]),
         ..Detail::default()
      }
   } else {
      Detail {
         pieces: &[PieceDetail {
            color: Some("text-muted"),
            ..PieceDetail::default()
         }],
         background: Some("background-secondary"),
         chip: Some(Chip {
            text:    12,
            icon:    14,
            gap:     6,
            padding: [4, 8],
            above:   4,
         }),
         ..Detail::default()
      }
   };
   call(
      Surface::Decorations.name(),
      DecorationsOp::Detail.name(),
      &detail.json(),
   )
   .ok()?;
   let pieces = if tag == FADED {
      Vec::new()
   } else {
      vec![Piece {
         text:  format!("Scheduled for {}{}", time::stamp(at), time::left(at, now())),
         color: None,
         icons: vec![Glyph {
            art:   GlyphArt::Svg(TIMER_ICON.to_owned()),
            color: None,
            uri:   None,
         }],
      }]
   };
   Some(Rendered { pieces, tint: None })
}

/// Counts `reaction` on what waits as `id`, or takes it back.
fn react(id: &str, reaction: &Reaction, on: bool) {
   change(|waiting| {
      let Some(queued) = waiting.iter_mut().find(|queued| queued.id == *id) else {
         return;
      };
      let known = queued.reactions.iter().position(|held| held.same(reaction));
      match known {
         Some(at) if on => queued.reactions[at].count += 1,
         Some(at) => {
            queued.reactions[at].count -= 1;
            if queued.reactions[at].count == 0 {
               queued.reactions.remove(at);
            }
         },
         None if on => queued.reactions.push(reaction.clone()),
         None => {},
      }
   });
}

/// Puts the reactions on what went out, apart from the sending, which their
/// tries would hold up.
async fn react_waiting() {
   if REACTING.replace(true) {
      return;
   }
   while let Some((queued, message)) = UNREACTED.with_borrow_mut(VecDeque::pop_front) {
      react_to(&queued, message).await;
   }
   REACTING.set(false);
}

/// Puts what the waiting message had on the one it became, for as long as its
/// account is the one in front.
async fn react_to(queued: &Queued, message: u64) {
   let channel = queued.channel();
   for reaction in &queued.reactions {
      for attempt in 1..=REACT_TRIES {
         if !queued.mine() {
            return;
         }
         let answer = ask_discord(Write {
            method: WriteMethod::Put,
            path:   format!(
               "/channels/{channel}/messages/{message}/reactions/{}/@me",
               reaction.path()
            ),
            body:   None,
         })
         .await;
         let wait = match answer {
            Ok(answer) if answer.status == 429 => {
               let seconds = Value::parse(&answer.body)
                  .and_then(|body| body.get("retry_after")?.number())
                  .unwrap_or(1.0);
               wait_ms(seconds).saturating_add(100)
            },
            Ok(answer) if answer.status == 404 => u64::from(attempt) * 1000,
            _ => break,
         };
         sleep(u32::try_from(wait).unwrap_or(u32::MAX)).await;
      }
      sleep(REACT_MS).await;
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

/// What waits, and what will once its files are kept.
fn all_waiting() -> Vec<Queued> {
   let mut all = WAITING.with_borrow(Clone::clone);
   KEEPING.with_borrow(|keeping| all.extend_from_slice(keeping));
   all
}

/// Queues a message, else says why it can't be.
async fn add(channel: u64, content: &str, files: &[Loaded], at: u64) -> Result<(), String> {
   let account = current_user()
      .ok_or("Failed to schedule message")?
      .to_string();
   let most = whole(Options::load().most, 1.0, 5.0);
   let channel = channel.to_string();
   let waiting = all_waiting();
   let same = waiting
      .iter()
      .filter(|queued| queued.channel == channel && queued.at / MINUTE_MS == at / MINUTE_MS)
      .count();
   if same >= most as usize {
      return Err(format!(
         "Maximum of {most} messages per channel per minute reached"
      ));
   }
   let created = now();
   // Only another scheduled in the same millisecond has the same start.
   let id = (0..)
      .map(|number| format!("{created}-{number}"))
      .find(|id| waiting.iter().all(|queued| queued.id != *id))
      .ok_or("Failed to schedule message")?;
   let mut queued = Queued {
      id,
      account,
      channel,
      content: content.to_owned(),
      at,
      created,
      sending: false,
      reactions: Vec::new(),
      attachments: Vec::new(),
   };
   KEEPING.with_borrow_mut(|keeping| keeping.push(queued.clone()));
   let kept = files::keep(&queued.id, files).await;
   KEEPING.with_borrow_mut(|keeping| keeping.retain(|other| other.id != queued.id));
   queued.attachments = match kept {
      // The account can have changed while they were written.
      Ok(attachments) if queued.mine() => attachments,
      kept => {
         if let Err(err) = &kept {
            write(Level::Warn, &format!("the files were not kept: {err}"));
         }
         GONE.with_borrow_mut(|gone| gone.extend(kept.unwrap_or_default()));
         defer(TIDY, 0);
         return Err("Failed to schedule message".to_owned());
      },
   };
   let saved = change(|waiting| {
      waiting.push(queued.clone());
      waiting.sort_by_key(|queued| queued.at);
   });
   if !saved {
      GONE.with_borrow_mut(|gone| gone.extend(queued.attachments));
      defer(TIDY, 0);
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
   let uploaded = files::upload(queued.channel(), &queued.id, &queued.attachments).await;
   if !queued.mine() {
      return Sent::NotYet;
   }
   let content = queued.content.clone();
   let nonce = (now().saturating_sub(EPOCH_MS) << 22).to_string();
   let message = if uploaded.is_empty() {
      Message { content, nonce }.to_json()
   } else {
      MessageWithFiles {
         content,
         nonce,
         channel_id: queued.channel.clone(),
         sticker_ids: Vec::new(),
         kind: 0,
         attachments: uploaded,
      }
      .to_json()
   };
   let answer = ask_discord(Write {
      method: WriteMethod::Post,
      path:   format!("/channels/{}/messages", queued.channel()),
      body:   Some(message),
   })
   .await;
   match answer {
      Ok(answer) if (200..300).contains(&answer.status) => {
         Sent::Done(Value::parse(&answer.body).and_then(|sent| sent.get("id")?.unsigned()))
      },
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
         Sent::Done(_) | Sent::Refused => {
            settle(|waiting| waiting.retain(|other| other.id != queued.id));
         },
         Sent::Limited { .. } | Sent::NotYet => {
            settle(|waiting| mark(waiting, &queued.id, false));
            show_phantom(&queued);
         },
         Sent::Unknown => show_phantom(&queued),
      }
      if let Sent::Done(Some(message)) = sent
         && !queued.reactions.is_empty()
      {
         UNREACTED.with_borrow_mut(|waiting| waiting.push_back((queued.clone(), message)));
         defer(REACT, message);
      }
      let (text, kind) = match sent {
         Sent::Done(_) => {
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

/// Closes the dialog, and any that opens until then.
async fn close_dialog() {
   while let Some(when) = WHEN_OPEN.take() {
      give_back(when).await;
   }
}

/// Closes `when`. What it held goes back in the message box: the text is there
/// already, and the files follow.
async fn give_back(when: When) {
   let (account, channel, files) = when.close();
   if account == current_user() {
      files::put_back(channel, files).await;
   }
}

async fn schedule() {
   if WHEN_OPEN.with_borrow(|when| {
      when
         .as_ref()
         .is_some_and(|when| when.account != current_user())
   }) {
      drop(WHEN_OPEN.take());
      return;
   }
   // Taken out while the files are written, so a second press finds none.
   let Some(mut when) = WHEN_OPEN.take() else {
      return;
   };
   let added = match when.at() {
      Ok(at) => add(when.channel, &when.text, &when.files, at).await,
      Err(error) => Err(error.to_owned()),
   };
   if let Err(error) = added {
      // Another message's dialog can have opened by now, and stays.
      if WHEN_OPEN.with_borrow(Option::is_some) {
         show_toast(&error, ToastKind::Critical);
         give_back(when).await;
         return;
      }
      log("the dialog", when.fail(error));
      WHEN_OPEN.set(Some(when));
      return;
   }
   if !when.text.is_empty()
      && in_box().is_some_and(|(place, held)| place == when.channel && held == when.text)
   {
      set_box("");
   }
   drop(when);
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
   grants: [gateway, messages, discord_write, surfaces, http, files, database],
   settings: Options,
   description: "Schedule messages to be sent at a specific time or after a delay.",
   version: "1.0.1",
   min_sunbird: "2026.12.25.1200",
   author: "mmeta, prism",
)]
impl Plugin for ScheduledMessages {
   async fn init() -> Result<(), String> {
      let button = chat_button().map_err(|err| format!("no chat bar button: {}", err.name()))?;
      CHAT_BUTTON.set(Some(button));
      let _ = call(
         Surface::SettingsPages.name(),
         SettingsPagesOp::StyleFields.name(),
         FIELDS,
      );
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
         (
            TOOLBOX,
            Surface::PluginStore.name(),
            PluginStoreKind::ToolboxPress.name(),
         ),
      ] {
         match listen(tag, area, kind, "null") {
            Ok(listener) => LISTENERS.with_borrow_mut(|listeners| listeners.push(listener)),
            Err(err) => write(Level::Warn, &format!("no {kind}: {}", err.name())),
         }
      }
      for (tag, place) in [
         (FADED, Decoration::MessageRow),
         (TIMER, Decoration::MessageContentMarkup),
      ] {
         match decorate(tag, place.name(), 0) {
            Ok(decorator) => {
               if tag == TIMER {
                  TIMED.set(true);
               }
               DRAWN.with_borrow_mut(|drawn| drawn.push(decorator));
            },
            Err(err) => write(Level::Warn, &format!("no {}: {}", place.name(), err.name())),
         }
      }
      REACTIONS.set(
         [Method::Put, Method::Delete]
            .into_iter()
            .map(|method| {
               intercept_requests(REACTED, &Route {
                  method:   Some(method),
                  endpoint: Api::Reaction.into(),
               })
            })
            .collect(),
      );
      // A host without the toolbox's rows has none to add to.
      let _ = call(
         Surface::PluginStore.name(),
         PluginStoreOp::SetToolbox.name(),
         "{\"items\":[{\"id\":\"view\",\"label\":\"View Scheduled Messages\"}]}",
      );
      HOOK.set(Some(hook_send(SEND)));
      WAITING.set(load());
      files::open().await;
      defer(TIDY, 0);
      start();
      show_phantoms();
      Ok(())
   }

   fn send(_tag: u32, text: String, place: Place) -> Verdict {
      if !ON.get() || is_preview() || place.channel.is_none() {
         return Verdict::Keep;
      }
      let files = match carries() {
         Carries::Other => return Verdict::Keep,
         Carries::Files(0) if text.trim().is_empty() => return Verdict::Keep,
         Carries::Files(0) => Some(Vec::new()),
         Carries::Files(_) => place.channel.and_then(files::sending),
         Carries::Unknown => None,
      };
      // What was to wait must not go out now because a file can't be kept.
      let ask = if files.is_some() {
         ASK
      } else {
         show_toast("Failed to schedule message", ToastKind::Critical);
         PUT_BACK
      };
      ASKED.set(Some(Asked {
         account: current_user(),
         place,
         text,
         files: files.unwrap_or_default(),
      }));
      defer(ask, 0);
      Verdict::Drop
   }

   fn render(tag: u32, id: u64) -> Option<Rendered> {
      draw(tag, id)
   }

   fn discord_request(_tag: u32, request: Request, _body: &Body) -> RequestVerdict {
      let waiting = request
         .message
         .and_then(|message| SHOWN.with_borrow(|shown| shown.get(&message).cloned()));
      let Some(id) = waiting else {
         return RequestVerdict::Keep;
      };
      // Discord has no such message.
      if let Some(reaction) = Reaction::in_path(&request.path) {
         react(&id, &reaction, matches!(request.method, Method::Put));
      }
      let last = REACTED_LAST.get().wrapping_add(1);
      REACTED_LAST.set(last);
      defer(REACTED, last);
      RequestVerdict::Drop
   }

   async fn deferred(tag: u32, id: u64) {
      match tag {
         REACTED => {
            sleep(REACTED_MS).await;
            if REACTED_LAST.get() == id {
               show_phantoms();
            }
         },
         REACT => react_waiting().await,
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
               files,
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
            let Some(files) = files::load(&files) else {
               show_toast("Failed to schedule message", ToastKind::Critical);
               return;
            };
            let info = places::info(channel).await;
            if account != current_user() {
               return;
            }
            close_dialog().await;
            match When::open(account, channel, text, files, &info) {
               Ok(when) => WHEN_OPEN.set(Some(when)),
               Err(err) => write(Level::Warn, &format!("no dialog: {}", err.name())),
            }
         },
         TIDY => {
            let gone = GONE.take();
            files::forget(|id| all_waiting().iter().any(|queued| queued.id == id), &gone).await;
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
      if tag == TOOLBOX {
         open_list().await;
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
         (WHEN, Event::Dismissed) | (CANCEL, Event::Press) => close_dialog().await,
         (LIST, Event::Dismissed) | (CLOSE, Event::Press) => drop(LIST_OPEN.take()),
         (SCHEDULE, Event::Press) => schedule().await,
         (DELAY | SPECIFIC, Event::Press) => with_when(|when| when.choose(tag == SPECIFIC)),
         (PICKER..DELETE, Event::Press) => with_when(|when| when.pressed(tag)),
         (PICKER..DELETE, Event::Dismissed) => with_when(When::left),
         (FIELD, Event::Input(text)) => {
            with_when(|when| when.typed(text));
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
