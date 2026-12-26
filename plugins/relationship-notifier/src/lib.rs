use std::{
   cell::RefCell,
   collections::{
      BTreeMap,
      HashMap,
      HashSet,
   },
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
      observe,
   },
   discord_write::intercept_requests,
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
   json::Value,
   log::{
      Level,
      write,
   },
   settings::{
      Kind as SettingsKind,
      Spec,
      SwitchSpec,
      Value as SettingValue,
      define,
      get as get_setting,
      set as set_setting,
   },
   storage,
   stores::{
      Cell,
      Rows,
      sql,
   },
   surfaces::{
      Listener,
      call,
      listen,
   },
   ui::{
      PictureShape,
      notify,
      notify_picture,
      open_url,
   },
};
use sunbird_sdk::{
   Event,
   NoticesKind,
   NoticesOp,
   Surface,
   json_text,
};

const FRIEND: u64 = 1;
const INCOMING_REQUEST: u64 = 3;
const OUTGOING_REQUEST: u64 = 4;
const GROUP_DM: u64 = 3;
// A removal this soon after your own request to remove it is yours, not theirs.
const SELF_ACTION_MS: u64 = 20 * 1000;
const TITLE: &str = "Relationship Notifier";
/// Settings older versions kept under another key, with their key now.
const OLD_KEYS: [(&str, &str); 2] = [
   ("requests", "friendRequestCancels"),
   ("offline", "offlineRemovals"),
];
const MOVED: &str = "moved-settings";

#[derive(sunbird_sdk::Settings)]
struct Options {
   /// Where the client has no bar at the top of its window, the notification
   /// itself stays until it is closed.
   #[setting(
      key = "notices",
      title = "Notices",
      description = "Also show a notice at the top of your screen when removed (use this if you \
                     don't want to miss any notifications).",
      default = false
   )]
   notices:                bool,
   #[setting(
      key = "offlineRemovals",
      title = "Offline Removals",
      description = "Notify you when starting discord if you were removed while offline.",
      default = true
   )]
   offline_removals:       bool,
   #[setting(
      key = "friends",
      title = "Friends",
      description = "Notify when a friend removes you",
      default = true
   )]
   friends:                bool,
   #[setting(
      key = "friendRequestCancels",
      title = "Friend Request Cancels",
      description = "Notify when a friend request is cancelled",
      default = true
   )]
   friend_request_cancels: bool,
   #[setting(
      key = "servers",
      title = "Servers",
      description = "Notify when removed from a server",
      default = true
   )]
   servers:                bool,
   #[setting(
      key = "groups",
      title = "Groups",
      description = "Notify when removed from a group chat",
      default = true
   )]
   groups:                 bool,
   #[setting(
      key = "roles",
      title = "Roles",
      description = "Notify when a role is removed from you",
      default = true
   )]
   roles:                  bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
   Friend,
   Request,
   Server,
   Group,
}

impl Kind {
   /// What a removal says when it happens.
   fn live(self, name: &str) -> String {
      match self {
         Self::Friend => format!("{name} removed you as a friend."),
         Self::Request => format!("A friend request from {name} has been removed."),
         Self::Server => format!("You were removed from the server {name}."),
         Self::Group => format!("You were removed from the group {name}."),
      }
   }

   /// What one found when Discord starts says.
   fn offline(self, name: &str) -> String {
      match self {
         Self::Friend => format!("You are no longer friends with {name}."),
         Self::Request => format!("Friend request from {name} has been revoked."),
         Self::Server => format!("You are no longer in the server {name}."),
         Self::Group => format!("You are no longer in the group {name}."),
      }
   }

   const fn wanted(self, options: &Options) -> bool {
      match self {
         Self::Friend => options.friends,
         Self::Request => options.friend_request_cancels,
         Self::Server => options.servers,
         Self::Group => options.groups,
      }
   }
}

#[derive(Clone, Debug, Default, sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
struct Snapshot {
   #[json(default)]
   friends:  BTreeMap<String, String>,
   #[json(default)]
   requests: BTreeMap<String, String>,
   #[json(default)]
   servers:  BTreeMap<String, String>,
   #[json(default)]
   groups:   BTreeMap<String, String>,
}

impl Snapshot {
   fn read(text: &str) -> Option<Self> {
      let mut saved = Self::parse(text)?;
      for name in saved.friends.values_mut() {
         *name = username_in(name).to_owned();
      }
      Some(saved)
   }
}

/// The username in a friend's saved name, which older versions kept as
/// `Display (@username)`, `@username` or, for someone unknown, `user 123`.
fn username_in(name: &str) -> &str {
   if let Some((_, username)) = name
      .strip_suffix(')')
      .and_then(|name| name.rsplit_once(" (@"))
   {
      return username;
   }
   if name.starts_with("user ") {
      return "";
   }
   name.strip_prefix('@').unwrap_or(name)
}

#[derive(Clone)]
struct Person {
   typ:  u64,
   /// Their username, empty while it isn't known.
   name: String,
}

struct SelfAction {
   at:   u64,
   done: bool,
   /// A removal that arrived before the request's response, reported if it fails.
   held: Option<(Kind, String)>,
}

#[derive(Default)]
struct State {
   people:       HashMap<String, Person>,
   servers:      HashMap<String, String>,
   groups:       HashMap<String, String>,
   /// Avatars and icons by `user:`, `server:` or `group:` and the id, kept
   /// after a removal so its banner can show the picture.
   pictures:     HashMap<String, String>,
   self_actions: HashMap<String, SelfAction>,
   /// The user's own roles in each server.
   roles:        HashMap<String, Vec<String>>,
   /// `server:role` of the roles the user took off themselves.
   own_roles:    HashSet<String>,
   me:           Option<String>,
   previous:     HashMap<String, Option<Snapshot>>,
   checked:      HashSet<String>,
   /// The notifications whose click opens a profile, by their id, with the
   /// user it is of.
   clicks:       HashMap<u64, String>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
   static SUBSCRIPTIONS: RefCell<Vec<Subscription>> = const { RefCell::new(Vec::new()) };
   static INTERCEPTORS: RefCell<Vec<Interceptor>> = const { RefCell::new(Vec::new()) };
   /// Hears of the notifications that are clicked, where the client tells.
   static CLICKS: RefCell<Option<Listener>> = const { RefCell::new(None) };
}

#[derive(Clone, Copy, sunbird_sdk::Tag)]
enum Hook {
   RelationshipAdd,
   RelationshipUpdate,
   RelationshipRemove,
   GuildCreate,
   GuildDelete,
   GuildMemberUpdate,
   ChannelCreate,
   ChannelUpdate,
   ChannelRecipientRemove,
   ChannelDelete,
   ReadySupplemental,
   NoticePressed,
   GuildMeDelete,
   GuildDeletePath,
   GuildDeletePost,
   RelationshipDelete,
   RelationshipPut,
   ChannelDeletePath,
   MemberPatch,
}

fn plain(id: &str) -> Option<String> {
   let text = id.split(':').next_back().unwrap_or(id);
   if text.is_empty() || !text.chars().all(|c| c.is_ascii_digit()) {
      return None;
   }
   let stripped = text.trim_start_matches('0');
   Some(if stripped.is_empty() {
      "0".to_owned()
   } else {
      stripped.to_owned()
   })
}

fn snowflake_str(value: &Value) -> Option<String> {
   if value.kind() == sunbird::plugin::json::Kind::Text {
      return value.text().and_then(|text| plain(&text));
   }
   value.unsigned().and_then(|n| plain(&n.to_string()))
}

fn string_id(json: &Value, key: &str) -> Option<String> {
   snowflake_str(&json.get(key)?)
}

/// A username as the original shows it, with the four digits of an account that
/// still has them. Empty without a username.
fn unique_name(username: Option<&str>, discriminator: Option<&str>) -> String {
   match (username, discriminator) {
      (Some(username), None | Some("" | "0" | "0000")) => username.to_owned(),
      (Some(username), Some(digits)) => format!("{username}#{digits}"),
      (None, _) => String::new(),
   }
}

/// What a picture is keyed by for `kind`.
const fn target(kind: Kind) -> &'static str {
   match kind {
      Kind::Friend | Kind::Request => "user",
      Kind::Server => "server",
      Kind::Group => "group",
   }
}

/// The CDN picture of `id` under `target`, from its image `hash`. A user
/// without one gets Discord's default avatar; a server or group, nothing.
fn picture_url(target: &str, id: &str, hash: Option<&str>) -> Option<String> {
   let hash = hash.filter(|hash| {
      !hash.is_empty() && hash.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
   });
   let path = match (target, hash) {
      ("user", Some(hash)) => format!("avatars/{id}/{hash}.png?size=80"),
      ("user", None) => format!("embed/avatars/{}.png", (id.parse::<u64>().ok()? >> 22) % 6),
      ("server", Some(hash)) => format!("icons/{id}/{hash}.png?size=80"),
      ("group", Some(hash)) => format!("channel-icons/{id}/{hash}.png?size=80"),
      _ => return None,
   };
   Some(format!("https://cdn.discordapp.com/{path}"))
}

fn user_name(user: &Value) -> String {
   let read = |key: &str| user.get(key).and_then(|value| value.text());
   unique_name(
      read("username").as_deref(),
      read("discriminator").as_deref(),
   )
}

fn user_picture(user: &Value, id: &str) -> Option<String> {
   let hash = user.get("avatar").and_then(|hash| hash.text());
   picture_url("user", id, hash.as_deref())
}

fn json_extract(path: &str) -> String {
   format!("json_extract(CAST(v AS TEXT), '$.{path}')")
}

fn cell_opt(rows: &Rows, column: &str, row: usize) -> Option<String> {
   let index = rows.columns.iter().position(|name| name == column)?;
   match rows.rows.get(row)?.get(index)? {
      Cell::Text(text) => Some(text.clone()),
      Cell::Integer(value) => Some(value.to_string()),
      Cell::Real(value) => Some(value.to_string()),
      Cell::Blob(bytes) => String::from_utf8(bytes.clone()).ok(),
      _ => None,
   }
}

async fn load_cache() -> Result<(), String> {
   let users = sql(
      format!(
         "SELECT k, {} AS username, {} AS discriminator, {} AS avatar FROM users",
         json_extract("username"),
         json_extract("discriminator"),
         json_extract("avatar"),
      ),
      Vec::new(),
   )
   .await?;
   let mut user_names: HashMap<String, String> = HashMap::new();
   let mut pictures: HashMap<String, String> = HashMap::new();
   for i in 0..users.rows.len() {
      let Some(k) = cell_opt(&users, "k", i) else {
         continue;
      };
      let Some(id) = plain(&k) else {
         continue;
      };
      let username = cell_opt(&users, "username", i).filter(|text| !text.is_empty());
      let digits = cell_opt(&users, "discriminator", i);
      let avatar = cell_opt(&users, "avatar", i);
      if let Some(url) = picture_url("user", &id, avatar.as_deref()) {
         pictures.insert(format!("user:{id}"), url);
      }
      user_names.insert(id, unique_name(username.as_deref(), digits.as_deref()));
   }

   let people_rows = sql(
      format!(
         "SELECT {} AS id, {} AS type FROM relationships",
         json_extract("user_id"),
         json_extract("type"),
      ),
      Vec::new(),
   )
   .await?;
   let mut people: HashMap<String, Person> = HashMap::new();
   for i in 0..people_rows.rows.len() {
      let Some(k) = cell_opt(&people_rows, "id", i) else {
         continue;
      };
      let Some(id) = plain(&k) else {
         continue;
      };
      let Some(type_text) = cell_opt(&people_rows, "type", i) else {
         continue;
      };
      let Some(typ) = type_text.parse::<u64>().ok() else {
         continue;
      };
      let name = user_names.get(&id).cloned().unwrap_or_default();
      people.insert(id, Person { typ, name });
   }

   let guilds_rows = sql(
      format!(
         "SELECT k, {} AS name, {} AS icon FROM guilds",
         json_extract("properties.name"),
         json_extract("properties.icon"),
      ),
      Vec::new(),
   )
   .await?;
   let mut servers: HashMap<String, String> = HashMap::new();
   for i in 0..guilds_rows.rows.len() {
      let Some(k) = cell_opt(&guilds_rows, "k", i) else {
         continue;
      };
      let Some(id) = plain(&k) else {
         continue;
      };
      let name = cell_opt(&guilds_rows, "name", i).filter(|text| !text.is_empty());
      let icon = cell_opt(&guilds_rows, "icon", i);
      if let Some(url) = picture_url("server", &id, icon.as_deref()) {
         pictures.insert(format!("server:{id}"), url);
      }
      servers.insert(id.clone(), name.unwrap_or_else(|| format!("server {id}")));
   }

   let groups_rows = sql(
      format!(
         "SELECT k, {} AS name, {} AS recipients, {} AS icon FROM channels WHERE {} = {GROUP_DM}",
         json_extract("name"),
         json_extract("recipient_ids"),
         json_extract("icon"),
         json_extract("type"),
      ),
      Vec::new(),
   )
   .await?;
   let mut groups: HashMap<String, String> = HashMap::new();
   for i in 0..groups_rows.rows.len() {
      let Some(k) = cell_opt(&groups_rows, "k", i) else {
         continue;
      };
      let Some(id) = plain(&k) else {
         continue;
      };
      let icon = cell_opt(&groups_rows, "icon", i);
      if let Some(url) = picture_url("group", &id, icon.as_deref()) {
         pictures.insert(format!("group:{id}"), url);
      }
      let name_text = cell_opt(&groups_rows, "name", i).filter(|text| !text.is_empty());
      let mut name = name_text.unwrap_or_default();
      if name.is_empty() {
         let recipients_text = cell_opt(&groups_rows, "recipients", i);
         name = recipients_text
            .and_then(|text| Value::parse(&text))
            .map(|ids| {
               ids.items()
                  .iter()
                  .filter_map(|id| user_names.get(&snowflake_str(id)?).cloned())
                  .collect::<Vec<_>>()
                  .join(", ")
            })
            .unwrap_or_default();
      }
      groups.insert(id, name);
   }

   let me = STATE.with_borrow(|state| state.me.clone());
   let mut roles: HashMap<String, Vec<String>> = HashMap::new();
   if let Some(me) = me {
      let own = sql(
         format!(
            "SELECT k, {} AS roles FROM members WHERE k LIKE ?",
            json_extract("roles")
         ),
         vec![format!("%:{me:0>20}")],
      )
      .await?;
      for i in 0..own.rows.len() {
         let guild = cell_opt(&own, "k", i).and_then(|k| plain(k.split(':').next()?));
         let held = cell_opt(&own, "roles", i).and_then(|text| Value::parse(&text));
         if let (Some(guild), Some(held)) = (guild, held) {
            roles.insert(
               guild,
               held.items().iter().filter_map(snowflake_str).collect(),
            );
         }
      }
   }

   STATE.with_borrow_mut(|state| {
      state.roles = roles;
      state.people = people;
      state.servers = servers;
      state.groups = groups;
      state.pictures.extend(pictures);
   });
   Ok(())
}

fn snapshot() -> Snapshot {
   STATE.with_borrow(|state| {
      let people = |typ: u64| {
         state
            .people
            .iter()
            .filter(|(_, person)| person.typ == typ)
            .map(|(id, person)| (id.clone(), person.name.clone()))
            .collect()
      };
      Snapshot {
         friends: people(FRIEND),
         requests: people(INCOMING_REQUEST),
         servers: state.servers.clone().into_iter().collect(),
         groups: state.groups.clone().into_iter().collect(),
      }
   })
}

fn save_snapshot() {
   STATE.with_borrow(|state| {
      let Some(me) = state.me.clone() else {
         return;
      };
      let snap = snapshot();
      let _ = storage::set(&format!("snapshot:{me}"), &snap.to_json());
   });
}

/// Carries over what older versions kept under another key, once.
fn move_old() {
   if storage::get(MOVED).is_some() {
      return;
   }
   // Only settings on the page can be read.
   let specs = OLD_KEYS.map(|(old, _)| {
      Spec {
         key:         old.to_owned(),
         title:       String::new(),
         description: None,
         kind:        SettingsKind::Switch(SwitchSpec {
            default: true,
            holds:   None,
         }),
      }
   });
   define(&specs);
   let off = OLD_KEYS.map(|(old, _)| matches!(get_setting(old), SettingValue::Switch(false)));
   Options::define();
   for ((_, key), off) in OLD_KEYS.into_iter().zip(off) {
      if off {
         set_setting(key, &SettingValue::Switch(false));
      }
   }
   if let Err(err) = storage::set(MOVED, "true") {
      write(Level::Warn, &format!("old settings: {}", err.name()));
   }
}

fn saved_name(key: &str, id: &str) -> Option<String> {
   STATE.with_borrow(|state| {
      let me = state.me.clone()?;
      let snap = state.previous.get(&me).cloned().flatten()?;
      let map = match key {
         "friends" => snap.friends.get(id).map_or(&snap.requests, |_| &snap.friends),
         "servers" => &snap.servers,
         "groups" => &snap.groups,
         _ => return None,
      };
      map.get(id).filter(|name| !name.is_empty()).cloned()
   })
}

/// Shows `text` with the picture kept under `key`, and in the bar at the top of
/// the window too with the Notices setting on. A click on one about a person
/// opens their profile.
fn show(key: &str, text: &str) {
   let bar = format!("{{\"text\":{},\"kind\":\"warning\"}}", json_text(text));
   let sticky = Options::load().notices
      && call(Surface::Notices.name(), NoticesOp::ShowBar.name(), &bar).is_err();
   let picture = STATE.with_borrow(|state| state.pictures.get(key).cloned());
   let args = format!(
      "{{\"title\":{},\"body\":{},\"sticky\":{sticky},\"picture\":{}}}",
      json_text(TITLE),
      json_text(text),
      picture
         .as_deref()
         .map_or_else(|| "null".to_owned(), json_text),
   );
   if let Ok(shown) = call(Surface::Notices.name(), NoticesOp::Notify.name(), &args) {
      let id = Value::parse(&shown)
         .and_then(|shown| shown.get("id"))
         .and_then(|id| id.unsigned());
      if let (Some(id), Some(user)) = (id, key.strip_prefix("user:")) {
         STATE.with_borrow_mut(|state| state.clicks.insert(id, user.to_owned()));
      }
      return;
   }
   match picture {
      Some(url) => notify_picture(TITLE, Some(text), sticky, &url, PictureShape::Square),
      None => notify(TITLE, Some(text), sticky),
   }
}

/// `name`, or for a person whose username isn't known, the one Discord tells.
/// None where there is none, which goes unsaid as in the original.
async fn name_of(kind: Kind, id: &str, name: String) -> Option<String> {
   if !name.is_empty() {
      return Some(name);
   }
   if !matches!(kind, Kind::Friend | Kind::Request) {
      return None;
   }
   let response = sunbird::plugin::discord::get(format!("/users/{id}"))
      .await
      .ok()?;
   if !(200..300).contains(&response.status) {
      return None;
   }
   let user = Value::parse(&response.body)?;
   if let Some(url) = user_picture(&user, id) {
      STATE.with_borrow_mut(|state| state.pictures.insert(format!("user:{id}"), url));
   }
   Some(user_name(&user)).filter(|name| !name.is_empty())
}

async fn report(kind: Kind, id: &str, name: String, offline: bool) {
   if !kind.wanted(&Options::load()) {
      return;
   }
   let Some(name) = name_of(kind, id, name).await else {
      return;
   };
   let text = if offline {
      kind.offline(&name)
   } else {
      kind.live(&name)
   };
   show(&format!("{}:{id}", target(kind)), &text);
}

/// Follows the user's own roles in `guild` to `roles`, and tells of the ones
/// someone else took.
async fn roles_changed(guild: &str, roles: Vec<String>) {
   if !Options::load().roles {
      STATE.with_borrow_mut(|state| state.roles.insert(guild.to_owned(), roles));
      return;
   }
   let lost = STATE.with_borrow_mut(|state| {
      let name = state.servers.get(guild)?.clone();
      let before = state.roles.insert(guild.to_owned(), roles.clone())?;
      let lost = before
         .into_iter()
         .filter(|role| {
            !roles.contains(role) && !state.own_roles.remove(&format!("{guild}:{role}"))
         })
         .collect::<Vec<_>>();
      (!lost.is_empty()).then_some((name, lost))
   });
   let Some((server, lost)) = lost else {
      return;
   };
   let mut names = Vec::new();
   for role in lost {
      let found = sql(
         format!(
            "SELECT {} AS name FROM roles WHERE k = ? LIMIT 1",
            json_extract("name")
         ),
         vec![format!("{guild:0>20}:{role:0>20}")],
      )
      .await
      .ok()
      .and_then(|rows| cell_opt(&rows, "name", 0));
      names.push(format!("\"{}\"", found.unwrap_or(role)));
   }
   show(
      &format!("server:{guild}"),
      &format!("You lost the role(s) {} in {server}", names.join(", ")),
   );
}

/// Notes the roles a request of the user's own takes off themselves: an edit of
/// their member with the roles left, or the removal of one.
fn note_own_roles(tag: Hook, path: &str, body: Option<Value>) {
   let mut parts = path
      .split('?')
      .next()
      .unwrap_or(path)
      .trim_start_matches('/')
      .split('/');
   let (Some("guilds"), Some(guild), Some("members"), Some(user)) =
      (parts.next(), parts.next(), parts.next(), parts.next())
   else {
      return;
   };
   STATE.with_borrow_mut(|state| {
      if user != "@me" && state.me.as_deref() != Some(user) {
         return;
      }
      let gone = match (tag, parts.next(), parts.next()) {
         (Hook::GuildDeletePath, Some("roles"), Some(role)) => vec![role.to_owned()],
         (Hook::MemberPatch, None, _) => {
            let Some(left) = body.and_then(|body| body.get("roles")) else {
               return;
            };
            let left = left
               .items()
               .iter()
               .filter_map(snowflake_str)
               .collect::<HashSet<_>>();
            let held = state.roles.get(guild).cloned().unwrap_or_default();
            held
               .into_iter()
               .filter(|role| !left.contains(role))
               .collect()
         },
         _ => return,
      };
      state
         .own_roles
         .extend(gone.into_iter().map(|role| format!("{guild}:{role}")));
   });
}

/// A group DM as Discord sends one: its name, else the usernames in it.
fn group_name(channel: &Value) -> String {
   channel
      .get("name")
      .and_then(|name| name.text())
      .filter(|name| !name.is_empty())
      .unwrap_or_else(|| {
         channel
            .get("recipients")
            .map(|people| {
               people
                  .items()
                  .iter()
                  .map(user_name)
                  .collect::<Vec<_>>()
                  .join(", ")
            })
            .unwrap_or_default()
      })
}

fn self_target(tag: Hook, path: &str) -> Option<(&'static str, String)> {
   match tag {
      Hook::GuildMeDelete => Some(("server", last_id(path)?)),
      Hook::GuildDeletePath | Hook::GuildDeletePost => {
         let rest = path.strip_prefix("/guilds/")?;
         let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
         if digits.is_empty() {
            return None;
         }
         match &rest[digits.len()..] {
            "" | "/delete" => Some(("server", plain(&digits)?)),
            _ => None,
         }
      },
      Hook::RelationshipDelete | Hook::RelationshipPut => Some(("user", last_id(path)?)),
      Hook::ChannelDeletePath => {
         let id = path
            .strip_prefix("/channels/")
            .filter(|rest| !rest.contains('/'))
            .and_then(plain)?;
         Some(("group", id))
      },
      _ => None,
   }
}

fn last_id(path: &str) -> Option<String> {
   let text = path.split('?').next().unwrap_or(path);
   let digits: String = text
      .chars()
      .rev()
      .take_while(|c| c.is_ascii_digit())
      .collect::<String>()
      .chars()
      .rev()
      .collect();
   if digits.is_empty() {
      return None;
   }
   plain(&digits)
}

fn self_removal(target: &str, id: &str, kind: Kind, name: &str) -> bool {
   let at = now();
   STATE.with_borrow_mut(|state| {
      let Some(action) = state.self_actions.get_mut(&format!("{target}:{id}")) else {
         return false;
      };
      if at.saturating_sub(action.at) >= SELF_ACTION_MS {
         return false;
      }
      if !action.done {
         action.held = Some((kind, name.to_owned()));
      }
      true
   })
}

fn restore(kind: Kind, id: String, name: String) {
   STATE.with_borrow_mut(|state| {
      match kind {
         Kind::Friend => {
            state.people.insert(id, Person { typ: FRIEND, name });
         },
         Kind::Server => {
            state.servers.insert(id, name);
         },
         Kind::Group => {
            state.groups.insert(id, name);
         },
         Kind::Request => {
            state.people.insert(id, Person {
               typ: INCOMING_REQUEST,
               name,
            });
         },
      }
   });
}

/// Whether a relationship of this type means a request from them wasn't
/// revoked: it is still there, or became something else.
const fn settled(typ: u64) -> bool {
   matches!(typ, FRIEND..=OUTGOING_REQUEST)
}

fn relationship_id(row: &Value) -> Option<String> {
   string_id_value(row, "id").or_else(|| string_id_value(&row.get("user")?, "id"))
}

struct Current {
   path: &'static str,
   ids:  fn(&Value) -> Vec<String>,
}

fn current_list(kind: Kind) -> Current {
   match kind {
      Kind::Friend => {
         Current {
            path: "/users/@me/relationships",
            ids:  |body| {
               body
                  .items()
                  .iter()
                  .filter(|row| row.get("type").and_then(|v| v.unsigned()) == Some(FRIEND))
                  .filter_map(relationship_id)
                  .collect()
            },
         }
      },
      Kind::Server => {
         Current {
            path: "/users/@me/guilds?limit=200",
            ids:  |body| {
               body
                  .items()
                  .iter()
                  .filter_map(|row| string_id_value(row, "id"))
                  .collect()
            },
         }
      },
      Kind::Group => {
         Current {
            path: "/users/@me/channels",
            ids:  |body| {
               body
                  .items()
                  .iter()
                  .filter(|row| row.get("type").and_then(|v| v.unsigned()) == Some(GROUP_DM))
                  .filter_map(|row| string_id_value(row, "id"))
                  .collect()
            },
         }
      },
      Kind::Request => {
         Current {
            path: "/users/@me/relationships",
            ids:  |body| {
               body
                  .items()
                  .iter()
                  .filter(|row| row.get("type").and_then(|v| v.unsigned()).is_some_and(settled))
                  .filter_map(relationship_id)
                  .collect()
            },
         }
      },
   }
}

fn string_id_value(row: &Value, key: &str) -> Option<String> {
   snowflake_str(&row.get(key)?)
}

async fn current(kind: Kind) -> Option<HashSet<String>> {
   let list = current_list(kind);
   let response = sunbird::plugin::discord::get(list.path.to_owned())
      .await
      .ok()?;
   if !(200..300).contains(&response.status) {
      return None;
   }
   let body = Value::parse(&response.body)
      .filter(|body| body.kind() == sunbird::plugin::json::Kind::Array)?;
   Some((list.ids)(&body).into_iter().collect())
}

async fn check_offline(previous: &Snapshot) {
   let now_snap = snapshot();
   let requests = STATE.with_borrow(|state| {
      state
         .people
         .iter()
         .filter(|(_, person)| settled(person.typ))
         .map(|(id, person)| (id.clone(), person.name.clone()))
         .collect::<BTreeMap<_, _>>()
   });
   let lists = [
      (Kind::Group, &previous.groups, &now_snap.groups),
      (Kind::Server, &previous.servers, &now_snap.servers),
      (Kind::Friend, &previous.friends, &now_snap.friends),
      (Kind::Request, &previous.requests, &requests),
   ];
   let options = Options::load();
   for (kind, before, after) in lists {
      if !kind.wanted(&options) {
         continue;
      }
      let gone: Vec<String> = before
         .keys()
         .filter(|id| !after.contains_key(*id))
         .cloned()
         .collect();
      if gone.is_empty() {
         continue;
      }
      let total = before.len();
      // A list that lost most of its entries is a cache not loaded yet, not
      // real removals. A few at most are asked about below.
      if gone.len() > total.max(6) / 2 {
         for id in gone {
            if let Some(name) = before.get(&id) {
               restore(kind, id.clone(), name.clone());
            }
         }
         continue;
      }
      let still = current(kind).await;
      for id in gone {
         let Some(name) = before.get(&id) else {
            continue;
         };
         if still.as_ref().is_none_or(|set| set.contains(&id)) {
            restore(kind, id.clone(), name.clone());
         } else {
            report(kind, &id, name.clone(), true).await;
         }
      }
   }
}

async fn refresh(check: bool) -> Result<(), String> {
   let me = current_user().map(|id| id.to_string());
   if let Some(me) = &me {
      STATE.with_borrow_mut(|state| {
         state.me = Some(me.clone());
         if !state.previous.contains_key(me) {
            let saved =
               storage::get(&format!("snapshot:{me}")).and_then(|text| Snapshot::read(&text));
            state.previous.insert(me.clone(), saved);
         }
      });
   }
   load_cache().await?;
   if check && let Some(me) = me {
      let seen = STATE.with_borrow(|state| state.checked.contains(&me));
      let previous = STATE.with_borrow(|state| state.previous.get(&me).cloned().unwrap_or(None));
      if Options::load().offline_removals
         && !seen
         && let Some(prev) = previous
      {
         STATE.with_borrow_mut(|state| {
            state.checked.insert(me.clone());
         });
         check_offline(&prev).await;
      }
   }
   save_snapshot();
   Ok(())
}

struct RelationshipNotifier;

#[sunbird_sdk::plugin(
   tags: Hook,
   settings: Options,
   grants: [gateway, discord_read, discord_write, surfaces],
   description: "Notifies you when a friend, group chat, or server removes you.",
   version: "1.2.1-cc.1",
   author: "acasamit",
   min_sunbird: "2026.12.19.2012",
)]
impl Plugin for RelationshipNotifier {
   async fn init() -> Result<(), String> {
      move_old();
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let hooks = vec![
         subscribe(Hook::RelationshipAdd.into(), Event::RelationshipAdd.name(), all)?,
         subscribe(Hook::RelationshipUpdate.into(), Event::RelationshipUpdate.name(), all)?,
         subscribe(Hook::RelationshipRemove.into(), Event::RelationshipRemove.name(), all)?,
         subscribe(Hook::GuildCreate.into(), Event::GuildCreate.name(), all)?,
         subscribe(Hook::GuildDelete.into(), Event::GuildDelete.name(), all)?,
         subscribe(Hook::GuildMemberUpdate.into(), Event::GuildMemberUpdate.name(), all)?,
         subscribe(Hook::ChannelCreate.into(), Event::ChannelCreate.name(), all)?,
         subscribe(Hook::ChannelUpdate.into(), Event::ChannelUpdate.name(), all)?,
         subscribe(
            Hook::ChannelRecipientRemove.into(),
            "CHANNEL_RECIPIENT_REMOVE",
            all,
         )?,
         subscribe(Hook::ChannelDelete.into(), Event::ChannelDelete.name(), all)?,
         subscribe(Hook::ReadySupplemental.into(), Event::ReadySupplemental.name(), all)?,
      ];
      SUBSCRIPTIONS.with_borrow_mut(|slot| *slot = hooks);

      let routes = [
         (Hook::GuildMeDelete, Method::Delete, "/users/@me/guilds/", None),
         (Hook::GuildDeletePath, Method::Delete, "/guilds/", None),
         (Hook::GuildDeletePost, Method::Post, "/guilds/", Some("/delete")),
         (Hook::RelationshipDelete, Method::Delete, "/users/@me/relationships/", None),
         (Hook::RelationshipPut, Method::Put, "/users/@me/relationships/", None),
         (Hook::ChannelDeletePath, Method::Delete, "/channels/", None),
      ];
      let mut interceptors = vec![intercept_requests(Hook::MemberPatch.into(), &Route {
         method:   Some(Method::Patch),
         endpoint: Endpoint::Path(Pattern {
            prefix: "/guilds/".to_owned(),
            suffix: None,
         }),
      })];
      for (tag, method, prefix, suffix) in routes {
         let route = Route {
            method:   Some(method),
            endpoint: Endpoint::Path(Pattern {
               prefix: prefix.to_owned(),
               suffix: suffix.map(str::to_owned),
            }),
         };
         interceptors.push(intercept_requests(tag.into(), &route));
         interceptors.push(observe(tag.into(), &route));
      }
      INTERCEPTORS.with_borrow_mut(|slot| *slot = interceptors);

      let clicks = listen(
         Hook::NoticePressed.into(),
         Surface::Notices.name(),
         NoticesKind::Pressed.name(),
         "null",
      );
      CLICKS.with_borrow_mut(|slot| *slot = clicks.ok());

      if let Err(err) = refresh(false).await {
         write(Level::Warn, &format!("could not read the cache: {err}"));
      }
      Ok(())
   }

   async fn surface_event(tag: Hook, _area: String, _kind: String, payload: String) {
      if !matches!(tag, Hook::NoticePressed) {
         return;
      }
      let user = Value::parse(&payload)
         .and_then(|payload| payload.get("id"))
         .and_then(|id| id.unsigned())
         .and_then(|id| STATE.with_borrow_mut(|state| state.clicks.remove(&id)));
      if let Some(user) = user
         && let Err(err) = open_url(&format!("discord://-/users/{user}"))
      {
         write(Level::Warn, &format!("could not open the profile: {}", err.name()));
      }
   }

   async fn account_switched(_user: u64) {
      if let Err(err) = refresh(true).await {
         write(Level::Warn, &format!("could not read the cache: {err}"));
      }
   }

   fn discord_request(
      tag: Hook,
      request: Request,
      body: &sunbird::plugin::entities::Body,
   ) -> RequestVerdict {
      if matches!(tag, Hook::MemberPatch | Hook::GuildDeletePath) {
         note_own_roles(tag, &request.path, body.json());
      }
      if let Some((target, id)) = self_target(tag, &request.path) {
         STATE.with_borrow_mut(|state| {
            state.self_actions.insert(format!("{target}:{id}"), SelfAction {
               at:   now(),
               done: false,
               held: None,
            });
         });
      }
      RequestVerdict::Keep
   }

   async fn discord_response(
      tag: Hook,
      request: Request,
      status: u16,
      _body: &sunbird::plugin::entities::Body,
   ) {
      let Some((target, id)) = self_target(tag, &request.path) else {
         return;
      };
      let key = format!("{target}:{id}");
      let held = STATE.with_borrow_mut(|state| {
         if (200..300).contains(&status) {
            if let Some(action) = state.self_actions.get_mut(&key) {
               action.done = true;
            }
            return None;
         }
         state.self_actions.remove(&key)?.held
      });
      if let Some((kind, name)) = held {
         report(kind, &id, name, false).await;
      }
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      let json = payload.json();
      match tag {
         Hook::RelationshipAdd => {
            let id = string_id(&json, "id").or_else(|| {
               json
                  .get("user")
                  .and_then(|user| user.get("id"))
                  .and_then(|id| id.text())
                  .and_then(|text| plain(&text))
            });
            if let Some(id) = id {
               let typ = json.get("type").and_then(|v| v.unsigned()).unwrap_or(0);
               let name = json
                  .get("user")
                  .map(|user| user_name(&user))
                  .filter(|name| !name.is_empty())
                  .or_else(|| {
                     STATE.with_borrow(|state| Some(state.people.get(&id)?.name.clone()))
                  })
                  .unwrap_or_default();
               let picture = json.get("user").and_then(|user| user_picture(&user, &id));
               STATE.with_borrow_mut(|state| {
                  if let Some(url) = picture {
                     state.pictures.insert(format!("user:{id}"), url);
                  }
                  state.people.insert(id.clone(), Person { typ, name });
               });
               save_snapshot();
            }
         },
         Hook::RelationshipUpdate => {
            let Some(id) = string_id(&json, "id") else {
               return;
            };
            let (typ, name) = STATE.with_borrow(|state| {
               let known = state.people.get(&id);
               let typ = json
                  .get("type")
                  .and_then(|v| v.unsigned())
                  .or_else(|| known.map(|person| person.typ))
                  .unwrap_or(0);
               let name = known.map(|person| person.name.clone()).unwrap_or_default();
               (typ, name)
            });
            STATE.with_borrow_mut(|state| {
               state.people.insert(id, Person { typ, name });
            });
            save_snapshot();
         },
         Hook::RelationshipRemove => {
            let Some(id) = string_id(&json, "id") else {
               return;
            };
            let known = STATE.with_borrow(|state| state.people.get(&id).cloned());
            STATE.with_borrow_mut(|state| {
               state.people.remove(&id);
            });
            save_snapshot();
            let typ = json
               .get("type")
               .and_then(|v| v.unsigned())
               .or_else(|| known.as_ref().map(|person| person.typ))
               .unwrap_or(0);
            let name = known
               .as_ref()
               .map(|person| person.name.clone())
               .filter(|name| !name.is_empty())
               .or_else(|| saved_name("friends", &id))
               .unwrap_or_default();
            let kind = match typ {
               FRIEND => Kind::Friend,
               INCOMING_REQUEST => Kind::Request,
               _ => return,
            };
            if !self_removal("user", &id, kind, &name) {
               report(kind, &id, name, false).await;
            }
         },
         Hook::GuildCreate => {
            let Some(id) = string_id(&json, "id") else {
               return;
            };
            let name = json
               .get("properties")
               .and_then(|props| props.get("name"))
               .or_else(|| json.get("name"))
               .and_then(|text| text.text())
               .or_else(|| STATE.with_borrow(|state| state.servers.get(&id).cloned()))
               .unwrap_or_else(|| format!("server {id}"));
            let icon = json
               .get("properties")
               .and_then(|props| props.get("icon"))
               .or_else(|| json.get("icon"));
            STATE.with_borrow_mut(|state| {
               let key = format!("server:{id}");
               if let Some(icon) = icon {
                  match picture_url("server", &id, icon.text().as_deref()) {
                     Some(url) => state.pictures.insert(key, url),
                     None => state.pictures.remove(&key),
                  };
               }
               state.servers.insert(id, name);
            });
            save_snapshot();
         },
         Hook::GuildDelete => {
            let Some(id) = string_id(&json, "id") else {
               return;
            };
            if json.get("unavailable").and_then(|v| v.boolean()) == Some(true) {
               return;
            }
            let name = STATE
               .with_borrow(|state| state.servers.get(&id).cloned())
               .or_else(|| saved_name("servers", &id))
               .unwrap_or_default();
            STATE.with_borrow_mut(|state| {
               state.servers.remove(&id);
               state.roles.remove(&id);
            });
            save_snapshot();
            if !self_removal("server", &id, Kind::Server, &name) {
               report(Kind::Server, &id, name, false).await;
            }
         },
         Hook::GuildMemberUpdate => {
            let user = json.get("user").and_then(|user| string_id(&user, "id"));
            if user.is_none() || user != STATE.with_borrow(|state| state.me.clone()) {
               return;
            }
            if let (Some(guild), Some(roles)) = (string_id(&json, "guild_id"), json.get("roles")) {
               let roles = roles.items().iter().filter_map(snowflake_str).collect();
               roles_changed(&guild, roles).await;
            }
         },
         Hook::ChannelCreate | Hook::ChannelUpdate => {
            if json.get("type").and_then(|kind| kind.unsigned()) != Some(GROUP_DM) {
               return;
            }
            let Some(id) = string_id(&json, "id") else {
               return;
            };
            let name = group_name(&json);
            let icon = json.get("icon").and_then(|icon| icon.text());
            let picture = picture_url("group", &id, icon.as_deref());
            STATE.with_borrow_mut(|state| {
               let key = format!("group:{id}");
               match picture {
                  Some(url) => state.pictures.insert(key, url),
                  None => state.pictures.remove(&key),
               };
               let known = state.groups.entry(id).or_default();
               if !name.is_empty() {
                  *known = name;
               }
            });
            save_snapshot();
         },
         Hook::ChannelRecipientRemove => {
            let Some(id) = string_id(&json, "channel_id") else {
               return;
            };
            let user = json.get("user").and_then(|value| {
               match value.kind() {
                  sunbird::plugin::json::Kind::Object => {
                     value
                        .get("id")
                        .and_then(|id| id.text())
                        .and_then(|text| plain(&text))
                  },
                  sunbird::plugin::json::Kind::Text => value.text().and_then(|text| plain(&text)),
                  sunbird::plugin::json::Kind::Number => value.unsigned().map(|n| n.to_string()),
                  _ => None,
               }
            });
            let Some(user) = user else {
               return;
            };
            let Some(me) = STATE.with_borrow(|state| state.me.clone()) else {
               return;
            };
            if user != me {
               return;
            }
            let name = STATE
               .with_borrow(|state| state.groups.get(&id).cloned())
               .or_else(|| saved_name("groups", &id))
               .unwrap_or_default();
            STATE.with_borrow_mut(|state| {
               state.groups.remove(&id);
            });
            save_snapshot();
            if !self_removal("group", &id, Kind::Group, &name) {
               report(Kind::Group, &id, name, false).await;
            }
         },
         Hook::ChannelDelete => {
            let Some(id) = string_id(&json, "id") else {
               return;
            };
            let removed = STATE.with_borrow_mut(|state| state.groups.remove(&id));
            if let Some(name) = removed {
               save_snapshot();
               if !self_removal("group", &id, Kind::Group, &name) {
                  report(Kind::Group, &id, name, false).await;
               }
            }
         },
         Hook::ReadySupplemental => {
            if let Err(err) = refresh(true).await {
               write(Level::Warn, &format!("could not read the cache: {err}"));
            }
         },
         Hook::NoticePressed
         | Hook::GuildMeDelete
         | Hook::GuildDeletePath
         | Hook::GuildDeletePost
         | Hook::RelationshipDelete
         | Hook::RelationshipPut
         | Hook::ChannelDeletePath
         | Hook::MemberPatch => {},
      }
   }
}
