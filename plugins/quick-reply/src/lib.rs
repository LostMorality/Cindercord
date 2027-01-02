//! Port of Vencord's QuickReply by fawn, V and pylix.
//! https://github.com/Equicord/Equicord/tree/main/src/plugins/quickReply

mod perms;

use std::{
   cell::RefCell,
   collections::{
      BTreeMap,
      HashSet,
      VecDeque,
   },
};

use exports::sunbird::plugin::{
   discord_write_handler::RequestVerdict,
   ui_handler::Event as UiEvent,
};
use sunbird::plugin::{
   discord::{
      Endpoint,
      Interceptor,
      Method,
      Request,
      Route,
      observe,
   },
   discord_write::intercept_requests,
   entities::Body,
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      current_user,
      now,
      sleep,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   regex::{
      Pattern,
      PatternFlags,
   },
   stores::{
      Cell,
      sql,
   },
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::Place,
   ui::{
      Gesture,
      Mounted,
      Shortcut,
      UiError,
      add_shortcut,
      current_place,
      open_url,
      set_shortcut_repeat,
      start_gesture,
   },
};
use sunbird_sdk::{
   Api,
   ComposerKind,
   ComposerOp,
   Event,
   PluginStoreOp,
   Surface,
   WindowOp,
};

/// Discord's message types that can be replied to: a plain message, a reply
/// and what a slash or context menu command answered.
const REPLYABLE: [u64; 4] = [0, 19, 20, 23];
const EPHEMERAL: u64 = 1 << 6;
/// The most messages kept, past which the oldest half goes.
const MAX_KEPT: usize = 60_000;
/// Replies opened here that are remembered, for what sending them pings.
const MAX_OPENED: usize = 64;
/// How long Discord may take to open what was asked for.
const OPENING_MS: u64 = 2_000;
const RETRY_MS: u32 = 100;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Mention {
   #[choice(value = "2", label = "Follow NoReplyMention plugin (if enabled)")]
   Follow,
   #[choice(value = "1", label = "Enabled")]
   Enabled,
   #[choice(value = "0", label = "Disabled")]
   Disabled,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "shouldMention",
      title = "Should Mention",
      description = "Ping reply by default",
      default = Mention::Follow
   )]
   should_mention: Mention,
   #[setting(
      key = "ignoreBlockedAndIgnored",
      title = "Ignore Blocked And Ignored",
      description = "Ignore messages by blocked/ignored users when navigating",
      default = true
   )]
   ignore_blocked: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   ReplyUp,
   ReplyDown,
   EditUp,
   EditDown,
   Added,
   Edited,
   Removed,
   History,
   Sent,
   Draft,
   Key,
   Opening,
}

/// What a message is skipped by.
struct Kept {
   author:   u64,
   bot:      bool,
   /// Who ran the command it answers.
   asked_by: Option<u64>,
   /// The message it answers, by channel and id, and who wrote that.
   answers:  Option<(u64, u64)>,
   answered: Option<u64>,
   content:  String,
   /// The titles and descriptions of its embeds.
   embeds:   Vec<String>,
}

#[derive(Default)]
struct State {
   /// The messages to go through, by channel and then id.
   kept:      BTreeMap<(u64, u64), Kept>,
   /// BlockKeywords' words as it last shared them, and made to patterns.
   words:     (String, Vec<Pattern>),
   channel:   Option<u64>,
   replying:  Option<u64>,
   editing:   Option<u64>,
   /// The reply asked for, until Discord has it open, and when that was.
   opening:   Option<(u64, u64)>,
   /// The reply Discord last had open.
   open:      Option<u64>,
   /// Whether this build tells which reply is open.
   tells:     bool,
   opened:    VecDeque<u64>,
   /// Counts the presses and what else gives one up, so a wait an earlier one
   /// started ends.
   presses:   u64,
   _keys:     Vec<Mounted>,
   _hooks:    Vec<Subscription>,
   _requests: Vec<Interceptor>,
   _draft:    Vec<Listener>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

fn parsed(cell: &Cell) -> Option<Value> {
   match cell {
      Cell::Text(text) => Value::parse(text),
      Cell::Blob(bytes) => Value::parse(std::str::from_utf8(bytes).ok()?),
      _ => None,
   }
}

/// Whether replies opened here ping, or none to leave it to Discord and the
/// NoReplyMention plugin.
fn pings() -> Option<bool> {
   match Options::load().should_mention {
      Mention::Follow => None,
      Mention::Enabled => Some(true),
      Mention::Disabled => Some(false),
   }
}

/// Changes the reply open in the message box. `false` where this build can't.
fn set_reply(args: &str) -> bool {
   call(Surface::Composer.name(), ComposerOp::SetReply.name(), args)
      .inspect_err(|err| write(Level::Info, &format!("the reply stays: {}", err.name())))
      .is_ok()
}

/// Answers whether a reply opened here pings, before the box shows it.
fn answer(payload: &str) -> Option<String> {
   let message = number(&Value::parse(payload)?, "message")?;
   STATE
      .with_borrow(|state| state.opening.is_some_and(|(wanted, _)| wanted == message))
      .then(pings)
      .flatten()
      .map(|on| format!(r#"{{"mention":{on}}}"#))
}

fn number(json: &Value, key: &str) -> Option<u64> {
   json.get(key)?.unsigned()
}

fn embed_texts(json: &Value) -> Option<Vec<String>> {
   let embeds = json.get("embeds")?.items();
   Some(
      embeds
         .iter()
         .flat_map(|embed| [embed.get("description"), embed.get("title")])
         .filter_map(|text| text?.text())
         .collect(),
   )
}

/// Takes the text of an edited message, whose payload may lack its author.
fn reworded(channel: u64, id: u64, json: &Value) {
   let content = json.get("content").and_then(|content| content.text());
   let embeds = embed_texts(json);
   STATE.with_borrow_mut(|state| {
      if let Some(kept) = state.kept.get_mut(&(channel, id)) {
         if let Some(content) = content {
            kept.content = content;
         }
         if let Some(embeds) = embeds {
            kept.embeds = embeds;
         }
      }
   });
}

fn remember(json: &Value) {
   let (Some(id), Some(channel), Some(author)) = (
      number(json, "id"),
      number(json, "channel_id"),
      json.get("author").and_then(|author| number(&author, "id")),
   ) else {
      return;
   };
   if !REPLYABLE.contains(&number(json, "type").unwrap_or(0))
      || number(json, "flags").unwrap_or(0) & EPHEMERAL != 0
   {
      return;
   }
   let kept = Kept {
      author,
      bot: json
         .get("author")
         .and_then(|author| author.get("bot")?.boolean())
         == Some(true),
      asked_by: ["interaction", "interaction_metadata"]
         .into_iter()
         .find_map(|key| number(&json.get(key)?.get("user")?, "id")),
      answers: json.get("message_reference").and_then(|to| {
         Some((
            number(&to, "channel_id").unwrap_or(channel),
            number(&to, "message_id")?,
         ))
      }),
      answered: json
         .get("referenced_message")
         .and_then(|to| number(&to.get("author")?, "id")),
      content: json
         .get("content")
         .and_then(|content| content.text())
         .unwrap_or_default(),
      embeds: embed_texts(json).unwrap_or_default(),
   };
   STATE.with_borrow_mut(|state| {
      state.kept.insert((channel, id), kept);
      if state.kept.len() > MAX_KEPT {
         let mut ids = state.kept.keys().map(|&(_, id)| id).collect::<Vec<_>>();
         let (_, &mut middle, _) = ids.select_nth_unstable(MAX_KEPT / 2);
         state.kept.retain(|&(_, id), _| id >= middle);
      }
   });
}

/// Keeps what Discord has cached from before the plugin started, the newest
/// first, as the host answers with 10000 rows at most.
async fn load() -> Result<(), String> {
   let rows = sql(
      "SELECT json_object('id', CAST(json_extract(j, '$.id') AS TEXT), 'channel_id', \
       CAST(json_extract(j, '$.channel_id') AS TEXT), 'type', json_extract(j, '$.type'), 'flags', \
       json_extract(j, '$.flags'), 'author', json_object('id', CAST(json_extract(j, \
       '$.author.id') AS TEXT), 'bot', json(CASE json_extract(j, '$.author.bot') WHEN 1 THEN \
       'true' ELSE 'false' END)), 'content', json_extract(j, '$.content'), 'embeds', \
       json(json_extract(j, '$.embeds')), 'interaction', json_object('user', json_object('id', \
       CAST(COALESCE(json_extract(j, '$.interaction.user.id'), json_extract(j, \
       '$.interaction_metadata.user.id')) AS TEXT))), 'message_reference', \
       json_object('channel_id', CAST(json_extract(j, '$.message_reference.channel_id') AS \
       TEXT), 'message_id', CAST(json_extract(j, '$.message_reference.message_id') AS TEXT)), \
       'referenced_message', json_object('author', json_object('id', CAST(json_extract(j, \
       '$.referenced_message.author.id') AS TEXT)))) FROM (SELECT k, CAST(v AS TEXT) AS j FROM messages) WHERE \
       json_valid(j) AND COALESCE(json_extract(j, '$.deleted'), 0) = 0 ORDER BY substr(k, -20) \
       DESC"
         .to_owned(),
      Vec::new(),
   )
   .await?;
   for json in rows.rows.iter().filter_map(|row| parsed(row.first()?)) {
      remember(&json);
   }
   Ok(())
}

/// The people the account blocked, and those it ignored.
#[derive(Default)]
struct Hidden {
   blocked: HashSet<u64>,
   ignored: HashSet<u64>,
}

async fn hidden_people() -> Hidden {
   let rows = match sql(
      "SELECT CAST(v AS TEXT) FROM relationships".to_owned(),
      Vec::new(),
   )
   .await
   {
      Ok(rows) => rows,
      Err(err) => {
         write(Level::Warn, &format!("reading relationships: {err}"));
         return Hidden::default();
      },
   };
   let mut hidden = Hidden::default();
   for person in rows.rows.iter().filter_map(|row| parsed(row.first()?)) {
      let id = number(&person, "id")
         .or_else(|| number(&person, "user_id"))
         .or_else(|| number(&person.get("user")?, "id"));
      let Some(id) = id else {
         continue;
      };
      if number(&person, "type") == Some(2) {
         hidden.blocked.insert(id);
      }
      if person.get("user_ignored").and_then(|on| on.boolean()) == Some(true) {
         hidden.ignored.insert(id);
      }
   }
   hidden
}

/// What `plugin` shares under `key`, `None` while it is off.
fn shared(plugin: &str, key: &str) -> Option<Option<Value>> {
   let answer = call(
      Surface::PluginStore.name(),
      PluginStoreOp::Shared.name(),
      &format!("{{\"plugin\":\"{plugin}\",\"key\":\"{key}\"}}"),
   )
   .ok()?;
   let answer = Value::parse(&answer)?;
   (answer.get("enabled")?.boolean() == Some(true)).then(|| answer.get("value"))
}

/// The words BlockKeywords blocks, as it matches them.
fn patterns(shared: &Value) -> Vec<Pattern> {
   let on = |key: &str| shared.get(key).and_then(|on| on.boolean()) == Some(true);
   let mut flags = PatternFlags::empty();
   if on("ignoreCase") {
      flags |= PatternFlags::IGNORE_CASE;
   }
   if on("unicode") {
      flags |= PatternFlags::UNICODE;
   }
   shared
      .get("sources")
      .map(|sources| sources.items())
      .unwrap_or_default()
      .iter()
      .filter_map(|source| Pattern::parse(&source.text()?, flags).ok())
      .collect()
}

/// Which messages are passed over.
struct Skips {
   /// By who wrote them.
   authors:     HashSet<u64>,
   /// NoBlockedMessages is on, and these are who it hides.
   suppressing: Option<HashSet<u64>>,
}

impl Skips {
   async fn load() -> Self {
      let ignore = Options::load().ignore_blocked;
      let suppressing = shared("no-blocked-messages", "applyToIgnored");
      let hidden = if ignore || suppressing.is_some() {
         hidden_people().await
      } else {
         Hidden::default()
      };
      let suppressing = suppressing.map(|too| {
         let mut people = hidden.blocked.clone();
         if too.and_then(|too| too.boolean()).unwrap_or(true) {
            people.extend(&hidden.ignored);
         }
         people
      });
      if suppressing.is_some() {
         let words = shared("block-keywords", "blocked").flatten();
         let text = words.as_ref().map(Value::to_text).unwrap_or_default();
         if STATE.with_borrow(|state| state.words.0 != text) {
            let patterns = words.as_ref().map(patterns).unwrap_or_default();
            STATE.with_borrow_mut(|state| state.words = (text, patterns));
         }
      }
      let mut authors = HashSet::new();
      if ignore {
         authors = hidden.blocked;
         authors.extend(hidden.ignored);
      }
      Self {
         authors,
         suppressing,
      }
   }

   fn skips(&self, state: &State, message: &Kept, me: u64) -> bool {
      if self.authors.contains(&message.author) {
         return true;
      }
      let Some(people) = &self.suppressing else {
         return false;
      };
      let answered = message
         .bot
         .then(|| {
            message.answered.or_else(|| {
               let answers = message.answers?;
               state.kept.get(&answers).map(|kept| kept.author)
            })
         })
         .flatten();
      if [Some(message.author), message.asked_by, answered]
         .iter()
         .flatten()
         .any(|person| people.contains(person))
      {
         return true;
      }
      // BlockKeywords leaves the account's own messages alone here.
      message.author != me
         && state.words.1.iter().any(|word| {
            std::iter::once(&message.content)
               .chain(&message.embeds)
               .any(|text| !word.find(text).is_empty())
         })
   }
}

/// Forgets the edit once another channel's message box is on screen.
fn left(draft: &str) {
   let shown = Value::parse(draft).and_then(|draft| number(&draft, "channel"));
   STATE.with_borrow_mut(|state| {
      if shown.is_some() && state.channel.is_some() && state.channel != shown {
         state.channel = None;
         state.editing = None;
         state.presses += 1;
      }
   });
}

/// Follows the reply Discord has open, as `get-draft` and `draft-changed` tell.
fn follow(draft: &str) {
   let Some(draft) = Value::parse(draft) else {
      return;
   };
   let open = draft
      .get("reply")
      .and_then(|reply| number(&reply, "message"));
   let opened = STATE.with_borrow_mut(|state| {
      state.tells |= open.is_some();
      if let Some((wanted, at)) = state.opening
         && open != Some(wanted)
         && now().saturating_sub(at) < OPENING_MS
      {
         return None;
      }
      let ours = state.opening.take().map(|(wanted, _)| wanted);
      if state.open == open && ours.is_none() {
         return None;
      }
      state.open = open;
      if state.tells {
         state.replying = open;
      }
      // One opened some other way pings as Discord has it.
      if let Some(open) = open.filter(|_| ours != open) {
         state.opened.retain(|&opened| opened != open);
      }
      open.filter(|_| ours == open)
   });
   // Set once more as another plugin may have answered after this one. From
   // here on the box shows the ping, and switching it by hand counts.
   if let Some(opened) = opened
      && let Some(on) = pings()
      && set_reply(&format!(r#"{{"mention":{on}}}"#))
   {
      STATE.with_borrow_mut(|state| state.opened.retain(|&held| held != opened));
   }
}

/// The message next to `current` among `messages`, the newest without one, and
/// none past either end.
fn step(messages: &[u64], current: Option<u64>, up: bool) -> Option<u64> {
   let at = current.and_then(|current| messages.iter().position(|&id| id == current));
   match at {
      None => messages.last().copied(),
      Some(at) if up => messages.get(at.checked_sub(1)?).copied(),
      Some(at) => messages.get(at + 1).copied(),
   }
}

async fn go(up: bool, gesture: Gesture) {
   let Place { channel, guild } = current_place();
   let (Some(channel), Some(me)) = (channel, current_user()) else {
      return;
   };
   if let Some(guild) = guild
      && perms::can_send(guild, channel, me).await == Some(false)
   {
      return;
   }
   let skips = Skips::load().await;
   if let Ok(draft) = call(Surface::Composer.name(), ComposerOp::GetDraft.name(), "{}") {
      follow(&draft);
   }
   let reply = gesture == Gesture::Reply;
   let wanted = STATE.with_borrow_mut(|state| {
      if state.channel != Some(channel) {
         state.channel = Some(channel);
         state.editing = None;
         if !state.tells {
            state.replying = None;
         }
      }
      let messages = state
         .kept
         .range((channel, 0)..=(channel, u64::MAX))
         .filter(|(_, kept)| (reply || kept.author == me) && !skips.skips(state, kept, me))
         .map(|(&(_, id), _)| id)
         .collect::<Vec<_>>();
      let current = if reply { state.replying } else { state.editing };
      let Some(id) = step(&messages, current, up) else {
         return Some(None);
      };
      if reply {
         state.replying = Some(id);
         state.opening = Some((id, now()));
         state.opened.retain(|&opened| opened != id);
         if state.opened.len() >= MAX_OPENED {
            state.opened.pop_front();
         }
         state.opened.push_back(id);
      } else {
         state.editing = Some(id);
      }
      state.presses += 1;
      Some(Some((id, state.presses)))
   });
   match wanted {
      Some(Some((id, press))) => open(guild, channel, id, gesture, press).await,
      Some(None) if !reply => {
         match call(Surface::Composer.name(), ComposerOp::EndEdit.name(), "{}") {
            Ok(_) => {
               STATE.with_borrow_mut(|state| {
                  state.editing = None;
                  state.presses += 1;
               });
            },
            Err(err) => write(Level::Info, &format!("the edit stays: {}", err.name())),
         }
      },
      Some(None) if set_reply(r#"{"open":false}"#) => {
         STATE.with_borrow_mut(|state| {
            state.replying = None;
            state.opening = None;
            state.presses += 1;
         })
      },
      _ => {},
   }
}

/// Whether the text of `message` is within 150px of the top or the bottom of
/// the window, or past them. `None` where this build can't tell.
async fn off_screen(message: u64) -> Option<bool> {
   const EDGE: f64 = 150.0;
   const LOOK_MS: u32 = 8;
   let args = format!("{{\"message\":\"{message}\"}}");
   let until = now() + OPENING_MS;
   let answer = loop {
      let answer = call(Surface::Window.name(), WindowOp::MessageBounds.name(), &args).ok()?;
      let answer = Value::parse(&answer)?;
      if answer.get("waiting").is_none() {
         break answer;
      }
      if now() > until {
         return None;
      }
      sleep(LOOK_MS).await;
   };
   let edge = |key: &str| answer.get(key)?.number();
   let (Some(top), Some(bottom), Some(height)) = (edge("top"), edge("bottom"), edge("height")) else {
      // None of it is in sight. One without any text has no place to tell.
      return STATE.with_borrow(|state| {
         let written = state.kept.iter().find(|((_, id), _)| *id == message);
         Some(written.is_some_and(|(_, kept)| !kept.content.trim().is_empty()))
      });
   };
   Some(bottom < EDGE || top - height >= -EDGE)
}

/// Has Discord scroll to `message` without flashing it.
fn jump(guild: Option<u64>, channel: u64, message: u64) -> Result<(), UiError> {
   let _ = call(Surface::Window.name(), WindowOp::NoFlash.name(), "{}");
   let server = guild.map_or_else(|| "@me".to_owned(), |guild| guild.to_string());
   open_url(&format!(
      "discord://-/channels/{server}/{channel}/{message}"
   ))
}

/// Starts `gesture` on `message`, scrolled to first when Discord hasn't drawn
/// it, and after when it is near or past the edge of the window.
async fn open(guild: Option<u64>, channel: u64, message: u64, gesture: Gesture, press: u64) {
   let refused = |err: UiError| {
      write(Level::Warn, &format!("opening a message: {}", err.name()));
   };
   // An edit puts its box in place of the text, so that is measured first.
   let edited = if gesture == Gesture::Edit {
      off_screen(message).await
   } else {
      None
   };
   if STATE.with_borrow(|state| state.presses) != press {
      return;
   }
   match start_gesture(message, gesture) {
      Err(UiError::Failed) => {},
      Err(err) => return refused(err),
      Ok(()) => {
         let off = if gesture == Gesture::Edit {
            edited
         } else {
            off_screen(message).await
         };
         if off == Some(true)
            && STATE.with_borrow(|state| state.presses) == press
            && let Err(err) = jump(guild, channel, message)
         {
            refused(err);
         }
         return;
      },
   }
   if let Err(err) = jump(guild, channel, message) {
      return refused(err);
   }
   let until = now() + OPENING_MS;
   while now() < until {
      sleep(RETRY_MS).await;
      if STATE.with_borrow(|state| state.presses) != press {
         return;
      }
      match start_gesture(message, gesture) {
         Err(UiError::Failed) => {},
         Err(err) => return refused(err),
         Ok(()) => {
            STATE.with_borrow_mut(|state| {
               if let Some((_, at)) = &mut state.opening {
                  *at = now();
               }
            });
            return;
         },
      }
   }
}

struct QuickReply;

#[sunbird_sdk::plugin(
   platform: "desktop",
   tags: Hook,
   settings: Options,
   grants: [gateway, discord_write, surfaces],
   description: "Reply to (ctrl + up/down) and edit (ctrl + shift + up/down) messages via keybinds",
   version: "1.1.0",
   min_sunbird: "2027.01.02.0130",
   author: "fawn, V, pylix",
)]
impl Plugin for QuickReply {
   async fn init() -> Result<(), String> {
      let keys = [
         (Hook::ReplyUp, "up", false),
         (Hook::ReplyDown, "down", false),
         (Hook::EditUp, "up", true),
         (Hook::EditDown, "down", true),
      ]
      .into_iter()
      .map(|(hook, key, shift)| {
         add_shortcut(hook.into(), &Shortcut {
            key: key.to_owned(),
            ctrl: true,
            shift,
            alt: false,
         })
         .inspect(|held| {
            if let Err(err) = set_shortcut_repeat(held, true) {
               write(Level::Info, &format!("no repeats: {}", err.name()));
            }
         })
      })
      .collect::<Result<Vec<_>, _>>()
      .map_err(|err| format!("no keyboard shortcuts: {}", err.name()))?;
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let hooks = [
         (Hook::Added, Event::MessageCreate),
         (Hook::Edited, Event::MessageUpdate),
         (Hook::Removed, Event::MessageDelete),
         (Hook::Removed, Event::MessageDeleteBulk),
      ]
      .into_iter()
      .filter_map(|(hook, event)| {
         subscribe(hook.into(), event.name(), all)
            .map_err(|err| write(Level::Info, &format!("no {}: {}", event.name(), err.name())))
            .ok()
      })
      .collect();
      let requests = [Api::Messages, Api::Message]
         .into_iter()
         .map(|api| {
            observe(Hook::History.into(), &Route {
               method:   Some(Method::Get),
               endpoint: Endpoint::Named(api.name().to_owned()),
            })
         })
         .chain([intercept_requests(Hook::Sent.into(), &Route {
            method:   Some(Method::Post),
            endpoint: Api::Messages.into(),
         })])
         .collect();
      let draft = [
         (Hook::Draft, ComposerKind::DraftChanged),
         (Hook::Key, ComposerKind::Key),
         (Hook::Opening, ComposerKind::Reply),
      ]
      .into_iter()
      .filter_map(|(hook, kind)| {
         listen(hook.into(), Surface::Composer.name(), kind.name(), "null")
            .map_err(|err| write(Level::Info, &format!("no {}: {}", kind.name(), err.name())))
            .ok()
      })
      .collect();
      STATE.with_borrow_mut(|state| {
         state._keys = keys;
         state._hooks = hooks;
         state._requests = requests;
         state._draft = draft;
      });
      if let Err(err) = load().await {
         write(Level::Warn, &format!("reading cached messages: {err}"));
      }
      Ok(())
   }

   async fn ui_event(tag: Hook, event: UiEvent, _place: Place) {
      if !matches!(event, UiEvent::Press) {
         return;
      }
      match tag {
         Hook::ReplyUp => go(true, Gesture::Reply).await,
         Hook::ReplyDown => go(false, Gesture::Reply).await,
         Hook::EditUp => go(true, Gesture::Edit).await,
         Hook::EditDown => go(false, Gesture::Edit).await,
         _ => {},
      }
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      let json = payload.json();
      match tag {
         Hook::Added => remember(&json),
         // Discord closes the edit of a message once it is saved.
         Hook::Edited => {
            if let (Some(channel), Some(id)) = (number(&json, "channel_id"), payload.id()) {
               reworded(channel, id, &json);
            }
            let saved = json
               .get("edited_timestamp")
               .is_some_and(|at| at.text().is_some());
            STATE.with_borrow_mut(|state| {
               if saved && state.editing.is_some() && state.editing == payload.id() {
                  state.editing = None;
               }
            });
         },
         Hook::Removed => {
            let Some(channel) = number(&json, "channel_id") else {
               return;
            };
            let ids = json.get("ids").map(|ids| ids.items()).unwrap_or_default();
            let ids = ids
               .iter()
               .filter_map(Value::unsigned)
               .chain(number(&json, "id"));
            STATE.with_borrow_mut(|state| {
               for id in ids {
                  state.kept.remove(&(channel, id));
               }
            });
         },
         _ => {},
      }
   }

   async fn discord_response(_tag: Hook, _request: Request, status: u16, body: &Body) {
      if !(200..300).contains(&status) {
         return;
      }
      for message in body.messages() {
         remember(&message.json());
      }
   }

   fn discord_request(_tag: Hook, _request: Request, body: &Body) -> RequestVerdict {
      let disabled = Options::load().should_mention == Mention::Disabled;
      for message in body.messages() {
         let Some(answered) = message.reply_to() else {
            continue;
         };
         let ours = STATE.with_borrow_mut(|state| {
            let all = state.opened.len();
            state.opened.retain(|&opened| opened != answered);
            // Discord closes the reply as it is sent.
            if state.replying == Some(answered) {
               state.replying = None;
               state.opening = None;
            }
            state.opened.len() != all
         });
         if ours && disabled && message.reply_ping() {
            let _ = message.set_reply_ping(false);
         }
      }
      RequestVerdict::Keep
   }

   fn surface_filter(tag: Hook, _area: String, _kind: String, payload: String) -> Option<String> {
      if tag == Hook::Opening {
         return answer(&payload);
      }
      if tag == Hook::Key && payload.contains(r#""key":"escape""#) {
         STATE.with_borrow_mut(|state| {
            state.editing = None;
            state.presses += 1;
         });
      }
      None
   }

   async fn surface_event(tag: Hook, _area: String, _kind: String, payload: String) {
      if tag == Hook::Draft {
         left(&payload);
         follow(&payload);
      }
   }
}
