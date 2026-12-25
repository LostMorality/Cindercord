use std::{
   cell::RefCell,
   collections::HashMap,
};

use exports::sunbird::plugin::{
   discord_write_handler::RequestVerdict,
   rewrite_handler::Verdict,
};
use sunbird::plugin::{
   discord::{
      Endpoint,
      Interceptor,
      Method,
      Pattern,
      Request,
      Response,
      Route,
   },
   discord_write::{
      intercept_requests,
      intercept_responses,
   },
   entities::Body,
   gateway::{
      Filter,
      GatewayError,
      Payload,
      Subscription,
   },
   host::{
      current_user,
      defer,
   },
   json::{
      Kind,
      Value,
   },
   log::{
      Level,
      write,
   },
   rewrite::{
      Destination,
      destination_for,
      enqueue,
      enqueue_for,
      intercept,
   },
   storage,
   stores::{
      Cell,
      sql,
   },
};
use sunbird_sdk::Event;

const FORUM: i64 = 15;
const MEDIA: i64 = 16;
const LAYOUT: &str = "default_forum_layout";
const SORT: &str = "default_sort_order";
const OVERWRITES: &str = "permission_overwrites";
/// The storage key of the servers' own defaults, which the client's cache
/// loses once it was handed ours.
const REAL: &str = "real";
/// The storage key that says Discord was last handed the servers' own
/// defaults, which its cache may not show yet.
const RETURNED: &str = "returned";
const CHANNEL_DELETE: &str = "CHANNEL_DELETE";

const FORUMS: &str = "SELECT k, CAST(v AS TEXT) FROM channels WHERE json_extract(CAST(v AS TEXT), \
                      '$.type') IN (15, 16)";

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Layout {
   #[choice(value = "1", label = "List")]
   List,
   #[choice(value = "2", label = "Gallery")]
   Gallery,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum SortOrder {
   #[choice(value = "0", label = "Recently Active")]
   RecentlyActive,
   #[choice(value = "1", label = "Date Posted")]
   DatePosted,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "defaultLayout",
      title = "Default Layout",
      description = "Which layout to use as default",
      default = Layout::List
   )]
   default_layout:     Layout,
   #[setting(
      key = "defaultSortOrder",
      title = "Default Sort Order",
      description = "Which sort order to use as default",
      default = SortOrder::RecentlyActive
   )]
   default_sort_order: SortOrder,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Gateway,
   Request,
   Response,
   Sync,
}

/// A forum's default layout and sort order in Discord's numbers.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Defaults {
   layout: Option<i64>,
   sort:   Option<i64>,
}

impl Defaults {
   const fn chosen(options: &Options) -> Self {
      Self {
         layout: Some(match options.default_layout {
            Layout::List => 1,
            Layout::Gallery => 2,
         }),
         sort:   Some(match options.default_sort_order {
            SortOrder::RecentlyActive => 0,
            SortOrder::DatePosted => 1,
         }),
      }
   }

   fn of(channel: &Value) -> Self {
      Self {
         layout: channel.get(LAYOUT).and_then(|layout| layout.integer()),
         sort:   channel.get(SORT).and_then(|sort| sort.integer()),
      }
   }

   fn put(self, channel: &Value) -> bool {
      channel.set(LAYOUT, &number(self.layout)) && channel.set(SORT, &number(self.sort))
   }
}

fn number(value: Option<i64>) -> String {
   value.map_or_else(|| "null".to_owned(), |value| value.to_string())
}

struct Forum {
   json:   String,
   guild:  Option<u64>,
   /// What the server set.
   real:   Defaults,
   /// What Discord was last handed.
   shown:  Defaults,
   /// The stores of the accounts it came for. Empty when that is unknown or
   /// there is just one account.
   stores: Vec<u64>,
}

impl Forum {
   /// Redraws `json`, in the accounts it came for alone where they are known,
   /// so no other account gets a channel it is not in.
   fn hand_over(&self, json: &str) -> Result<(), GatewayError> {
      let event = Event::ChannelUpdate.name();
      let Some(front) = current_user().filter(|_| !self.stores.is_empty()) else {
         return enqueue(event, json);
      };
      for &store in &self.stores {
         let target = Destination {
            front,
            store: Some(store),
         };
         enqueue_for(target, event, json)?;
      }
      Ok(())
   }
}

/// Puts the newer `last_message_id` of `cached` on `json`, which may be from
/// long before its forum's latest post.
fn freshen(json: &mut String, cached: &Value) {
   const LAST: &str = "last_message_id";
   let last = |channel: &Value| channel.get(LAST).and_then(|id| id.unsigned());
   if let Some(newer) = last(cached)
      && let Some(channel) = Value::parse(json)
      && last(&channel).is_none_or(|known| known < newer)
      && channel.set(LAST, &format!("\"{newer}\""))
   {
      *json = channel.to_text();
   }
}

#[derive(Default)]
struct State {
   want:          Defaults,
   forums:        HashMap<u64, Forum>,
   /// The store of each account whose session began while others were signed in.
   homes:         HashMap<u64, u64>,
   /// `real` and `shown` of every forum that was handed other defaults than
   /// its own, kept across restarts.
   saved:         HashMap<u64, [Defaults; 2]>,
   unsaved:       bool,
   /// Whether [`RETURNED`] was set when the plugin started.
   returned:      bool,
   subscriptions: Vec<Subscription>,
   interceptors:  Vec<Interceptor>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

fn forum_id(channel: &Value) -> Option<u64> {
   let kind = channel.get("type")?.integer()?;
   matches!(kind, FORUM | MEDIA)
      .then(|| channel.get("id")?.unsigned())
      .flatten()
}

fn guild_of(json: &Value) -> Option<u64> {
   json.get("guild_id").and_then(|id| id.unsigned())
}

impl State {
   fn remember(&mut self, id: u64, real: Defaults, shown: Defaults) {
      let changed = if real == shown {
         self.saved.remove(&id).is_some()
      } else {
         self.saved.insert(id, [real, shown]) != Some([real, shown])
      };
      self.unsaved |= changed;
   }

   /// Records a channel as Discord's servers sent it and puts the chosen
   /// defaults on it. `store` is the account's it came for, if known.
   fn visit(&mut self, channel: &Value, guild: Option<u64>, store: Option<u64>) {
      if channel.kind() != Kind::Object {
         return;
      }
      let Some(id) = forum_id(channel) else {
         return;
      };
      let real = Defaults::of(channel);
      let mut json = channel.to_text();
      if let Some(guild) = guild
         && guild_of(channel).is_none()
         && let Some(copy) = Value::parse(&json)
         && copy.set("guild_id", &format!("\"{guild}\""))
      {
         json = copy.to_text();
      }
      let shown = if self.want.put(channel) { self.want } else { real };
      self.remember(id, real, shown);
      let stores = match self.forums.remove(&id) {
         Some(known) if known.stores.is_empty() => Vec::new(),
         Some(mut known) => {
            if let Some(store) = store.filter(|store| !known.stores.contains(store)) {
               known.stores.push(store);
            }
            known.stores
         },
         None => store.into_iter().collect(),
      };
      self.forums.insert(id, Forum {
         json,
         guild: guild_of(channel).or(guild),
         real,
         shown,
         stores,
      });
   }

   fn visit_list(&mut self, list: Option<Value>, guild: Option<u64>, store: Option<u64>) {
      for channel in list.map(|list| list.items()).unwrap_or_default() {
         self.visit(&channel, guild, store);
      }
   }

   fn visit_guild(&mut self, guild: &Value, store: Option<u64>) {
      let id = guild.get("id").and_then(|id| id.unsigned());
      self.visit_list(guild.get("channels"), id, store);
      if let Some(updates) = guild.get("partial_updates") {
         self.visit_list(updates.get("channels"), id, store);
      }
   }

   /// Drops the forums a new session of `store` may no longer have. Those it
   /// still has come with READY or from the cache.
   fn restart(&mut self, store: Option<u64>) {
      let Some(store) = store else {
         self.forums.clear();
         return;
      };
      self.forums.retain(|_, forum| {
         let known = !forum.stores.is_empty();
         forum.stores.retain(|one| *one != store);
         !known || !forum.stores.is_empty()
      });
   }

   /// Records a forum from the client's cache, where its defaults are the ones
   /// Discord was last handed.
   fn seed(&mut self, id: u64, channel: &Value) {
      let home = current_user().and_then(|user| self.homes.get(&user).copied());
      let cached = Defaults::of(channel);
      if let Some(forum) = self.forums.get_mut(&id) {
         freshen(&mut forum.json, channel);
         if cached != self.want {
            forum.shown = cached;
            match home {
               Some(home) if forum.stores.is_empty() || forum.stores.contains(&home) => {},
               Some(home) => forum.stores.push(home),
               None => forum.stores.clear(),
            }
         }
         return;
      }
      let real = match self.saved.get(&id) {
         Some([real, shown]) if *shown == cached => *real,
         _ => cached,
      };
      if real.put(channel) {
         self.remember(id, real, cached);
         self.forums.insert(id, Forum {
            json: channel.to_text(),
            guild: guild_of(channel),
            real,
            shown: if self.returned { real } else { cached },
            stores: home.into_iter().collect(),
         });
      }
   }

   /// Hands Discord every forum that shows other defaults than the chosen ones.
   fn refresh(&mut self) {
      let want = self.want;
      let mut handed = Vec::new();
      for (&id, forum) in &mut self.forums {
         if forum.shown == want {
            continue;
         }
         let Some(copy) = Value::parse(&forum.json).filter(|copy| want.put(copy)) else {
            continue;
         };
         match forum.hand_over(&copy.to_text()) {
            Ok(()) => {
               forum.shown = want;
               handed.push((id, forum.real));
            },
            Err(err) => {
               write(
                  Level::Warn,
                  &format!("redrawing forum {id}: {}", err.name()),
               );
            },
         }
      }
      for (id, real) in handed {
         self.remember(id, real, want);
      }
   }

   /// Hands Discord every forum as its server sent it. `saved` stays, since a
   /// closing Discord takes nothing more and keeps ours in its cache.
   fn give_back(&mut self) {
      if self.forums.values().all(|forum| forum.shown == forum.real) {
         return;
      }
      // First, as time may run out on the way through many forums.
      if let Err(err) = storage::set(RETURNED, "true") {
         write(Level::Warn, &format!("saving that forums were given back: {err:?}"));
      }
      // Or it would change them again on their way.
      self.subscriptions.clear();
      for (id, forum) in &mut self.forums {
         if forum.shown == forum.real {
            continue;
         }
         let Some(copy) = Value::parse(&forum.json).filter(|copy| forum.real.put(copy)) else {
            continue;
         };
         match forum.hand_over(&copy.to_text()) {
            Ok(()) => forum.shown = forum.real,
            Err(err) => write(
               Level::Warn,
               &format!("giving back forum {id}: {}", err.name()),
            ),
         }
      }
   }

   fn save(&mut self) {
      if !self.unsaved {
         return;
      }
      let mut ids: Vec<&u64> = self.saved.keys().collect();
      ids.sort_unstable();
      let fields: Vec<String> = ids
         .into_iter()
         .map(|id| {
            let numbers: Vec<String> = self.saved[id]
               .iter()
               .flat_map(|one| [number(one.layout), number(one.sort)])
               .collect();
            format!("\"{id}\":[{}]", numbers.join(","))
         })
         .collect();
      match storage::set(REAL, &format!("{{{}}}", fields.join(","))) {
         Ok(()) => self.unsaved = false,
         Err(err) => {
            write(
               Level::Warn,
               &format!("saving the forums' own defaults: {err:?}"),
            );
         },
      }
   }
}

fn load_saved() -> HashMap<u64, [Defaults; 2]> {
   let Some(saved) = storage::get(REAL).and_then(|text| Value::parse(&text)) else {
      return HashMap::new();
   };
   saved
      .entries()
      .into_iter()
      .filter_map(|(id, numbers)| {
         let numbers: Vec<Option<i64>> = numbers.items().iter().map(Value::integer).collect();
         let [layout, sort, shown_layout, shown_sort] = numbers[..] else {
            return None;
         };
         Some((id.parse().ok()?, [
            Defaults { layout, sort },
            Defaults {
               layout: shown_layout,
               sort:   shown_sort,
            },
         ]))
      })
      .collect()
}

/// The keys and values `query` finds.
async fn rows(query: String) -> Result<Vec<(String, Value)>, String> {
   Ok(sql(query, Vec::new())
      .await?
      .rows
      .iter()
      .filter_map(|row| {
         match row.as_slice() {
            [Cell::Text(key), Cell::Text(json), ..] => Some((key.clone(), Value::parse(json)?)),
            _ => None,
         }
      })
      .collect())
}

/// What newer builds keep of the forums in `table` rather than on the channel
/// row, `None` where the build has no such table.
async fn apart(table: &str) -> Result<Option<HashMap<String, Value>>, String> {
   let keys = FORUMS.replacen("k, CAST(v AS TEXT)", "k", 1);
   match rows(format!(
      "SELECT k, CAST(v AS TEXT) FROM {table} WHERE k IN ({keys})"
   ))
   .await
   {
      Ok(found) => Ok(Some(found.into_iter().collect())),
      Err(err) if err.contains("no such table") => Ok(None),
      Err(err) => Err(err),
   }
}

/// Puts a row of `channel_overwrites` on its channel. `false` for a shape this
/// does not know, since a channel handed over without its permissions would
/// lose them.
fn put_overwrites(channel: &Value, stored: Option<&Value>) -> bool {
   let Some(stored) = stored else {
      return channel.set(OVERWRITES, "[]");
   };
   let list = stored.get(OVERWRITES);
   let list = list.as_ref().unwrap_or(stored);
   let items = match list.kind() {
      Kind::Array => list.items(),
      Kind::Object => list.entries().into_iter().map(|(_, item)| item).collect(),
      _ => return false,
   };
   let whole = |item: &Value| {
      ["id", "type", "allow", "deny"]
         .iter()
         .all(|key| item.get(key).is_some())
   };
   if !items.iter().all(whole) {
      return false;
   }
   let items: Vec<String> = items.iter().map(Value::to_text).collect();
   channel.set(OVERWRITES, &format!("[{}]", items.join(",")))
}

/// [`put_overwrites`] for a row of `channel_topics`.
fn put_topic(channel: &Value, stored: Option<&Value>) -> bool {
   let Some(stored) = stored else {
      return true;
   };
   let topic = stored.get("topic");
   let topic = topic.as_ref().unwrap_or(stored);
   matches!(topic.kind(), Kind::Text | Kind::Null) && channel.set("topic", &topic.to_text())
}

/// The forums in the client's cache, whole enough to hand back to Discord.
async fn cached() -> Result<Vec<(u64, Value)>, String> {
   let channels = rows(FORUMS.to_owned()).await?;
   if channels.is_empty() {
      return Ok(Vec::new());
   }
   let overwrites = apart("channel_overwrites").await?;
   let topics = apart("channel_topics").await?;
   Ok(channels
      .into_iter()
      .filter_map(|(key, channel)| {
         let (guild, id) = key.split_once(':')?;
         let (guild, id) = (guild.parse::<u64>().ok()?, id.parse::<u64>().ok()?);
         let whole = channel.set("id", &format!("\"{id}\""))
            && channel.set("guild_id", &format!("\"{guild}\""))
            && overwrites.as_ref().is_none_or(|stored| {
               channel.get(OVERWRITES).is_some() || put_overwrites(&channel, stored.get(&key))
            })
            && topics.as_ref().is_none_or(|stored| {
               channel.get("topic").is_some() || put_topic(&channel, stored.get(&key))
            });
         if !whole {
            write(
               Level::Info,
               &format!("forum {id} waits for its next update"),
            );
         }
         whole.then_some((id, channel))
      })
      .collect())
}

/// Brings every forum the client knows to the chosen defaults. READY leaves out
/// the channels its cache already has, so those come from there.
async fn sync() {
   let found = cached().await.unwrap_or_else(|err| {
      write(Level::Info, &format!("cached forums not read: {err}"));
      Vec::new()
   });
   STATE.with_borrow_mut(|state| {
      for (id, channel) in &found {
         state.seed(*id, channel);
      }
      state.refresh();
      state.save();
      state.returned = false;
   });
}

/// The channel a `/channels/{id}` path names, without sub-paths.
fn channel_of(path: &str) -> Option<u64> {
   path
      .strip_prefix("/channels/")?
      .split('?')
      .next()?
      .trim_end_matches('/')
      .parse()
      .ok()
}

fn route(method: Option<Method>, prefix: &str, suffix: Option<&str>) -> Route {
   Route {
      method,
      endpoint: Endpoint::Path(Pattern {
         prefix: prefix.to_owned(),
         suffix: suffix.map(str::to_owned),
      }),
   }
}

struct OverrideForumDefaults;

#[sunbird_sdk::plugin(
   tags: Hook,
   settings: Options,
   grants: [rewrite, discord_write],
   description: "Allows you to override default forum layout/sort order. you can still change it on a per-channel basis",
   version: "1.0.0",
   min_sunbird: "2026.12.24.1700",
   author: "Inbestigator",
)]
impl Plugin for OverrideForumDefaults {
   async fn init() -> Result<(), String> {
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let mut subscriptions = Vec::new();
      for event in [
         Event::Ready.name(),
         Event::GuildCreate.name(),
         Event::ChannelCreate.name(),
         Event::ChannelUpdate.name(),
         Event::GuildDelete.name(),
         CHANNEL_DELETE,
      ] {
         match intercept(Hook::Gateway.into(), event, all) {
            Ok(subscription) => subscriptions.push(subscription),
            Err(err) if event.ends_with("_DELETE") => {
               write(Level::Info, &format!("no {event}: {}", err.name()));
            },
            Err(err) => return Err(format!("{event} is not hooked: {}", err.name())),
         }
      }
      let interceptors = vec![
         intercept_requests(
            Hook::Request.into(),
            &route(Some(Method::Patch), "/channels/", None),
         ),
         intercept_responses(
            Hook::Response.into(),
            &route(Some(Method::Patch), "/channels/", None),
         ),
         intercept_responses(
            Hook::Response.into(),
            &route(Some(Method::Get), "/channels/", None),
         ),
         intercept_responses(
            Hook::Response.into(),
            &route(None, "/guilds/", Some("/channels")),
         ),
      ];
      let want = Defaults::chosen(&Options::load());
      STATE.with_borrow_mut(|state| {
         state.want = want;
         state.saved = load_saved();
         state.returned = storage::get(RETURNED).is_some();
         state.subscriptions = subscriptions;
         state.interceptors = interceptors;
      });
      storage::delete(RETURNED);
      sync().await;
      Ok(())
   }

   fn stopping() {
      STATE.with_borrow_mut(State::give_back);
   }

   async fn deferred(tag: Hook, _id: u64) {
      if tag == Hook::Sync {
         sync().await;
      }
   }

   async fn account_switched(_user: u64) {
      sync().await;
   }

   fn rewrite(_tag: Hook, payload: &Payload) -> Verdict {
      let event = payload.event();
      let json = payload.json();
      let store = destination_for(Some(payload)).and_then(|target| target.store);
      STATE.with_borrow_mut(|state| {
         match event.as_str() {
            "READY" => {
               state.restart(store);
               if let Some(user) = json.get("user").and_then(|user| user.get("id")?.unsigned()) {
                  match store {
                     Some(store) => state.homes.insert(user, store),
                     None => state.homes.remove(&user),
                  };
               }
               for guild in json
                  .get("guilds")
                  .map(|guilds| guilds.items())
                  .unwrap_or_default()
               {
                  state.visit_guild(&guild, store);
               }
               defer(Hook::Sync.into(), 0);
            },
            "GUILD_CREATE" => state.visit_guild(&json, store),
            "GUILD_DELETE" => {
               // An outage keeps the server.
               if json.get("unavailable").and_then(|gone| gone.boolean()) != Some(true)
                  && let Some(id) = json.get("id").and_then(|id| id.unsigned())
               {
                  state.forums.retain(|_, forum| forum.guild != Some(id));
               }
            },
            CHANNEL_DELETE => {
               if let Some(id) = json.get("id").and_then(|id| id.unsigned()) {
                  state.forums.remove(&id);
                  state.unsaved |= state.saved.remove(&id).is_some();
               }
            },
            _ => state.visit(&json, None, store),
         }
         state.save();
      });
      Verdict::Keep
   }

   /// The channel's settings open with the defaults Discord was handed. Saving
   /// them unchanged must not make them the server's own.
   fn discord_request(_tag: Hook, request: Request, body: &Body) -> RequestVerdict {
      let Some((real, shown)) = channel_of(&request.path).and_then(|id| {
         STATE.with_borrow(|state| {
            state
               .forums
               .get(&id)
               .map(|forum| (forum.real, forum.shown))
               .or_else(|| state.saved.get(&id).map(|[real, shown]| (*real, *shown)))
         })
      }) else {
         return RequestVerdict::Keep;
      };
      let Some(json) = body.json() else {
         return RequestVerdict::Keep;
      };
      let sent = Defaults::of(&json);
      if sent.layout.is_some() && sent.layout == shown.layout && real.layout != shown.layout {
         json.remove(LAYOUT);
      }
      if sent.sort.is_some() && sent.sort == shown.sort && real.sort != shown.sort {
         json.remove(SORT);
      }
      RequestVerdict::Keep
   }

   async fn discord_rewrite_response(
      _tag: Hook,
      request: Request,
      status: u16,
      body: &Body,
   ) -> Option<Response> {
      if !(200..300).contains(&status) {
         return None;
      }
      let listed = request.path.starts_with("/guilds/");
      if !listed && channel_of(&request.path).is_none() {
         return None;
      }
      let json = body.json()?;
      STATE.with_borrow_mut(|state| {
         if json.kind() == Kind::Array {
            state.visit_list(Some(json), request.guild, None);
         } else {
            state.visit(&json, request.guild, None);
         }
         state.save();
      });
      None
   }

   async fn setting_changed(_key: OptionsKey, settings: Options) {
      let want = Defaults::chosen(&settings);
      STATE.with_borrow_mut(|state| state.want = want);
      sync().await;
   }
}
