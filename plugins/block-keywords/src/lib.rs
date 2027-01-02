mod helper;

use std::{
   cell::RefCell,
   collections::{
      HashSet,
      VecDeque,
   },
};

use exports::sunbird::plugin::{
   rewrite_handler,
   ui_handler::Event as UiEvent,
};
use sunbird::plugin::{
   discord::{
      Interceptor,
      Method,
      Request,
      Response,
      Route,
   },
   discord_write::intercept_responses,
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      current_user,
      now,
   },
   json::{
      Kind,
      Value,
   },
   log::{
      Level,
      write as log_write,
   },
   regex::{
      Pattern,
      PatternFlags,
   },
   rewrite::intercept,
   surfaces::call,
   settings::{
      self,
      Field,
      FieldKind,
      Kind as SettingKind,
   },
   types::Place,
   ui::{
      MessageFold,
      add_message_fold,
   },
};
use sunbird_sdk::{
   Api,
   Event,
   PluginStoreOp,
   Surface,
};

const OWN_MESSAGES_MAX: usize = 512;
/// How many blocked messages stay folded, the oldest going first.
const FOLDED_MAX: usize = 16_384;
const BLOCKED_WORDS: &str = "blockedWords";
const REGEX_HELPER: &str = "regexHelper";
const TOP_UP_PAGES: usize = 3;
const TOP_UP_BUDGET_MS: u64 = 2500;

#[derive(Clone, sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "blockedWords",
      title = "Blocked Words",
      description = "Comma-separated list of words to block",
      default = ""
   )]
   blocked_words:           String,
   #[setting(
      key = "useRegex",
      title = "Use Regex",
      description = "Use each value as a regular expression when checking message content \
                     (advanced)",
      default = false
   )]
   use_regex:               bool,
   #[setting(
      key = "caseSensitive",
      title = "Case Sensitive",
      description = "Whether to use a case sensitive search or not",
      default = false
   )]
   case_sensitive:          bool,
   #[setting(
      key = "ignoreBlockedMessages",
      title = "Ignore Blocked Messages",
      description = "Completely ignores (recent) new messages bar",
      default = true
   )]
   ignore_blocked_messages: bool,
}

/// Puts the settings page up, with the Regex Helper only while the words are
/// regular expressions: its card, or a button for its dialog where the page
/// takes none.
fn define_page(options: &Options) {
   let mut specs = Options::specs()
      .into_iter()
      .map(|spec| {
         Field {
            key:         spec.key,
            title:       spec.title,
            description: spec.description,
            kind:        FieldKind::Basic(spec.kind),
         }
      })
      .collect::<Vec<_>>();
   if options.use_regex {
      let after = specs
         .iter()
         .position(|spec| spec.key == "useRegex")
         .map_or(specs.len(), |at| at + 1);
      let embedded = helper::embed(REGEX_HELPER, options).is_ok();
      specs.insert(after, Field {
         key:         REGEX_HELPER.to_owned(),
         title:       "Regex Helper".to_owned(),
         description: Some("Test your regular expressions against a sample input".to_owned()),
         kind:        if embedded {
            FieldKind::Notice(false)
         } else {
            FieldKind::Basic(SettingKind::Button(None))
         },
      });
   } else {
      helper::close();
   }
   settings::define_page(&specs);
}

/// The length of the `[..]`, `{n,m}` or `{,m}` that `text` starts with, whose
/// commas split nothing.
fn protected(text: &str) -> Option<usize> {
   if text.starts_with('[') {
      return text.find(']').map(|end| end + 1);
   }
   let inner = text.strip_prefix('{')?;
   let end = inner.find('}')?;
   let (low, high) = inner[..end].split_once(',')?;
   let digits = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
   (digits(low) && digits(high) && !(low.is_empty() && high.is_empty())).then_some(end + 2)
}

/// The words or patterns in `input`, which commas split.
fn split_patterns(input: &str) -> Vec<String> {
   let mut parts = vec![String::new()];
   let mut at = 0;
   while let Some(letter) = input[at..].chars().next() {
      let length = protected(&input[at..]).unwrap_or(letter.len_utf8());
      if letter == ',' {
         parts.push(String::new());
      } else if let Some(part) = parts.last_mut() {
         part.push_str(&input[at..at + length]);
      }
      at += length;
   }
   parts
      .iter()
      .map(|part| part.trim())
      .filter(|part| !part.is_empty())
      .map(str::to_owned)
      .collect()
}

/// The words or patterns the user blocks. An older version took one to a line,
/// a regular expression with all its commas.
fn entries(options: &Options) -> Vec<String> {
   let words = &options.blocked_words;
   if options.use_regex && words.contains('\n') {
      return words
         .lines()
         .map(str::trim)
         .filter(|line| !line.is_empty())
         .map(str::to_owned)
         .collect();
   }
   words.lines().flat_map(split_patterns).collect()
}

/// Writes a list with one word to a line as the commas of today, where that
/// reads the same.
fn move_old(options: &mut Options) {
   if !options.blocked_words.contains('\n') {
      return;
   }
   let known = entries(options);
   let joined = known.join(", ");
   if split_patterns(&joined) == known
      && settings::set(BLOCKED_WORDS, &settings::Value::Text(joined.clone()))
   {
      options.blocked_words = joined;
   }
}

#[derive(sunbird_sdk::ToJson)]
struct Shared {
   /// Regular expressions, whatever the user wrote.
   sources:     Vec<String>,
   #[json(rename = "ignoreCase")]
   ignore_case: bool,
   unicode:     bool,
}

/// Lets plugins that go through messages, like QuickReply, skip those with a
/// blocked word, unless "Ignore Blocked Messages" is off.
fn share(options: &Options) {
   let value = options.ignore_blocked_messages.then(|| {
      Shared {
         sources:     entries(options)
            .iter()
            .map(|entry| Matcher::source(entry, options.use_regex))
            .collect(),
         ignore_case: !options.case_sensitive,
         unicode:     !options.use_regex,
      }
      .to_json()
   });
   let _ = call(
      Surface::PluginStore.name(),
      PluginStoreOp::Share.name(),
      &format!(
         "{{\"key\":\"blocked\",\"value\":{}}}",
         value.as_deref().unwrap_or("null")
      ),
   );
}

struct Matcher {
   pattern: Pattern,
}

impl Matcher {
   fn source(entry: &str, use_regex: bool) -> String {
      if use_regex {
         return entry.to_owned();
      }
      let escaped = escape_literal(entry);
      format!(r"(?<![\p{{L}}\p{{N}}_]){escaped}(?![\p{{L}}\p{{N}}_])")
   }

   fn compile(entry: &str, use_regex: bool, case_sensitive: bool) -> Result<Self, String> {
      let case_flags = if case_sensitive {
         PatternFlags::empty()
      } else {
         PatternFlags::IGNORE_CASE
      };
      // Unicode mode is required for \p{L} and \p{N} in literal token boundaries.
      let flags = if use_regex {
         case_flags
      } else {
         case_flags | PatternFlags::UNICODE
      };
      let pattern = Pattern::parse(&Self::source(entry, use_regex), flags)?;
      Ok(Self { pattern })
   }

   fn is_match(&self, haystack: &str) -> bool {
      !self.pattern.find(haystack).is_empty()
   }
}

struct State {
   options:               Options,
   matchers:              Vec<Matcher>,
   /// Every logged-in account seen via `current_user()` or `READY`, so own
   /// messages are never dropped when multiple accounts share one client.
   known_self_ids:        HashSet<u64>,
   own_messages:          VecDeque<u64>,
   _subscriptions:        Vec<Subscription>,
   _response_interceptor: Option<Interceptor>,
   /// Draws the blocked messages as Discord draws those of blocked users, where
   /// the client can. Elsewhere they never reach it.
   fold:                  Option<MessageFold>,
   folded:                VecDeque<u64>,
}

/// Where a message holds a blocked word.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Found {
   Content,
   Embed,
}

impl State {
   fn new(
      options: Options,
      subscriptions: Vec<Subscription>,
      response_interceptor: Interceptor,
   ) -> Self {
      let mut known_self_ids = HashSet::new();
      if let Some(id) = current_user() {
         known_self_ids.insert(id);
      }
      let mut state = Self {
         options,
         matchers: Vec::new(),
         known_self_ids,
         own_messages: VecDeque::new(),
         _subscriptions: subscriptions,
         _response_interceptor: Some(response_interceptor),
         fold: add_message_fold("{count} blocked message", "{count} blocked messages").ok(),
         folded: VecDeque::new(),
      };
      state.rebuild_matchers();
      state
   }

   fn refresh_self_ids(&mut self) -> bool {
      if let Some(id) = current_user() {
         self.known_self_ids.insert(id);
      }
      !self.known_self_ids.is_empty()
   }

   fn remember_own_message(&mut self, id: u64) {
      if self.own_messages.contains(&id) {
         return;
      }
      if self.own_messages.len() >= OWN_MESSAGES_MAX {
         self.own_messages.pop_front();
      }
      self.own_messages.push_back(id);
   }

   fn rebuild_matchers(&mut self) {
      let (use_regex, case_sensitive) = (self.options.use_regex, self.options.case_sensitive);
      self.matchers = entries(&self.options)
         .iter()
         .filter_map(|entry| {
            Matcher::compile(entry, use_regex, case_sensitive)
               .inspect_err(|err| {
                  log(Level::Warn, &format!("Invalid pattern \"{entry}\": {err}"));
               })
               .ok()
         })
         .collect();
   }

   /// Folds `messages` with those before them.
   fn fold(&mut self, messages: impl IntoIterator<Item = u64>) {
      let count = self.folded.len();
      for id in messages {
         if !self.folded.contains(&id) {
            self.folded.push_back(id);
         }
      }
      if self.folded.len() == count {
         return;
      }
      while self.folded.len() > FOLDED_MAX {
         self.folded.pop_front();
      }
      if let Some(fold) = &self.fold {
         fold.update(&Vec::from(self.folded.clone()));
      }
   }

   fn blocked_word(&mut self, message: &Value) -> Option<Found> {
      // Pass messages through until identity is known so own messages are never hidden.
      if !self.refresh_self_ids() {
         return None;
      }

      let msg_id = message_id(message);
      match message_author_id(message) {
         Some(author) if self.known_self_ids.contains(&author) => {
            if let Some(id) = msg_id {
               self.remember_own_message(id);
            }
            return None;
         },
         None => {
            // Embed-only MESSAGE_UPDATE frames omit `author`.
            if msg_id.is_some_and(|id| self.own_messages.contains(&id)) {
               return None;
            }
         },
         Some(_) => {},
      }

      if self.matchers.is_empty() {
         return None;
      }

      let hit = |text: Option<Value>| {
         text
            .and_then(|text| text.text())
            .is_some_and(|text| self.matchers.iter().any(|matcher| matcher.is_match(&text)))
      };
      if hit(message.get("content")) {
         return Some(Found::Content);
      }
      message
         .get("embeds")?
         .items()
         .iter()
         .any(|embed| hit(embed.get("description")) || hit(embed.get("title")))
         .then_some(Found::Embed)
   }
}

thread_local! {
   static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn log(level: Level, message: &str) {
   log_write(level, &format!("[Block Keywords] {message}"));
}

fn add_self_id(user_id: u64) {
   STATE.with_borrow_mut(|state| {
      if let Some(state) = state.as_mut() {
         state.known_self_ids.insert(user_id);
      }
   });
}

fn escape_literal(text: &str) -> String {
   let mut out = String::with_capacity(text.len() * 2);
   for ch in text.chars() {
      if "\\^$.*+?()[]{}|".contains(ch) {
         out.push('\\');
      }
      out.push(ch);
   }
   out
}

fn message_id(message: &Value) -> Option<u64> {
   message.get("id").and_then(|id| id.unsigned())
}

fn message_author_id(message: &Value) -> Option<u64> {
   message
      .get("author")
      .and_then(|author| author.get("id"))
      .and_then(|id| id.unsigned())
}

fn blocked_word(message: &Value) -> Option<Found> {
   STATE.with_borrow_mut(|state| state.as_mut()?.blocked_word(message))
}

fn visible(list: &[Value]) -> Vec<String> {
   list
      .iter()
      .filter(|message| blocked_word(message).is_none())
      .map(Value::to_text)
      .collect()
}

fn to_array_text(items: &[String]) -> String {
   let mut out = String::from("[");
   for (index, item) in items.iter().enumerate() {
      if index > 0 {
         out.push(',');
      }
      out.push_str(item);
   }
   out.push(']');
   out
}

fn query_value<'a>(query: &'a [(String, String)], key: &str) -> Option<&'a str> {
   query
      .iter()
      .find(|(existing, _)| existing == key)
      .map(|(_, value)| value.as_str())
}

async fn full_page(
   channel_path: &str,
   direction: &str,
   page_len: usize,
   mut anchor: Option<u64>,
   mut kept: Vec<String>,
) -> Option<Vec<String>> {
   let started = now();
   let mut last_raw_len = page_len;

   for _ in 0..TOP_UP_PAGES {
      if kept.len() >= page_len {
         break;
      }
      if now().saturating_sub(started) > TOP_UP_BUDGET_MS {
         return None;
      }
      let next_anchor = anchor?;
      let response =
         sunbird::plugin::discord::get(format!("{channel_path}?limit=100&{direction}={next_anchor}"))
            .await
            .ok()?;
      if !(200..300).contains(&response.status) {
         return None;
      }
      let more = Value::parse(&response.body)?;
      if more.kind() != Kind::Array {
         return None;
      }
      let items = more.items();
      last_raw_len = items.len();
      anchor = if direction == "before" {
         items.last().and_then(message_id)
      } else {
         items.first().and_then(message_id)
      };
      let more_visible = visible(&items);
      if direction == "before" {
         kept.extend(more_visible);
      } else {
         let mut next = more_visible;
         next.extend(kept);
         kept = next;
      }
      if last_raw_len < 100 {
         break;
      }
   }

   if kept.len() < page_len && last_raw_len == 100 {
      return None;
   }
   if direction == "before" {
      kept.truncate(page_len);
   } else {
      let start = kept.len().saturating_sub(page_len);
      kept = kept[start..].to_vec();
   }
   Some(kept)
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   MessageCreate,
   MessageUpdate,
   Ready,
   MessagesGet,
   Helper,
   TestInput,
}

struct BlockKeywords;

#[sunbird_sdk::plugin(
   tags: Hook,
   settings: Options,
   grants: [rewrite, discord_write, surfaces],
   description: "Blocks messages containing specific user-defined keywords, as if the user sending them was blocked.",
   version: "1.1.2",
   author: "Toxin.Zero",
   min_sunbird: "2027.01.02.0130",
   restart: true,
)]
impl Plugin for BlockKeywords {
   async fn init() -> Result<(), String> {
      let mut options = Options::load();
      move_old(&mut options);
      define_page(&options);
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };

      let mut subscriptions = vec![
         intercept(Hook::MessageCreate.into(), Event::MessageCreate.name(), all)?,
         intercept(Hook::MessageUpdate.into(), Event::MessageUpdate.name(), all)?,
      ];
      // READY is absent from the mobile 356207 registry; treat it as best-effort.
      subscriptions.extend(subscribe(Hook::Ready.into(), Event::Ready.name(), all).ok());

      let response_interceptor = intercept_responses(Hook::MessagesGet.into(), &Route {
         method:   Some(Method::Get),
         endpoint: Api::Messages.into(),
      });

      share(&options);
      STATE.set(Some(State::new(
         options,
         subscriptions,
         response_interceptor,
      )));
      Ok(())
   }

   fn rewrite(tag: Hook, payload: &Payload) -> rewrite_handler::Verdict {
      if !matches!(tag, Hook::MessageCreate | Hook::MessageUpdate) {
         return rewrite_handler::Verdict::Keep;
      }

      let message = payload.json();
      STATE.with_borrow_mut(|state| {
         let Some(state) = state.as_mut() else {
            return rewrite_handler::Verdict::Keep;
         };
         let Some(found) = state.blocked_word(&message) else {
            return rewrite_handler::Verdict::Keep;
         };
         let ignored = tag == Hook::MessageCreate
            && found == Found::Content
            && state.options.ignore_blocked_messages;
         if ignored || state.fold.is_none() {
            return rewrite_handler::Verdict::Drop;
         }
         state.fold(message_id(&message));
         rewrite_handler::Verdict::Keep
      })
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      if tag != Hook::Ready {
         return;
      }

      let user_id = payload
         .json()
         .get("user")
         .and_then(|user| user.get("id"))
         .and_then(|id| id.unsigned());
      if let Some(user_id) = user_id {
         add_self_id(user_id);
      }
   }

   async fn discord_rewrite_response(
      tag: Hook,
      request: Request,
      status: u16,
      body: &sunbird::plugin::entities::Body,
   ) -> Option<Response> {
      if tag != Hook::MessagesGet || !(200..300).contains(&status) {
         return None;
      }

      let list = body.json()?;
      if list.kind() != Kind::Array {
         return None;
      }
      let list = list.items();
      let folds = STATE.with_borrow_mut(|state| {
         let Some(state) = state.as_mut().filter(|state| state.fold.is_some()) else {
            return false;
         };
         let blocked = list
            .iter()
            .filter(|message| state.blocked_word(message).is_some())
            .filter_map(message_id)
            .collect::<Vec<_>>();
         state.fold(blocked);
         true
      });
      if folds {
         return None;
      }
      let kept = visible(&list);
      if kept.len() == list.len() {
         return None;
      }

      let page_len = list.len();
      let query = &request.query;
      let limit = query_value(query, "limit")
         .and_then(|value| value.parse::<usize>().ok())
         .unwrap_or(50);
      let refill = match request.channel {
         Some(channel) if page_len >= limit && query_value(query, "around").is_none() => {
            let channel_path = format!("/channels/{channel}/messages");
            let direction = if query_value(query, "after").is_some() {
               "after"
            } else {
               "before"
            };
            let anchor = if direction == "before" {
               list.last().and_then(message_id)
            } else {
               list.first().and_then(message_id)
            };
            drop(list);
            full_page(&channel_path, direction, page_len, anchor, kept.clone()).await
         },
         _ => None,
      };

      Some(Response {
         status,
         body: to_array_text(&refill.unwrap_or(kept)),
      })
   }

   async fn setting_changed(key: OptionsKey, options: Options) {
      if key == OptionsKey::UseRegex {
         define_page(&options);
      }
      helper::redraw(&options);
      share(&options);
      STATE.with_borrow_mut(|state| {
         if let Some(state) = state.as_mut() {
            state.options = options;
            state.rebuild_matchers();
         }
      });
   }
   async fn setting_pressed(key: String) {
      if key == REGEX_HELPER
         && let Err(err) = helper::open(&Options::load())
      {
         log(Level::Warn, &format!("no dialog: {}", err.name()));
      }
   }

   async fn ui_event(tag: Hook, event: UiEvent, _place: Place) {
      match (tag, event) {
         (Hook::TestInput, UiEvent::Input(text)) => helper::test(text, &Options::load()),
         (Hook::Helper, UiEvent::Dismissed) => helper::close(),
         _ => {},
      }
   }
}
