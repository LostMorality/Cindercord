use std::cell::RefCell;

use exports::sunbird::plugin::rewrite_handler;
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
   host::now,
   json::Value,
   log::{
      Level,
      write,
   },
   rewrite::{
      enqueue,
      intercept,
   },
   storage,
   stores::{
      Cell,
      sql,
   },
   surfaces::call,
};
use sunbird_sdk::{
   Api,
   Event,
   PluginStoreOp,
   Surface,
};

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "applyToIgnored",
      title = "Also Hide Ignored Users",
      description = "Also hide messages from ignored users.",
      default = true
   )]
   apply_to_ignored:          bool,
   #[setting(
      key = "disableNotifications",
      title = "Disable Notifications",
      description = "Hide new message notifications for blocked users. Always true if \"Default \
                     Hide Users\" is enabled below and the user triggering the notification is \
                     not exempted in \"Override Users\".",
      default = false
   )]
   disable_notifications:     bool,
   #[setting(
      key = "allowAutoModMessages",
      title = "Allow Auto Mod Messages",
      description = "Allow messages sent by AutoMod to bypass filtering.",
      default = true
   )]
   allow_auto_mod_messages:   bool,
   #[setting(
      key = "hideBlockedUserReplies",
      title = "Hide Blocked User Replies",
      description = "Hide replies to blocked users.",
      default = false
   )]
   hide_blocked_user_replies: bool,
   #[setting(
      key = "defaultHideUsers",
      title = "Default Hide Users",
      description = "If enabled, messages from blocked users will be completely hidden and any \
                     messages from user IDs in the override list will be collapsed (default \
                     Discord behavior) instead. If disabled, messages from blocked users will be \
                     collapsed and any messages from user IDs in the override list will be \
                     completely hidden instead.",
      default = true
   )]
   default_hide_users:        bool,
   #[setting(
      key = "overrideUsers",
      title = "Override Users",
      description = "Comma separated list of user IDs which will be hidden or collapsed instead \
                     of the default behavior selected above.",
      default = ""
   )]
   override_users:            String,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   MessageCreate,
   MessageUpdate,
   RelationshipAdd,
   RelationshipUpdate,
   RelationshipRemove,
   RelationshipsGet,
   MessagesGet,
}

const REL_BLOCKED: u64 = 2;
/// The type of the alert AutoMod posts, whose author is who set it off.
const AUTO_MOD_ACTION: u64 = 24;
const CACHE_KEY: &str = "relationships";
const TOP_UP_PAGES: usize = 3;
const TOP_UP_BUDGET_MS: u64 = 2500;
const RETRY_MS: u64 = 5_000;
const RETRY_MAX_MS: u64 = 300_000;

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::new());
   static HOOKS: RefCell<Vec<Subscription>> = const { RefCell::new(Vec::new()) };
   static INTERCEPTORS: RefCell<Vec<Interceptor>> = const { RefCell::new(Vec::new()) };
}

/// What hides whom, as the settings have it.
struct Rules {
   options:   Options,
   overrides: Vec<String>,
}

/// What becomes of a message.
struct Fate {
   visible:    bool,
   /// Its author, or who it answers, is blocked or ignored.
   suppressed: bool,
}

impl Rules {
   fn load() -> Self {
      let options = Options::load();
      let overrides = options
         .override_users
         .split(',')
         .map(str::trim)
         .filter(|id| !id.is_empty())
         .map(str::to_owned)
         .collect();
      Self { options, overrides }
   }

   /// Whether `user`'s messages stay when they are blocked, as Discord's own
   /// collapsed group.
   fn collapses(&self, user: &str) -> bool {
      self.overrides.iter().any(|id| id == user) == self.options.default_hide_users
   }

   fn relates(&self, state: &State, user: &str) -> bool {
      state.blocked.iter().any(|id| id == user)
         || (self.options.apply_to_ignored && state.ignored.iter().any(|id| id == user))
   }

   /// Whether `message` is by, or a bot's answer to, someone blocked or
   /// ignored, and then whether it is hidden rather than collapsed.
   fn suppression(&self, state: &State, message: &Value) -> Option<bool> {
      let author = author_id(message)?;
      let bot = message
         .get("author")
         .and_then(|author| author.get("bot")?.boolean())
         .unwrap_or(false);
      let asked_by = ["interaction", "interaction_metadata"]
         .into_iter()
         .find_map(|key| snowflake_str(&message.get(key)?.get("user")?.get("id")?));
      let answered = bot
         .then(|| author_id(&message.get("referenced_message")?))
         .flatten();
      let people = [Some(author), asked_by, answered];
      let mut people = people.iter().flatten();
      people
         .clone()
         .any(|id| self.relates(state, id))
         .then(|| people.any(|id| !self.collapses(id)))
   }

   fn fate(&self, state: &State, message: &Value) -> Fate {
      let own = self.suppression(state, message);
      let kind = message.get("type").and_then(|kind| kind.unsigned());
      if kind == Some(AUTO_MOD_ACTION) && self.options.allow_auto_mod_messages {
         return Fate {
            visible:    true,
            suppressed: own.is_some(),
         };
      }
      let hidden = own.or_else(|| {
         self
            .options
            .hide_blocked_user_replies
            .then(|| self.suppression(state, &message.get("referenced_message")?))
            .flatten()
      });
      Fate {
         visible:    hidden != Some(true),
         suppressed: hidden.is_some(),
      }
   }

   fn shows(&self, message: &Value) -> bool {
      STATE.with_borrow(|state| self.fate(state, message).visible)
   }
}

#[derive(sunbird_sdk::ToJson)]
struct Cache {
   blocked: Vec<String>,
   ignored: Vec<String>,
}

#[derive(Clone, Copy)]
struct Retry {
   at:    u64,
   delay: u64,
}

struct State {
   blocked: Vec<String>,
   ignored: Vec<String>,
   retry:   Option<Retry>,
}

impl State {
   fn new() -> State {
      State {
         blocked: Vec::new(),
         ignored: Vec::new(),
         retry:   None,
      }
   }

   /// Everyone blocked or ignored whose messages the settings may hide.
   fn hidden(&self) -> Vec<String> {
      let mut ids = self.blocked.clone();
      if Options::load().apply_to_ignored {
         ids.extend(self.ignored.iter().cloned());
      }
      ids
   }

   fn apply_relationship(&mut self, rel: &Value) {
      let Some(id) = relationship_id(rel) else {
         return;
      };
      let blocked = rel.get("type").and_then(|v| v.unsigned()) == Some(REL_BLOCKED);
      self.blocked.retain(|existing| existing != &id);
      if blocked {
         self.blocked.push(id.clone());
      }
      let ignored = rel
         .get("user_ignored")
         .and_then(|v| v.boolean())
         .unwrap_or(false);
      self.ignored.retain(|existing| existing != &id);
      if ignored {
         self.ignored.push(id);
      }
   }

   fn remove_relationship(&mut self, rel: &Value) {
      let Some(id) = relationship_id(rel) else {
         return;
      };
      self.blocked.retain(|existing| existing != &id);
      self.ignored.retain(|existing| existing != &id);
   }

   fn replace_from_list(&mut self, list: &[Value]) {
      self.retry = None;
      self.blocked.clear();
      self.ignored.clear();
      for rel in list {
         self.apply_relationship(rel);
      }
      let _ = storage::set(
         CACHE_KEY,
         &Cache {
            blocked: self.blocked.clone(),
            ignored: self.ignored.clone(),
         }
         .to_json(),
      );
   }

   fn read_cache(&mut self) {
      let Some(cached) = storage::get(CACHE_KEY) else {
         return;
      };
      let Some(cached) = Value::parse(&cached) else {
         return;
      };
      if let Some(blocked) = cached.get("blocked") {
         for id in blocked.items() {
            if let Some(id) = id.text() {
               self.blocked.push(id);
            }
         }
      }
      if let Some(ignored) = cached.get("ignored") {
         for id in ignored.items() {
            if let Some(id) = id.text() {
               self.ignored.push(id);
            }
         }
      }
   }
}

fn snowflake_str(value: &Value) -> Option<String> {
   if value.kind() == sunbird::plugin::json::Kind::Text {
      return value.text();
   }
   value.unsigned().map(|id| id.to_string())
}

fn relationship_id(rel: &Value) -> Option<String> {
   snowflake_str(&rel.get("id")?).or_else(|| {
      rel.get("user")
         .and_then(|user| user.get("id"))
         .and_then(|id| snowflake_str(&id))
   })
}

fn author_id(message: &Value) -> Option<String> {
   message
      .get("author")
      .and_then(|author| author.get("id"))
      .and_then(|id| snowflake_str(&id))
}

fn text_id(text: &str) -> Option<String> {
   Value::parse(text).and_then(|v| v.get("id").and_then(|id| snowflake_str(&id)))
}

fn visible(list: &[Value]) -> Vec<String> {
   let rules = Rules::load();
   list
      .iter()
      .filter(|message| rules.shows(message))
      .map(|message| message.to_text())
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

fn query_value(query: &[(String, String)], key: &str) -> Option<String> {
   query
      .iter()
      .find(|(existing, _)| existing == key)
      .map(|(_, value)| value.clone())
}

/// Relationships as Phoenix stores them. Ignoring someone who is not a friend
/// leaves a type 0 entry that READY carries but `/users/@me/relationships`
/// leaves out, so the API alone never sees most ignored users.
async fn stored_relationships() -> Vec<Value> {
   let rows = match sql(
      "SELECT CAST(v AS TEXT) FROM relationships".to_owned(),
      Vec::new(),
   )
   .await
   {
      Ok(rows) => rows,
      Err(err) => {
         write(
            Level::Warn,
            &format!("reading Phoenix's relationships: {err}"),
         );
         return Vec::new();
      },
   };
   rows
      .rows
      .into_iter()
      .filter_map(|row| {
         match row.into_iter().next()? {
            Cell::Text(text) => Value::parse(&text),
            Cell::Blob(bytes) => Value::parse(&String::from_utf8(bytes).ok()?),
            _ => None,
         }
      })
      .collect()
}

/// Replaces the state with `fetched` plus the stored relationships it lacks.
async fn replace_relationships(fetched: Vec<Value>) {
   let mut list = fetched;
   for rel in stored_relationships().await {
      let id = relationship_id(&rel);
      if id.is_some() && !list.iter().any(|known| relationship_id(known) == id) {
         list.push(rel);
      }
   }
   STATE.with_borrow_mut(|state| state.replace_from_list(&list));
}

async fn load_relationships() -> Result<(), String> {
   let fetched = async {
      let response = sunbird::plugin::discord::get("/users/@me/relationships".to_owned()).await?;
      if !(200..300).contains(&response.status) {
         return Err(format!("relationships HTTP {}", response.status));
      }
      let Some(data) = Value::parse(&response.body) else {
         return Err("relationships JSON".to_owned());
      };
      if data.kind() != sunbird::plugin::json::Kind::Array {
         return Err("relationships is not a JSON array".to_owned());
      }
      Ok(data.items())
   }
   .await;
   match fetched {
      Ok(list) => {
         replace_relationships(list).await;
         Ok(())
      },
      Err(err) => {
         // Phoenix's store still knows them before the session is up.
         let stored = stored_relationships().await;
         if !stored.is_empty() {
            STATE.with_borrow_mut(|state| {
               let retry = state.retry;
               state.replace_from_list(&stored);
               state.retry = retry;
            });
         }
         Err(err)
      },
   }
}

/// Drops what Phoenix already holds by or for `users`, which the hooks never
/// saw: messages cached or drawn before the user was blocked or ignored, or
/// before the plugin started. Phoenix keeps each message under
/// `<channel>:<message>`.
async fn purge(users: Vec<String>) {
   if users.is_empty() {
      return;
   }
   let marks = (1..=users.len())
      .map(|index| format!("?{index}"))
      .collect::<Vec<_>>()
      .join(",");
   let people = [
      "author",
      "interaction.user",
      "interaction_metadata.user",
      "referenced_message.author",
   ];
   let matches = people
      .map(|path| {
         format!("CAST(json_extract(CAST(v AS TEXT), '$.{path}.id') AS TEXT) IN ({marks})")
      })
      .join(" OR ");
   let query = format!("SELECT k, CAST(v AS TEXT) FROM messages WHERE {matches}");
   let rows = match sql(query, users).await {
      Ok(rows) => rows,
      Err(err) => {
         write(Level::Warn, &format!("reading Phoenix's messages: {err}"));
         return;
      },
   };
   let rules = Rules::load();
   let mut dropped = 0;
   for row in rows.rows {
      let mut cells = row.into_iter().map(|cell| {
         match cell {
            Cell::Text(text) => Some(text),
            Cell::Blob(bytes) => Some(String::from_utf8_lossy(&bytes).into_owned()),
            _ => None,
         }
      });
      let (Some(Some(key)), Some(Some(message))) = (cells.next(), cells.next()) else {
         continue;
      };
      if Value::parse(&message).is_none_or(|message| rules.shows(&message)) {
         continue;
      }
      let Some((channel, message)) = key.split_once(':') else {
         continue;
      };
      let (Ok(channel), Ok(message)) = (channel.parse::<u64>(), message.parse::<u64>()) else {
         continue;
      };
      let delete = format!(r#"{{"id":"{message}","channel_id":"{channel}"}}"#);
      match enqueue(Event::MessageDelete.name(), &delete) {
         Ok(()) => dropped += 1,
         Err(err) => {
            write(Level::Warn, &format!("dropping a cached message: {err:?}"));
            return;
         },
      }
   }
   if dropped > 0 {
      write(Level::Info, &format!("dropped {dropped} cached messages"));
   }
}

async fn full_page(channel_path: &str, direction: &str, page: &[Value]) -> Option<Vec<String>> {
   let texts: Vec<String> = page.iter().map(|value| value.to_text()).collect();
   let started = now();
   let mut kept = visible(page);
   let mut raw: Vec<String> = texts;
   for _ in 0..TOP_UP_PAGES {
      if kept.len() >= page.len() {
         break;
      }
      if now() - started > TOP_UP_BUDGET_MS {
         return None;
      }
      let anchor = if direction == "before" {
         raw.last().and_then(|text| text_id(text))
      } else {
         raw.first().and_then(|text| text_id(text))
      };
      let anchor = anchor?;
      let response =
         sunbird::plugin::discord::get(format!("{channel_path}?limit=100&{direction}={anchor}"))
            .await
            .ok()?;
      if !(200..300).contains(&response.status) {
         return None;
      }
      let more = Value::parse(&response.body)?;
      if more.kind() != sunbird::plugin::json::Kind::Array {
         return None;
      }
      let more = more.items();
      raw = more.iter().map(|item| item.to_text()).collect();
      let more_visible = visible(&more);
      if direction == "before" {
         kept.extend(more_visible);
      } else {
         let mut next = more_visible;
         next.extend(kept);
         kept = next;
      }
      if raw.len() < 100 {
         break;
      }
   }
   if kept.len() < page.len() && raw.len() == 100 {
      return None;
   }
   if direction == "before" {
      kept.truncate(page.len());
   } else {
      let start = kept.len().saturating_sub(page.len());
      kept = kept[start..].to_vec();
   }
   Some(kept)
}

/// Lets plugins that go through messages, like QuickReply, skip those of
/// ignored people as this one does.
fn share(options: &Options) {
   let _ = call(
      Surface::PluginStore.name(),
      PluginStoreOp::Share.name(),
      &format!(
         "{{\"key\":\"applyToIgnored\",\"value\":{}}}",
         options.apply_to_ignored
      ),
   );
}

struct NoBlockedMessages;

#[sunbird_sdk::plugin(
   grants: [rewrite, discord_write, surfaces],
   description: "Hide all blocked/ignored messages from chat completely.",
   version: "1.3.1",
   min_sunbird: "2027.01.02.0130",
   author: "Nachtasyl",
   restart: true,
   tags: Hook,
   settings: Options,
)]
impl Plugin for NoBlockedMessages {
   async fn init() -> Result<(), String> {
      share(&Options::load());
      STATE.with_borrow_mut(|state| state.read_cache());
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let mut hooks = Vec::new();
      hooks.push(intercept(
         Hook::MessageCreate.into(),
         Event::MessageCreate.name(),
         all,
      )?);
      hooks.push(intercept(
         Hook::MessageUpdate.into(),
         Event::MessageUpdate.name(),
         all,
      )?);
      for (tag, name) in [
         (Hook::RelationshipAdd, Event::RelationshipAdd.name()),
         (Hook::RelationshipUpdate, Event::RelationshipUpdate.name()),
         (Hook::RelationshipRemove, Event::RelationshipRemove.name()),
      ] {
         hooks.push(subscribe(tag.into(), name, all)?);
      }
      HOOKS.set(hooks);
      let interceptors = vec![
         intercept_responses(Hook::RelationshipsGet.into(), &Route {
            method:   Some(Method::Get),
            endpoint: Api::Relationships.into(),
         }),
         intercept_responses(Hook::MessagesGet.into(), &Route {
            method:   Some(Method::Get),
            endpoint: Api::Messages.into(),
         }),
      ];
      INTERCEPTORS.set(interceptors);
      if let Err(err) = load_relationships().await {
         write(Level::Warn, &format!("loading relationships: {err}"));
         STATE.with_borrow_mut(|state| {
            state.retry = Some(Retry {
               at:    0,
               delay: RETRY_MS,
            });
         });
      }
      purge(STATE.with(|state| state.borrow().hidden())).await;
      Ok(())
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      share(&options);
      purge(STATE.with(|state| state.borrow().hidden())).await;
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      let json = payload.json();
      let was = STATE.with(|state| state.borrow().hidden());
      match tag {
         Hook::RelationshipAdd | Hook::RelationshipUpdate => {
            STATE.with_borrow_mut(|state| state.apply_relationship(&json));
         },
         Hook::RelationshipRemove => {
            STATE.with_borrow_mut(|state| state.remove_relationship(&json));
         },
         _ => return,
      }
      let mut now = STATE.with(|state| state.borrow().hidden());
      now.retain(|id| !was.contains(id));
      purge(now).await;
   }

   fn rewrite(tag: Hook, payload: &Payload) -> rewrite_handler::Verdict {
      let json = payload.json();
      if !matches!(tag, Hook::MessageCreate | Hook::MessageUpdate) {
         return rewrite_handler::Verdict::Keep;
      }
      let rules = Rules::load();
      let fate = STATE.with_borrow(|state| rules.fate(state, &json));
      // A collapsed message without its notification never reaches the open
      // chat either, as in Equicord.
      let muted =
         tag == Hook::MessageCreate && fate.suppressed && rules.options.disable_notifications;
      if fate.visible && !muted {
         rewrite_handler::Verdict::Keep
      } else {
         rewrite_handler::Verdict::Drop
      }
   }

   async fn discord_rewrite_response(
      tag: Hook,
      request: Request,
      status: u16,
      body: &sunbird::plugin::entities::Body,
   ) -> Option<Response> {
      if tag == Hook::RelationshipsGet {
         if !(200..300).contains(&status) {
            return None;
         }
         let text = body.text()?;
         let data = Value::parse(&text)?;
         if data.kind() == sunbird::plugin::json::Kind::Array {
            replace_relationships(data.items()).await;
         }
         return None;
      }
      if tag != Hook::MessagesGet {
         return None;
      }
      let due = STATE.with_borrow_mut(|state| {
         let retry = state.retry.filter(|retry| now() >= retry.at)?;
         state.retry = Some(Retry {
            at:    now() + retry.delay,
            delay: (retry.delay * 2).min(RETRY_MAX_MS),
         });
         Some(())
      });
      if due.is_some()
         && let Err(err) = load_relationships().await
      {
         write(Level::Warn, &format!("loading relationships: {err}"));
      }
      if !(200..300).contains(&status) {
         return None;
      }
      let text = body.text()?;
      let list = Value::parse(&text)?;
      if list.kind() != sunbird::plugin::json::Kind::Array {
         return None;
      }
      let list = list.items();
      let kept = visible(&list);
      if kept.len() == list.len() {
         return None;
      }
      let query = &request.query;
      let limit = query_value(query, "limit")
         .and_then(|value| value.parse::<usize>().ok())
         .unwrap_or(50);
      let refill = match request.channel {
         Some(channel) if list.len() >= limit && query_value(query, "around").is_none() => {
            let channel_path = format!("/channels/{channel}/messages");
            let direction = if query_value(query, "after").is_some() {
               "after"
            } else {
               "before"
            };
            full_page(&channel_path, direction, &list).await
         },
         _ => None,
      };
      Some(Response {
         status,
         body: to_array_text(&refill.unwrap_or(kept)),
      })
   }
}
