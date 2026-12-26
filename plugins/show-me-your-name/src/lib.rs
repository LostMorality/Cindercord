//! `ShowMeYourName`: people's names in a format of one's own.
//!
//! The first name goes in place of the one Discord shows, the others after it.
//! Where a name can't be replaced, Discord's own stays and every other name of
//! the format goes after it.

mod format;
mod nicknames;

use std::{
   cell::RefCell,
   collections::{
      HashMap,
      HashSet,
   },
};

use exports::sunbird::plugin::ui_handler::Event as UiEvent;
use format::{
   Kind,
   Part,
   Template,
   color,
   same,
};
use sunbird::plugin::{
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      defer,
      running_on,
      sleep,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   settings::{
      self,
      Choice as Entry,
      Kind as Control,
      Select,
      Spec,
      SwitchSpec,
      Value as Setting,
   },
   storage,
   stores::{
      Cell,
      sql,
   },
   surfaces::call,
   types::{
      Place,
      Platform,
   },
   ui::{
      Decorator,
      MenuTarget,
      Piece,
      Rendered,
      current_place,
      decorate,
   },
};
use sunbird_sdk::{
   Decoration,
   DecorationPart,
   DecorationParts,
   DecorationsOp,
   Detail,
   Event,
   Surface,
};

const FORMAT: &str = "{custom, friend, nick} [{display}] (@{user})";
const NAME_COLOR: &str = "Role-25";

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "messageHeaders",
      title = "Messages",
      description = "Display custom name format in messages.",
      default = true
   )]
   messages:           bool,
   #[setting(
      key = "replies",
      title = "Replies",
      description = "Display custom name format in replies.",
      default = true
   )]
   replies:            bool,
   #[setting(
      key = "mentions",
      title = "Mentions",
      description = "Display custom name format in mentions.",
      default = true
   )]
   mentions:           bool,
   #[setting(
      key = "memberList",
      title = "Member List",
      description = "Display the first available name listed in your custom name format in the \
                     members list and DMs list.",
      default = true
   )]
   member_list:        bool,
   #[setting(
      key = "discriminators",
      title = "Discriminators",
      description = "Append discriminators to usernames for bots. Discriminators were deprecated \
                     for users, but are still used for bots. By default, a bot's username is \
                     equivalent to a user's global name, therefore multiple bots can have the \
                     same username. Appending discriminators makes them unique again.",
      default = true
   )]
   discriminators:     bool,
   #[setting(
      key = "hideDefaultAtSign",
      title = "Hide Default At Sign",
      description = "Hide the default \"@\" symbol before the name in mentions. Only applied if \
                     the feature is enabled.",
      default = false
   )]
   hide_at:            bool,
   #[setting(
      key = "removeDuplicates",
      title = "Remove Duplicates",
      description = "If any of the names are equivalent, remove them, leaving only the unique \
                     names.",
      default = true
   )]
   remove_duplicates:  bool,
   #[setting(
      key = "nameSeparator",
      title = "Name Separator",
      description = "The separator to use between names. The default is a single space.",
      default = " "
   )]
   separator:          String,
   #[setting(
      key = "friendNameOnlyInDirectMessages",
      title = "Friend Name Only In Direct Messages",
      description = "Only display friend names when in DMs, and not in servers.",
      default = false
   )]
   friend_only_in_dms: bool,
   #[setting(
      key = "customNameOnlyInDirectMessages",
      title = "Custom Name Only In Direct Messages",
      description = "Only display custom names when in DMs, and not in servers.",
      default = false
   )]
   custom_only_in_dms: bool,
   #[setting(
      key = "includedNames",
      title = "Included Names",
      description = "The order to display usernames, display names, nicknames, friend names, and custom names. Use the following placeholders: {user}, {display}, {nick}, {friend}, {custom}. You can provide multiple name options to use as fallbacks if one is unavailable by separating them with commas as such: {custom, friend, nick}. You can have up to three prefixes and three suffixes per name.",
      default = FORMAT
   )]
   included:           String,
   #[setting(
      key = "customNameColor",
      title = "Custom Name Color",
      description = "The color to use for the custom name you assigned a user if it's not the first displayed. Accepts a hex color, rgb() or a basic CSS color name. Use \"Role\" to follow the user's top role color. Use \"Role+-#\" to adjust the brightness by that percentage (ex: \"Role+15\")",
      default = NAME_COLOR
   )]
   custom_color:       String,
   #[setting(
      key = "friendNameColor",
      title = "Friend Name Color",
      description = "The color to use for a friend's nickname if it's not the first displayed. Accepts a hex color, rgb() or a basic CSS color name. Use \"Role\" to follow the user's top role color. Use \"Role+-#\" to adjust the brightness by that percentage (ex: \"Role+15\")",
      default = NAME_COLOR
   )]
   friend_color:       String,
   #[setting(
      key = "nicknameColor",
      title = "Nickname Color",
      description = "The color to use for the nickname if it's not the first displayed. Accepts a hex color, rgb() or a basic CSS color name. Use \"Role\" to follow the user's top role color. Use \"Role+-#\" to adjust the brightness by that percentage (ex: \"Role+15\")",
      default = NAME_COLOR
   )]
   nick_color:         String,
   #[setting(
      key = "displayNameColor",
      title = "Display Name Color",
      description = "The color to use for the display name if it's not the first displayed. Accepts a hex color, rgb() or a basic CSS color name. Use \"Role\" to follow the user's top role color. Use \"Role+-#\" to adjust the brightness by that percentage (ex: \"Role+15\")",
      default = NAME_COLOR
   )]
   display_color:      String,
   #[setting(
      key = "usernameColor",
      title = "Username Color",
      description = "The color to use for the username if it's not the first displayed. Accepts a hex color, rgb() or a basic CSS color name. Use \"Role\" to follow the user's top role color. Use \"Role+-#\" to adjust the brightness by that percentage (ex: \"Role+15\")",
      default = NAME_COLOR
   )]
   user_color:         String,
}

/// Settings from before the page had the original's.
const OLD_STYLE: &str = "style";
const OLD_COLOR: &str = "color";
const OLD_CUSTOM: &str = "customColor";
const OLD_ALWAYS: &str = "always";
const MOVED: &str = "movedOldSettings";

/// Carries over what the page of older versions was set to, once.
fn move_old() {
   if storage::get(MOVED).is_some() {
      return;
   }
   let select = |values: &[&str], default: &str| {
      Control::Select(Select {
         options: values
            .iter()
            .map(|value| {
               Entry {
                  value: (*value).to_owned(),
                  label: (*value).to_owned(),
               }
            })
            .collect(),
         default: default.to_owned(),
      })
   };
   let mut page = Options::specs().to_vec();
   page.extend(
      [
         (
            OLD_STYLE,
            select(&["plain", "at", "parens", "dot"], "plain"),
         ),
         (
            OLD_COLOR,
            select(&["muted", "light", "blurple", "custom"], "muted"),
         ),
         (OLD_CUSTOM, Control::Text("#f0b232".to_owned())),
         (
            OLD_ALWAYS,
            Control::Switch(SwitchSpec {
               default: false,
               holds:   None,
            }),
         ),
      ]
      .map(|(key, kind)| {
         Spec {
            key: key.to_owned(),
            title: key.to_owned(),
            description: None,
            kind,
         }
      }),
   );
   settings::define(&page);
   let text = |key: &str| {
      match settings::get(key) {
         Setting::Text(text) => text,
         _ => String::new(),
      }
   };
   let username = match text(OLD_STYLE).as_str() {
      "at" => Some("@{user}"),
      "parens" => Some("({user})"),
      "dot" => Some("·{user}"),
      _ => None,
   };
   if let Some(username) = username {
      let format = FORMAT.replace("(@{user})", username);
      settings::set("includedNames", &Setting::Text(format));
   }
   let color = match text(OLD_COLOR).as_str() {
      "light" => Some("#dbdee1".to_owned()),
      "blurple" => Some("#5865f2".to_owned()),
      "custom" => {
         let color = text(OLD_CUSTOM);
         Some(format!("#{}", color.trim().trim_start_matches('#')))
      },
      _ => None,
   };
   if let Some(color) = color {
      settings::set("usernameColor", &Setting::Text(color));
   }
   if matches!(settings::get(OLD_ALWAYS), Setting::Switch(true)) {
      settings::set("removeDuplicates", &Setting::Switch(false));
   }
   let _ = storage::set(MOVED, "true");
   Options::define();
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   MemberList,
   MessageHeaders,
   MemberUpdate,
   UserUpdate,
   Relationship,
   Roles,
   /// Decorations are kept per user, so they are drawn anew in another server.
   Watch,
   /// The nickname row on people, and presses on it.
   Rows,
   Pressed,
   /// The same as two rows, for hosts without the `menus` surface.
   Add,
   Change,
   /// The nickname dialog.
   Dialog,
   Nickname,
   Reset,
   Cancel,
   Save,
}

/// Someone's names in one server, or in private channels.
struct Known {
   username:      String,
   display:       Option<String>,
   discriminator: Option<String>,
   nick:          Option<String>,
   friend:        Option<String>,
   roles:         Vec<u64>,
}

/// A server, `None` for private channels, and someone in it.
type Spot = (Option<u64>, u64);

#[derive(Default)]
struct State {
   hooks:    Vec<Subscription>,
   members:  Option<Decorator>,
   headers:  Option<Decorator>,
   options:  Option<Options>,
   parts:    DecorationParts,
   template: Template,
   users:    HashMap<Spot, Known>,
   loading:  HashSet<Spot>,
   pending:  Vec<Spot>,
   /// Each role's place and color by server.
   roles:    HashMap<u64, HashMap<u64, (i64, u32)>>,
   guild:    Option<u64>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
}

/// Phoenix stores people a moment after it first draws them.
const RETRIES_MS: [u32; 3] = [3000, 10_000, 30_000];
const MAX_USERS: usize = 20_000;
/// How often the open server is looked at.
const WATCH_MS: u32 = 500;

/// Whether message headers draw text, which only Desktop Phoenix on Windows and
/// Linux does.
fn headers_draw() -> bool {
   matches!(running_on(), Platform::Windows | Platform::Linux)
}

impl State {
   fn invalidate(&self, user: Option<u64>) {
      for decorator in [&self.members, &self.headers].into_iter().flatten() {
         decorator.invalidate(user);
      }
   }

   fn show(&mut self, place: Hook, enabled: bool) {
      let (slot, decoration) = match place {
         Hook::MessageHeaders => (&mut self.headers, Decoration::AuthorName),
         _ => (&mut self.members, Decoration::MemberName),
      };
      if !enabled {
         *slot = None;
      } else if slot.is_none() {
         // Below other decorators' 0, so the names sit right after Discord's.
         match decorate(place.into(), decoration.name(), -1) {
            Ok(decorator) => *slot = Some(decorator),
            Err(err) => {
               write(
                  Level::Warn,
                  &format!("{} names are off: {err:?}", decoration.name()),
               )
            },
         }
      }
   }

   fn apply(&mut self, options: Options) {
      let quoted = (options.replies && self.parts.has(DecorationPart::ReplyName))
         || (options.mentions && self.parts.has(DecorationPart::MentionName));
      self.show(
         Hook::MessageHeaders,
         headers_draw() && (options.messages || quoted),
      );
      self.show(Hook::MemberList, options.member_list);
      // The original doesn't take a wrong format either.
      self.template = Template::parse(&options.included)
         .or_else(|| Template::parse(FORMAT))
         .unwrap_or_default();
      self.options = Some(options);
      self.invalidate(None);
   }

   /// The color of the highest role of `known` that has one.
   fn role_color(&self, guild: Option<u64>, known: &Known) -> Option<u32> {
      let roles = self.roles.get(&guild?)?;
      known
         .roles
         .iter()
         .filter_map(|role| roles.get(role))
         .filter(|(_, color)| *color != 0)
         .max_by_key(|(position, _)| *position)
         .map(|(_, color)| *color)
   }

   /// The names of `user` in the format's order, and the one Discord shows.
   fn names(&self, guild: Option<u64>, user: u64) -> Option<(Vec<Part>, &str)> {
      let options = self.options.as_ref()?;
      let known = self.users.get(&(guild, user))?;
      let in_guild = guild.is_some();
      let find = |kind: Kind| {
         match kind {
            Kind::Custom if in_guild && options.custom_only_in_dms => None,
            Kind::Custom => nicknames::of(user),
            Kind::Friend if in_guild && options.friend_only_in_dms => None,
            Kind::Friend => known.friend.clone(),
            Kind::Nick => known.nick.clone(),
            Kind::Display => known.display.clone(),
            Kind::User => {
               Some(match &known.discriminator {
                  Some(number) if options.discriminators => {
                     format!("{}#{number}", known.username)
                  },
                  _ => known.username.clone(),
               })
            },
         }
      };
      // The name Discord shows here itself.
      let shown = if in_guild { &known.nick } else { &known.friend }
         .as_ref()
         .or(known.display.as_ref())
         .unwrap_or(&known.username);
      Some((self.template.names(find, options.remove_duplicates), shown))
   }

   /// What `tag` draws at the name of `user`, having told the host what stands
   /// in for the name itself.
   fn draw(&self, tag: Hook, guild: Option<u64>, user: u64) -> Option<Vec<Piece>> {
      let options = self.options.as_ref()?;
      let (names, shown) = self.names(guild, user)?;
      let first = names.first()?.name.clone();
      let headers = tag == Hook::MessageHeaders;
      // Rows of the DM list keep their name, so there the first goes after it.
      let replaces = self.parts.has(DecorationPart::Name) && (headers || guild.is_some());
      let whole = whole(&names, &options.separator);
      let mention = if options.hide_at {
         whole.clone()
      } else {
         format!("@{whole}")
      };
      let detail = Detail {
         name: (replaces && first != shown && (!headers || options.messages))
            .then_some(first.as_str()),
         reply_name: (headers && options.replies).then_some(whole.as_str()),
         mention_name: (headers && options.mentions).then_some(mention.as_str()),
         ..Detail::default()
      };
      if (replaces || headers)
         && let Err(err) = call(
            Surface::Decorations.name(),
            DecorationsOp::Detail.name(),
            &detail.json(),
         )
         && replaces
      {
         write(Level::Warn, &format!("names stay: {}", err.name()));
      }
      if headers && !options.messages {
         return Some(Vec::new());
      }
      let mut names = names.into_iter().enumerate().collect::<Vec<_>>();
      if !headers && headers_draw() {
         // Where only the member list draws names, it gets the whole format.
         names.truncate(1);
      }
      let shown = if replaces { &first } else { shown };
      if let Some(at) = names.iter().position(|(_, part)| same(&part.name, shown)) {
         names.remove(at);
      }
      Some(self.pieces(guild, user, names))
   }

   /// `names` after the first place, each in its color.
   fn pieces(&self, guild: Option<u64>, user: u64, names: Vec<(usize, Part)>) -> Vec<Piece> {
      let (Some(options), Some(known)) = (&self.options, self.users.get(&(guild, user))) else {
         return Vec::new();
      };
      let role = self.role_color(guild, known);
      // Pieces already stand a space apart.
      let separator = options.separator.trim();
      names
         .into_iter()
         .map(|(at, part)| {
            let setting = match part.kind {
               // The first name has the role's own color and nothing around it.
               _ if at == 0 => "Role",
               Kind::Custom => &options.custom_color,
               Kind::Friend => &options.friend_color,
               Kind::Nick => &options.nick_color,
               Kind::Display => &options.display_color,
               Kind::User => &options.user_color,
            };
            let mut text = String::new();
            if !separator.is_empty() {
               text.push_str(separator);
               text.push(' ');
            }
            if at == 0 {
               text.push_str(&part.name);
            } else {
               text.extend([part.prefix, part.name, part.suffix]);
            }
            Piece {
               text,
               color: color(setting, role),
               icons: Vec::new(),
            }
         })
         .collect()
   }
}

/// `names` as one line, for places that draw no pieces.
fn whole(names: &[Part], separator: &str) -> String {
   let mut whole = String::new();
   for (at, part) in names.iter().enumerate() {
      if at == 0 {
         whole.push_str(&part.name);
      } else {
         whole.extend([separator, &part.prefix, &part.name, &part.suffix]);
      }
   }
   whole.trim().to_owned()
}

fn text(value: &Value, key: &str) -> Option<String> {
   value.get(key)?.text().filter(|text| !text.is_empty())
}

fn ids(value: &Value, key: &str) -> Vec<u64> {
   value
      .get(key)
      .map(|ids| ids.items())
      .unwrap_or_default()
      .iter()
      .filter_map(Value::unsigned)
      .collect()
}

/// The document `key` of `table`. Right after the first login the store is not
/// there yet, so a failed read counts as one not stored yet.
async fn document(table: &str, key: String) -> Option<Value> {
   let rows = sql(
      format!("SELECT CAST(v AS TEXT) FROM {table} WHERE k = ? LIMIT 1"),
      vec![key],
   )
   .await
   .ok()?;
   match rows.rows.first()?.first()? {
      Cell::Text(text) => Value::parse(text),
      Cell::Blob(bytes) => Value::parse(std::str::from_utf8(bytes).ok()?),
      _ => None,
   }
}

/// `(username, global_name)` as the cache holds them.
async fn cached(user: u64) -> Option<(String, Option<String>)> {
   let found = document("users", format!("{user:020}")).await?;
   Some((text(&found, "username")?, text(&found, "global_name")))
}

/// A bot's display name is its username, told apart by its number.
fn account_names(user: &Value) -> Option<(String, Option<String>, Option<String>)> {
   let username = text(user, "username")?;
   let bot = user.get("bot").and_then(|bot| bot.boolean()) == Some(true);
   let number = text(user, "discriminator")
      .filter(|number| bot && number.parse::<u32>().is_ok_and(|number| number != 0));
   let display = if number.is_some() {
      Some(username.clone())
   } else {
      text(user, "global_name")
   };
   Some((username, display, number))
}

/// A role's id with its place and color.
fn role_look(role: &Value) -> Option<(u64, (i64, u32))> {
   Some((role.get("id")?.unsigned()?, look(role)))
}

/// A role's place and color.
fn look(role: &Value) -> (i64, u32) {
   let color = role
      .get("color")
      .and_then(|color| color.unsigned())
      .unwrap_or(0);
   let position = role
      .get("position")
      .and_then(|position| position.number())
      .unwrap_or(0.0);
   #[expect(
      clippy::cast_possible_truncation,
      reason = "a server has 250 roles at most"
   )]
   let position = position as i64;
   (position, u32::try_from(color).unwrap_or(0) & 0x00FF_FFFF)
}

/// The roles of `guild` where newer builds keep them, in a table of their own.
async fn stored_roles(guild: u64) -> Option<HashMap<u64, (i64, u32)>> {
   let found = sql(
      "SELECT k, CAST(v AS TEXT) FROM roles WHERE k > ? AND k < ?".to_owned(),
      vec![format!("{guild:020}:"), format!("{guild:020};")],
   )
   .await
   .map_err(|err| {
      if !err.contains("no such table") {
         write(Level::Warn, &format!("role colors of {guild}: {err}"));
      }
   })
   .ok()?;
   let roles = found
      .rows
      .iter()
      .filter_map(|row| {
         let [Cell::Text(key), Cell::Text(role)] = row.as_slice() else {
            return None;
         };
         let id = key.rsplit(':').next()?.parse().ok()?;
         Some((id, look(&Value::parse(role)?)))
      })
      .collect();
   Some(roles)
}

async fn load_roles(guild: u64) {
   if STATE.with_borrow(|state| state.roles.contains_key(&guild)) {
      return;
   }
   let Some(server) = document("guilds", format!("{guild:020}")).await else {
      return;
   };
   let mut roles = server
      .get("roles")
      .map(|roles| roles.items())
      .unwrap_or_default()
      .iter()
      .filter_map(role_look)
      .collect::<HashMap<_, _>>();
   if roles.is_empty() {
      roles = stored_roles(guild).await.unwrap_or_default();
   }
   // Every server has a role, so none means they aren't stored yet.
   if roles.is_empty() {
      return;
   }
   STATE.with_borrow_mut(|state| state.roles.insert(guild, roles));
}

async fn load((guild, user): Spot) -> Option<()> {
   let key = || format!("{user:020}");
   let mut found = document("users", key()).await;
   for wait in RETRIES_MS {
      if found.is_some() {
         break;
      }
      sleep(wait).await;
      found = document("users", key()).await;
   }
   let (username, display, discriminator) = account_names(&found?)?;
   let friend = document("relationships", key())
      .await
      .and_then(|relationship| text(&relationship, "nickname"));
   let member = match guild {
      Some(guild) => {
         load_roles(guild).await;
         document("members", format!("{guild:020}:{user:020}")).await
      },
      None => None,
   };
   let known = Known {
      username,
      display,
      discriminator,
      nick: member.as_ref().and_then(|member| text(member, "nick")),
      friend,
      roles: member
         .map(|member| ids(&member, "roles"))
         .unwrap_or_default(),
   };
   STATE.with_borrow_mut(|state| {
      if state.users.len() >= MAX_USERS {
         state.users.clear();
      }
      state.users.insert((guild, user), known);
      state.invalidate(Some(user));
   });
   Some(())
}

/// Reads who was drawn without being known yet.
async fn read_pending() {
   let spots = STATE.with_borrow_mut(|state| std::mem::take(&mut state.pending));
   for spot in spots {
      load(spot).await;
      STATE.with_borrow_mut(|state| state.loading.remove(&spot));
   }
}

async fn watch() {
   loop {
      let guild = current_place().guild;
      STATE.with_borrow_mut(|state| {
         if state.guild != guild {
            state.guild = guild;
            state.invalidate(None);
         }
      });
      sleep(WATCH_MS).await;
   }
}

/// Takes in a role made, changed or deleted. The cache can still hold the old
/// one, so a server read already is changed here, not read again.
fn follow_role(guild: Option<u64>, json: &Value) {
   STATE.with_borrow_mut(|state| {
      let Some(roles) = guild.and_then(|guild| state.roles.get_mut(&guild)) else {
         return;
      };
      if let Some((id, look)) = json.get("role").and_then(|role| role_look(&role)) {
         roles.insert(id, look);
      } else if let Some(id) = json.get("role_id").and_then(|id| id.unsigned()) {
         roles.remove(&id);
      }
      state.invalidate(None);
   });
}

/// Takes in new names Discord tells of, which its cache only has later.
fn follow(tag: Hook, payload: &Payload) {
   let json = payload.json();
   let guild = payload
      .guild()
      .or_else(|| json.get("guild_id").and_then(|id| id.unsigned()));
   if tag == Hook::Roles {
      follow_role(guild, &json);
      return;
   }
   let account = if tag == Hook::MemberUpdate {
      json.get("user")
   } else {
      None
   };
   let account = account.as_ref().unwrap_or(&json);
   let Some(user) = account.get("id").and_then(|id| id.unsigned()) else {
      return;
   };
   let names = (tag != Hook::Relationship)
      .then(|| account_names(account))
      .flatten();
   STATE.with_borrow_mut(|state| {
      for ((place, _), known) in state.users.iter_mut().filter(|((_, id), _)| *id == user) {
         if let Some((username, display, discriminator)) = &names {
            known.username.clone_from(username);
            known.display.clone_from(display);
            known.discriminator.clone_from(discriminator);
         }
         match tag {
            Hook::MemberUpdate if *place == guild => {
               known.nick = text(&json, "nick");
               known.roles = ids(&json, "roles");
            },
            Hook::Relationship => known.friend = text(&json, "nickname"),
            _ => {},
         }
      }
      state.invalidate(Some(user));
   });
}

struct ShowMeYourName;

#[sunbird_sdk::plugin(
   grants: [gateway, surfaces],
   description: "Display any permutation of custom nicknames, friend nicknames, server nicknames, display names, and usernames in chat.",
   version: "0.3.0",
   min_sunbird: "2026.12.24.0100",
   author: "vimjoyer",
   tags: Hook,
   settings: Options,
)]
impl Plugin for ShowMeYourName {
   async fn init() -> Result<(), String> {
      move_old();
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let mut hooks = Vec::new();
      for (hook, event) in [
         (Hook::MemberUpdate, Event::GuildMemberUpdate.name()),
         (Hook::UserUpdate, Event::UserUpdate.name()),
         (Hook::Relationship, "RELATIONSHIP_ADD"),
         (Hook::Relationship, "RELATIONSHIP_UPDATE"),
         (Hook::Relationship, "RELATIONSHIP_REMOVE"),
         (Hook::Roles, "GUILD_ROLE_CREATE"),
         (Hook::Roles, "GUILD_ROLE_UPDATE"),
         (Hook::Roles, "GUILD_ROLE_DELETE"),
      ] {
         match subscribe(hook.into(), event, all) {
            Ok(subscription) => hooks.push(subscription),
            Err(err) => write(Level::Warn, &format!("{event} is not tracked: {err:?}")),
         }
      }
      nicknames::start();
      let options = Options::load();
      let parts = call(
         Surface::Decorations.name(),
         DecorationsOp::Supports.name(),
         "null",
      )
      .map(DecorationParts::new)
      .unwrap_or_default();
      STATE.with_borrow_mut(|state| {
         state.hooks = hooks;
         state.parts = parts;
         state.guild = current_place().guild;
         state.apply(options);
      });
      defer(Hook::Watch.into(), 0);
      Ok(())
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      follow(tag, payload);
   }

   fn render(tag: Hook, id: u64) -> Option<Rendered> {
      let guild = current_place().guild;
      let (pieces, load) = STATE.with_borrow_mut(|state| {
         if state.users.contains_key(&(guild, id)) {
            return (state.draw(tag, guild, id), false);
         }
         let load = state.loading.insert((guild, id));
         if load {
            state.pending.push((guild, id));
         }
         (None, load)
      });
      if load {
         defer(tag.into(), id);
      }
      Some(Rendered {
         pieces: pieces?,
         tint:   None,
      })
   }

   async fn deferred(tag: Hook, _id: u64) {
      if tag == Hook::Watch {
         watch().await;
      } else {
         read_pending().await;
      }
   }

   async fn account_switched(_user: u64) {
      STATE.with_borrow_mut(|state| {
         state.users.clear();
         state.invalidate(None);
      });
   }

   fn menu_action_visible(tag: Hook, _target: MenuTarget, id: u64) -> bool {
      nicknames::shows(tag, id)
   }

   async fn menu_action(_tag: Hook, _child: Option<u32>, _target: MenuTarget, id: u64) {
      nicknames::open(id).await;
   }

   fn surface_filter(_tag: Hook, _area: String, _kind: String, payload: String) -> Option<String> {
      nicknames::rows(&payload)
   }

   async fn surface_event(_tag: Hook, _area: String, _kind: String, payload: String) {
      if let Some(user) = nicknames::pressed(&payload) {
         nicknames::open(user).await;
      }
   }

   async fn ui_event(tag: Hook, event: UiEvent, _place: Place) {
      if let Some(user) = nicknames::dialog_event(tag, event) {
         STATE.with_borrow(|state| state.invalidate(Some(user)));
      }
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      STATE.with_borrow_mut(|state| state.apply(options));
   }
}
