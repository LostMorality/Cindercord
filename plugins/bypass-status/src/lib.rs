//! Port of Equicord's BypassStatus by Inbestigator.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/bypassStatus

mod status;

use std::cell::{
   Cell as Flag,
   RefCell,
};

use sunbird::plugin::{
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::current_user,
   json::Value,
   log::{
      Level,
      write,
   },
   settings::{
      self,
      Value as Setting,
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
   ui::{
      PictureShape,
      current_place,
      notify_picture,
      open_url,
      window_focused,
   },
};
use sunbird_sdk::{
   AudioOp,
   Event,
   MenusKind,
   NoticesKind,
   NoticesOp,
   SettingsPagesOp,
   Surface,
   json_text,
};

const DM: u64 = 1;
const SUPPRESS_NOTIFICATIONS: u64 = 1 << 12;
/// Notifications whose click still opens their message.
const KEPT: usize = 64;

/// A dot around a smaller one, `$paint` and `$centre` being what colors them.
/// The host gives each shape its own color by their classes.
macro_rules! dot {
   ($paint:literal, $centre:literal) => {
      concat!(
         "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 18 18\"><circle ",
         $paint,
         "cx=\"9\" cy=\"9\" r=\"8\"/><circle class=\"centre\" fill=\"",
         $centre,
         "\" cx=\"9\" cy=\"9\" r=\"3.75\"/></svg>"
      )
   };
}

const ENABLED: &str = dot!("", "#000000");
/// In Discord's `status-danger`.
const DISABLED: &str = dot!("class=\"status-danger\" fill=\"#f23f43\" ", "#ffffff");

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Status {
   #[choice(value = "online", label = "Online")]
   Online,
   #[choice(value = "idle", label = "Idle")]
   Idle,
   #[choice(value = "dnd", label = "Do Not Disturb")]
   Dnd,
   #[choice(value = "invisible", label = "Invisible")]
   Invisible,
}

impl Status {
   const fn name(self) -> &'static str {
      match self {
         Self::Online => "online",
         Self::Idle => "idle",
         Self::Dnd => "dnd",
         Self::Invisible => "invisible",
      }
   }
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "guilds",
      title = "Guilds",
      description = "Guilds to let bypass (notified when pinged anywhere in guild)",
      default = ""
   )]
   guilds:               String,
   #[setting(
      key = "channels",
      title = "Channels",
      description = "Channels to let bypass (notified when pinged in that channel)",
      default = ""
   )]
   channels:             String,
   #[setting(
      key = "users",
      title = "Users",
      description = "Users to let bypass (notified for all messages sent in DMs)",
      default = ""
   )]
   users:                String,
   #[setting(
      key = "allowOutsideOfDms",
      title = "Allow Outside Of Dms",
      description = "Allow selected users to bypass status outside of DMs too (acts like a \
                     channel/guild bypass, but it's for all messages sent by the selected users)",
      default = false
   )]
   allow_outside_of_dms: bool,
   #[setting(
      key = "notificationSound",
      title = "Notification Sound",
      description = "Whether the notification sound should be played",
      default = true
   )]
   notification_sound:   bool,
   #[setting(
      key = "respectSilentPings",
      title = "Respect Silent Pings",
      description = "Respect silent pings (@silent / suppress notifications)",
      default = true
   )]
   respect_silent_pings: bool,
   #[setting(
      key = "statusToUse",
      title = "Status To Use",
      description = "Status to use for whitelist",
      default = Status::Dnd
   )]
   status_to_use:        Status,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Created,
   Settings,
   Notice,
   GuildMenu,
   ChannelMenu,
   UserMenu,
   /// Adds nothing: the host tells a channel's type only while something
   /// listens on one.
   Typed,
}

/// What a right click can let through.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
   Guild,
   Channel,
   User,
}

impl Kind {
   const fn of(hook: Hook) -> Option<Self> {
      match hook {
         Hook::GuildMenu => Some(Self::Guild),
         Hook::ChannelMenu => Some(Self::Channel),
         Hook::UserMenu => Some(Self::User),
         _ => None,
      }
   }

   /// The menu's name, which starts the names of its id and its row too.
   const fn name(self) -> &'static str {
      match self {
         Self::Guild => "guild",
         Self::Channel => "channel",
         Self::User => "user",
      }
   }

   const fn key(self) -> &'static str {
      match self {
         Self::Guild => "guilds",
         Self::Channel => "channels",
         Self::User => "users",
      }
   }

   fn list(self) -> String {
      match settings::get(self.key()) {
         Setting::Text(list) => list,
         _ => String::new(),
      }
   }

   /// What the menu of `payload` is on, none for the account itself, and for
   /// DMs, groups and threads, whose menus the host counts as channels' too.
   fn target(self, payload: &str) -> Option<u64> {
      let context = Value::parse(payload)?.get("context")?;
      if self == Self::Channel && matches!(unsigned(&context, "type"), Some(1 | 3 | 10..=12)) {
         return None;
      }
      let id = unsigned(&context, &format!("{}_id", self.name()))?;
      (self != Self::User || current_user() != Some(id)).then_some(id)
   }

   fn row(self, payload: &str) -> Option<String> {
      let on = lists(&self.list(), self.target(payload)?);
      Some(format!(
         r#"[{{"id":"status-{}-bypass","label":"{} Status Bypass","icon":{},"alone":true}}]"#,
         self.name(),
         if on { "Remove" } else { "Add" },
         json_text(if on { ENABLED } else { DISABLED }),
      ))
   }

   fn toggle(self, payload: &str) {
      let Some(id) = self.target(payload) else {
         return;
      };
      let list = self.list();
      let id = id.to_string();
      let mut entries = entries(&list).collect::<Vec<_>>();
      if entries.contains(&id.as_str()) {
         entries.retain(|entry| *entry != id);
      } else {
         entries.push(&id);
      }
      settings::set(self.key(), &Setting::Text(entries.join(", ")));
   }
}

thread_local! {
   static HOOKS: RefCell<Vec<Subscription>> = const { RefCell::new(Vec::new()) };
   static LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
   /// The links of the notifications shown, by their ids.
   static LINKS: RefCell<Vec<(u64, String)>> = const { RefCell::new(Vec::new()) };
   /// The message told of last, which comes once for each account that gets it.
   static LAST: Flag<u64> = const { Flag::new(0) };
}

fn entries(list: &str) -> impl Iterator<Item = &str> {
   list
      .split(',')
      .map(str::trim)
      .filter(|entry| !entry.is_empty())
}

fn lists(list: &str, id: u64) -> bool {
   entries(list).any(|entry| entry.parse() == Ok(id))
}

/// `list` without its spaces and empty entries.
fn tidy(list: &str) -> String {
   let bare = list.split_whitespace().collect::<String>();
   entries(&bare).collect::<Vec<_>>().join(", ")
}

fn unsigned(value: &Value, key: &str) -> Option<u64> {
   value.get(key)?.unsigned()
}

fn text(value: &Value, key: &str) -> Option<String> {
   value.get(key)?.text().filter(|text| !text.is_empty())
}

fn on(value: &Value, key: &str) -> bool {
   value.get(key).and_then(|flag| flag.boolean()) == Some(true)
}

fn items(value: &Value, key: &str) -> Vec<Value> {
   value.get(key).map(|list| list.items()).unwrap_or_default()
}

fn ids(value: &Value, key: &str) -> Vec<u64> {
   items(value, key)
      .iter()
      .filter_map(Value::unsigned)
      .collect()
}

/// The first row of `table` whose `column` is `key`.
async fn document(table: &str, column: &str, key: String) -> Option<Value> {
   let query = format!("SELECT CAST(v AS TEXT) FROM {table} WHERE {column} = ? LIMIT 1");
   match sql(query, vec![key]).await {
      Ok(found) => {
         match found.rows.first()?.first()? {
            Cell::Text(text) => Value::parse(text),
            _ => None,
         }
      },
      Err(err) => {
         write(Level::Warn, &format!("reading {table}: {err}"));
         None
      },
   }
}

async fn channel(id: u64) -> Option<Value> {
   document("channels", "substr(k, -20)", format!("{id:020}")).await
}

fn global_name(user: &Value) -> Option<String> {
   text(user, "global_name").or_else(|| text(user, "username"))
}

/// Whether `message` pings the account, as its settings for the server have it.
async fn mentions(message: &Value, guild: Option<u64>, me: u64) -> bool {
   if items(message, "mentions")
      .iter()
      .any(|user| unsigned(user, "id") == Some(me))
   {
      return true;
   }
   let everyone = on(message, "mention_everyone");
   let roles = ids(message, "mention_roles");
   let Some(guild) = guild.filter(|_| everyone || !roles.is_empty()) else {
      return everyone;
   };
   let rules = document(
      "user_guild_settings",
      "coalesce(json_extract(CAST(v AS TEXT), '$.guild_id'), '') || ''",
      guild.to_string(),
   )
   .await;
   let suppressed = |key: &str| rules.as_ref().is_some_and(|rules| on(rules, key));
   if everyone && !suppressed("suppress_everyone") {
      return true;
   }
   if roles.is_empty() || suppressed("suppress_roles") {
      return false;
   }
   document("members", "k", format!("{guild:020}:{me:020}"))
      .await
      .is_some_and(|member| {
         ids(&member, "roles")
            .iter()
            .any(|role| roles.contains(role))
      })
}

/// Whether `message` came in the DM with its author.
async fn direct(message: &Value, guild: Option<u64>, id: u64) -> bool {
   if guild.is_some() {
      return false;
   }
   if let Some(kind) = unsigned(message, "channel_type") {
      return kind == DM;
   }
   // Someone's first message comes before their DM is in the cache.
   channel(id)
      .await
      .is_none_or(|channel| unsigned(&channel, "type") == Some(DM))
}

/// `content` with the mentions `open` starts as `mark` and the name `name`
/// finds, where it finds one.
async fn named(
   content: String,
   open: &str,
   mark: char,
   name: impl AsyncFn(u64) -> Option<String>,
) -> String {
   let mut out = String::with_capacity(content.len());
   let mut rest = content.as_str();
   while let Some(at) = rest.find(open) {
      out.push_str(&rest[..at]);
      rest = &rest[at..];
      let found = match rest[open.len()..].split_once('>') {
         Some((id, after)) if id.bytes().all(|byte| byte.is_ascii_digit()) => {
            match id.parse() {
               Ok(id) => name(id).await.map(|name| (name, after)),
               Err(_) => None,
            }
         },
         _ => None,
      };
      match found {
         Some((name, after)) => {
            out.push(mark);
            out.push_str(&name);
            rest = after;
         },
         None => {
            out.push_str(open);
            rest = &rest[open.len()..];
         },
      }
   }
   out.push_str(rest);
   out
}

async fn body(message: &Value) -> String {
   let content = text(message, "content").unwrap_or_default();
   let content = named(content, "<#", '#', async |id| {
      text(&channel(id).await?, "name")
   })
   .await;
   let mentioned = items(message, "mentions");
   named(content, "<@", '@', async |id| {
      match mentioned
         .iter()
         .find(|user| unsigned(user, "id") == Some(id))
      {
         Some(user) => global_name(user),
         None => global_name(&document("users", "k", format!("{id:020}")).await?),
      }
   })
   .await
}

async fn title(author: &Value, guild: Option<u64>, id: u64) -> String {
   let name = global_name(author).unwrap_or_default();
   if guild.is_none() {
      return name;
   }
   let Some(found) = channel(id).await else {
      return name;
   };
   let place = text(&found, "name").unwrap_or_default();
   let parent = match unsigned(&found, "parent_id") {
      Some(parent) => {
         channel(parent)
            .await
            .and_then(|parent| text(&parent, "name"))
      },
      None => None,
   };
   match parent {
      Some(parent) => format!("{name} (#{place}, {parent})"),
      None => format!("{name} (#{place})"),
   }
}

fn avatar(author: &Value, id: u64) -> String {
   let path = match text(author, "avatar") {
      Some(hash) => format!("avatars/{id}/{hash}.png?size=128"),
      None => format!("embed/avatars/{}.png", (id >> 22) % 6),
   };
   format!("https://cdn.discordapp.com/{path}")
}

fn show(title: &str, body: &str, picture: &str, link: String) {
   let args = format!(
      r#"{{"title":{},"body":{},"picture":{}}}"#,
      json_text(title),
      json_text(body),
      json_text(picture),
   );
   let Ok(shown) = call(Surface::Notices.name(), NoticesOp::Notify.name(), &args) else {
      notify_picture(title, Some(body), false, picture, PictureShape::Square);
      return;
   };
   if let Some(id) = Value::parse(&shown).and_then(|shown| unsigned(&shown, "id")) {
      LINKS.with_borrow_mut(|links| {
         if links.len() >= KEPT {
            links.remove(0);
         }
         links.push((id, link));
      });
   }
}

async fn heard(message: &Value) -> Option<()> {
   let me = current_user()?;
   let id = unsigned(message, "id")?;
   let channel = unsigned(message, "channel_id")?;
   let guild = unsigned(message, "guild_id");
   let author = message.get("author")?;
   let user = unsigned(&author, "id")?;
   text(message, "content")?;
   let options = Options::load();
   let watched =
      guild.is_some_and(|guild| lists(&options.guilds, guild)) || lists(&options.channels, channel);
   let chosen = lists(&options.users, user);
   if user == me
      || !(watched || chosen)
      || current_place().channel == Some(channel) && window_focused().unwrap_or(true)
      || options.respect_silent_pings
         && unsigned(message, "flags").unwrap_or(0) & SUPPRESS_NOTIFICATIONS != 0
      || status::current().await != options.status_to_use.name()
   {
      return None;
   }
   let mentioned = mentions(message, guild, me).await;
   let passes = watched && mentioned
      || chosen
         && (mentioned && options.allow_outside_of_dms || direct(message, guild, channel).await);
   if !passes || LAST.replace(id) == id {
      return None;
   }
   let title = title(&author, guild, channel).await;
   let body = body(message).await;
   let server = guild.map_or_else(|| "@me".to_owned(), |guild| guild.to_string());
   show(
      &title,
      &body,
      &avatar(&author, user),
      format!("discord://-/channels/{server}/{channel}/{id}"),
   );
   if options.notification_sound
      && let Err(err) = call(
         Surface::Audio.name(),
         AudioOp::Play.name(),
         r#"{"sound":"message1","volume":100}"#,
      )
   {
      write(Level::Warn, &format!("playing the sound: {}", err.name()));
   }
   Some(())
}

fn open_notice(payload: &str) {
   let Some(id) = Value::parse(payload).and_then(|pressed| unsigned(&pressed, "id")) else {
      return;
   };
   let link = LINKS.with_borrow_mut(|links| {
      let at = links.iter().position(|(known, _)| *known == id)?;
      Some(links.remove(at).1)
   });
   if let Some(link) = link
      && let Err(err) = open_url(&link)
   {
      write(Level::Warn, &format!("opening a message: {}", err.name()));
   }
}

fn listen_all() -> Vec<Listener> {
   let mut listeners = Vec::new();
   let mut add = |hook: Hook, area: Surface, kind: &str, options: &str| {
      match listen(hook.into(), area.name(), kind, options) {
         Ok(listener) => listeners.push(listener),
         Err(err) => {
            write(
               Level::Warn,
               &format!("no {} {kind} {options}: {}", area.name(), err.name()),
            );
         },
      }
   };
   add(
      Hook::Notice,
      Surface::Notices,
      NoticesKind::Pressed.name(),
      "null",
   );
   for hook in [Hook::GuildMenu, Hook::ChannelMenu, Hook::UserMenu] {
      let Some(kind) = Kind::of(hook) else {
         continue;
      };
      let options = format!(r#"{{"target":"{}"}}"#, kind.name());
      add(hook, Surface::Menus, MenusKind::Rows.name(), &options);
      add(hook, Surface::Menus, MenusKind::Pressed.name(), &options);
   }
   add(
      Hook::Typed,
      Surface::Menus,
      MenusKind::Rows.name(),
      r#"{"target":"thread"}"#,
   );
   listeners
}

const FIELDS: &str = r#"{"fields":{"guilds":{"placeholder":"Separate with commas"},"channels":{"placeholder":"Separate with commas"},"users":{"placeholder":"Separate with commas"}}}"#;

struct BypassStatus;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [gateway, surfaces],
   description: "Still get notifications from specific sources when in do not disturb mode. Right-click on users/channels/guilds to set them to bypass do not disturb mode.",
   version: "1.1.0",
   author: "Inbestigator",
   min_sunbird: "2027.01.02.0130",
   tags: Hook,
   settings: Options,
)]
impl Plugin for BypassStatus {
   async fn init() -> Result<(), String> {
      let _ = call(
         Surface::SettingsPages.name(),
         SettingsPagesOp::StyleFields.name(),
         FIELDS,
      );
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let mut hooks = vec![subscribe(
         Hook::Created.into(),
         Event::MessageCreate.name(),
         all,
      )?];
      match subscribe(
         Hook::Settings.into(),
         Event::UserSettingsProtoUpdate.name(),
         all,
      ) {
         Ok(hook) => hooks.push(hook),
         Err(err) => write(Level::Warn, &format!("no status changes: {}", err.name())),
      }
      HOOKS.set(hooks);
      LISTENERS.set(listen_all());
      Ok(())
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      match tag {
         Hook::Created => {
            heard(&payload.json()).await;
         },
         Hook::Settings => {
            status::update(&payload.json());
         },
         _ => {},
      }
   }

   async fn account_switched(_user: u64) {
      status::forget();
   }

   async fn setting_changed(key: OptionsKey, _options: Options) {
      let kind = match key {
         OptionsKey::Guilds => Kind::Guild,
         OptionsKey::Channels => Kind::Channel,
         OptionsKey::Users => Kind::User,
         _ => return,
      };
      let list = kind.list();
      let tidied = tidy(&list);
      if tidied != list {
         settings::set(kind.key(), &Setting::Text(tidied));
      }
   }

   fn surface_filter(tag: Hook, _area: String, _kind: String, payload: String) -> Option<String> {
      Kind::of(tag)?.row(&payload)
   }

   async fn surface_event(tag: Hook, _area: String, _kind: String, payload: String) {
      match Kind::of(tag) {
         Some(kind) => kind.toggle(&payload),
         None if tag == Hook::Notice => open_notice(&payload),
         None => {},
      }
   }
}
