//! Port of Equicord's ShowRolesInChat by luca.beyer.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/showRolesInChat

mod compact;

use std::{
   cell::RefCell,
   cmp::Reverse,
   collections::{
      HashMap,
      HashSet,
   },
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
      sleep,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   storage,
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
      Decorator,
      Glyph,
      GlyphArt,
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
   DecorationsKind,
   DecorationsOp,
   Detail,
   Event,
   MenusKind,
   PieceDetail,
   Surface,
   USER_SETTINGS,
   UserSettings,
   WindowKind,
};

const SHIELD: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M20.3 5.41h-.39c-.84 0-1.52-.65-1.52-1.46v-.3c0-.9-.77-1.65-1.71-1.65H7.31c-.94 0-1.71.74-1.71 1.65v.3c0 .81-.68 1.46-1.52 1.46H3.7c-.94 0-1.7.73-1.7 1.64v3.52l.01.49c.05 3.11.94 4.69 2.92 6.63C6.72 19.46 11.58 22 11.99 22c.41 0 5.27-2.54 7.06-4.31 1.98-1.95 2.92-3.53 2.92-6.63L22 7.05c0-.9-.76-1.64-1.7-1.64Zm-8.32.03a3.15 3.15 0 1 1-.01 6.3 3.15 3.15 0 0 1 .01-6.3Zm4.52 11.67c-.97.68-2.86 1.62-3.87 2.11-.42.2-.91.2-1.33 0a40.17 40.17 0 0 1-3.82-2.1.87.87 0 0 1-.37-.85c.42-2.69 2.46-3.21 4.89-3.21 2.43 0 4.4.68 4.87 3.08a.97.97 0 0 1-.38.98l.01-.01Z"/></svg>"#;
/// The original cuts a name at 120 pixels, about this many characters.
const NAME_MAX: usize = 20;
/// The original's icon of the row that hides a role.
const EYE_SLASH: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M1.3 21.3a1 1 0 1 0 1.4 1.4l20-20a1 1 0 0 0-1.4-1.4l-20 20ZM3.16 16.05c.18.24.53.26.74.05l.72-.72c.18-.18.2-.45.05-.66a15.7 15.7 0 0 1-1.43-2.52.48.48 0 0 1 0-.4c.4-.9 1.18-2.37 2.37-3.72C7.13 6.38 9.2 5 12 5c.82 0 1.58.12 2.28.33.18.05.38 0 .52-.13l.8-.8c.25-.25.18-.67-.15-.79A9.79 9.79 0 0 0 12 3C4.89 3 1.73 10.11 1.11 11.7a.83.83 0 0 0 0 .6c.25.64.9 2.15 2.05 3.75Z"/><path d="M8.18 10.81c-.13.43.36.65.67.34l2.3-2.3c.31-.31.09-.8-.34-.67a4 4 0 0 0-2.63 2.63ZM12.85 15.15c-.31.31-.09.8.34.67a4.01 4.01 0 0 0 2.63-2.63c.13-.43-.36-.65-.67-.34l-2.3 2.3Z"/><path d="M9.72 18.67a.52.52 0 0 0-.52.13l-.8.8c-.25.25-.18.67.15.79 1.03.38 2.18.61 3.45.61 7.11 0 10.27-7.11 10.89-8.7a.83.83 0 0 0 0-.6c-.25-.64-.9-2.15-2.05-3.75a.49.49 0 0 0-.74-.05l-.72.72a.51.51 0 0 0-.05.66 15.7 15.7 0 0 1 1.43 2.52c.06.13.06.27 0 .4-.4.9-1.18 2.37-2.37 3.72C16.87 17.62 14.8 19 12 19c-.82 0-1.58-.12-2.28-.33Z"/></svg>"#;
const UNHIDE_MENU: &str = "unhide-menu";
/// Before the id of a hidden role in the id of its row.
const UNHIDE: &str = "unhide-";
const EXCLUDED: &str = "excludedRoles";
const TOGGLE: &str = "toggle";
/// Discord writes what a new connection told it to its cache within this.
const CACHE_LAG_MS: u32 = 10_000;
/// People remembered, past which they are read again.
const MOST: usize = 8192;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Shield,
   Name,
   Load,
   Rows,
   Pressed,
   Opened,
   Pill,
   Message,
   Member,
   Members,
   Role,
   RoleGone,
   Settings,
   Ready,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "showBots",
      title = "Show Bots",
      description = "Whether to show the highest role on bots.",
      default = false
   )]
   bots:   bool,
   #[setting(
      key = "useRoleColor",
      title = "Use Role Color",
      description = "Use the role's color for the icon.",
      default = true
   )]
   colors: bool,
}

struct Role {
   id:       u64,
   name:     String,
   color:    u32,
   position: i64,
}

impl Role {
   fn of(json: &Value) -> Option<Self> {
      Some(Self {
         id:       unsigned(json, "id")?,
         name:     json.get("name")?.text()?,
         color:    unsigned(json, "color")
            .and_then(|color| u32::try_from(color).ok())
            .unwrap_or(0),
         position: json
            .get("position")
            .and_then(|position| position.integer())
            .unwrap_or(0),
      })
   }
}

#[derive(Default)]
struct State {
   bots_shown: bool,
   colors:     bool,
   compact:    bool,
   /// Whether the shield draws the name too, in one pill.
   pills:      bool,
   excluded:   Vec<String>,
   guild:      Option<u64>,
   /// The roles of each server seen, highest first.
   roles:      HashMap<u64, Vec<Role>>,
   /// The roles of each person by server, `None` for one the client keeps no
   /// member of.
   people:     HashMap<(u64, u64), Option<Vec<u64>>>,
   bots:       HashMap<u64, bool>,
   asked:      HashSet<(u64, u64)>,
   /// Counts the times all this was forgotten, so that a read from before
   /// keeps nothing.
   forgotten:  u32,
   /// Counts the account switches and the settings Discord sent, for the
   /// settings read before one.
   switches:   u32,
   /// The shield and the name after it, which a header draws only one of when
   /// they come together.
   decorators: Vec<Decorator>,
   listeners:  Vec<Listener>,
   hooks:      Vec<Subscription>,
}

impl State {
   fn redraw(&self, user: Option<u64>) {
      for decorator in &self.decorators {
         decorator.invalidate(user);
      }
   }

   fn excludes(&self, role: u64) -> bool {
      let role = role.to_string();
      self.excluded.contains(&role)
   }

   /// The highest role of `user` in `guild` that is not hidden.
   fn highest(&self, guild: u64, user: u64) -> Option<&Role> {
      if !self.bots_shown && self.bots.get(&user).copied().unwrap_or(false) {
         return None;
      }
      let own = self.people.get(&(guild, user))?.as_ref()?;
      self
         .roles
         .get(&guild)?
         .iter()
         .find(|role| own.contains(&role.id) && !self.excludes(role.id))
   }

   /// The rows of the menu on the role of `user` in `guild`, if one shows.
   fn menu(&self, guild: u64, user: u64) -> Option<String> {
      let role = self.highest(guild, user)?;
      let own = self.people.get(&(guild, user))?.as_ref()?;
      let hidden = self
         .roles
         .get(&guild)?
         .iter()
         .filter(|role| own.contains(&role.id) && self.excludes(role.id))
         .map(|role| {
            format!(
               r#"{{"id":"{UNHIDE}{}","label":{}}}"#,
               role.id,
               role.name.to_json()
            )
         })
         .collect::<Vec<_>>();
      let mut rows = vec![format!(
         r#"{{"id":"{TOGGLE}-{}","label":"Hide Role in Chat","icon":{}}}"#,
         role.id,
         EYE_SLASH.to_owned().to_json()
      )];
      if !hidden.is_empty() {
         rows.push(format!(
            r#"{{"id":"{UNHIDE_MENU}","label":"Unhide Roles in Chat","keep":true,"children":[{}]}}"#,
            hidden.join(",")
         ));
      }
      Some(format!(r#"{{"rows":[{}]}}"#, rows.join(",")))
   }

   /// Keeps the roles of `user`, and whether they are others than before.
   fn learn(&mut self, guild: u64, user: u64, roles: Vec<u64>) -> bool {
      if self.people.len() >= MOST {
         self.people.clear();
      }
      let roles = Some(roles);
      if self.people.get(&(guild, user)) == Some(&roles) {
         return false;
      }
      self.people.insert((guild, user), roles);
      true
   }

   fn toggle(&mut self, role: u64) {
      let role = role.to_string();
      let count = self.excluded.len();
      self.excluded.retain(|known| *known != role);
      if self.excluded.len() == count {
         self.excluded.push(role);
      }
      if let Err(err) = storage::set(EXCLUDED, &self.excluded.to_json()) {
         write(
            Level::Warn,
            &format!("saving the hidden roles: {}", err.name()),
         );
      }
      self.redraw(None);
   }
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
}

fn unsigned(value: &Value, key: &str) -> Option<u64> {
   value.get(key)?.unsigned()
}

fn role_ids(member: &Value) -> Option<Vec<u64>> {
   let roles = member.get("roles")?;
   Some(roles.items().iter().filter_map(Value::unsigned).collect())
}

fn sort(roles: &mut [Role]) {
   roles.sort_by_key(|role| (Reverse(role.position), role.id));
}

fn text(cell: Option<Cell>) -> Option<String> {
   match cell? {
      Cell::Text(text) => Some(text),
      Cell::Blob(bytes) => String::from_utf8(bytes).ok(),
      _ => None,
   }
}

async fn row(table: &str, key: String) -> Option<Value> {
   let rows = sql(
      format!("SELECT CAST(v AS TEXT) FROM {table} WHERE k = ? LIMIT 1"),
      vec![key],
   )
   .await
   .ok()?;
   Value::parse(&text(rows.rows.into_iter().next()?.into_iter().next())?)
}

/// The roles of `guild` as the client keeps them: in a table of their own, or
/// in older builds with the server.
async fn read_roles(guild: u64) -> Vec<Role> {
   let stored = sql(
      "SELECT substr(k, 22), CAST(v AS TEXT) FROM roles WHERE k > ? AND k < ?".to_owned(),
      vec![format!("{guild:020}:"), format!("{guild:020};")],
   )
   .await;
   let mut roles = stored
      .map(|stored| stored.rows)
      .unwrap_or_default()
      .into_iter()
      .filter_map(|row| {
         let mut cells = row.into_iter();
         let id = text(cells.next())?.parse::<u64>().ok()?;
         let role = Value::parse(&text(cells.next())?)?;
         role.set("id", &format!("\"{id}\""));
         Role::of(&role)
      })
      .collect::<Vec<_>>();
   if roles.is_empty() {
      let server = row("guilds", format!("{guild:020}")).await;
      if let Some(kept) = server.and_then(|server| server.get("roles")) {
         roles = kept
            .items()
            .into_iter()
            .chain(kept.entries().into_iter().map(|(_, role)| role))
            .filter_map(|role| Role::of(&role))
            .collect();
      }
   }
   sort(&mut roles);
   roles
}

/// Reads what drawing `user` in `guild` still lacks.
async fn load(guild: u64, user: u64) {
   let forgotten = STATE.with_borrow(|state| state.forgotten);
   if !STATE.with_borrow(|state| state.roles.contains_key(&guild)) {
      let roles = read_roles(guild).await;
      STATE.with_borrow_mut(|state| {
         if state.forgotten == forgotten {
            state.roles.entry(guild).or_insert(roles);
         }
      });
   }
   let member = row("members", format!("{guild:020}:{user:020}"))
      .await
      .and_then(|member| role_ids(&member));
   let bot = row("users", format!("{user:020}"))
      .await
      .and_then(|user| user.get("bot")?.boolean());
   STATE.with_borrow_mut(|state| {
      state.asked.remove(&(guild, user));
      if state.forgotten == forgotten {
         state.people.entry((guild, user)).or_insert(member);
         // Discord says nothing of it for people.
         state.bots.entry(user).or_insert(bot.unwrap_or(false));
      }
      state.redraw(Some(user));
   });
}

async fn read_compact() {
   let switches = STATE.with_borrow(|state| state.switches);
   let compact = sql(USER_SETTINGS.to_owned(), Vec::new())
      .await
      .ok()
      .and_then(|rows| rows.rows.into_iter().next()?.into_iter().next())
      .and_then(|cell| {
         match cell {
            Cell::Blob(proto) => compact::read(&proto),
            _ => None,
         }
      });
   STATE.with_borrow_mut(|state| {
      if state.switches == switches {
         state.compact = compact.unwrap_or(false);
      }
   });
}

fn on_member(guild: u64, member: &Value, user: Option<&Value>) {
   let Some(user) = user else {
      return;
   };
   let Some(id) = unsigned(user, "id") else {
      return;
   };
   let bot = user.get("bot").and_then(|bot| bot.boolean());
   let roles = role_ids(member);
   STATE.with_borrow_mut(|state| {
      let mut changed = false;
      if let Some(bot) = bot {
         changed |= state
            .bots
            .insert(id, bot)
            .is_some_and(|before| before != bot);
      }
      if let Some(roles) = roles {
         changed |= state.learn(guild, id, roles);
      }
      if changed {
         state.redraw(Some(id));
      }
   });
}

fn hook_menus() -> Vec<Listener> {
   let role = r#"{"target":"role"}"#;
   let settings = r#"{"target":"settings-role"}"#;
   [
      (
         Hook::Rows,
         Surface::Menus.name(),
         MenusKind::Rows.name(),
         role,
      ),
      (
         Hook::Pressed,
         Surface::Menus.name(),
         MenusKind::Pressed.name(),
         role,
      ),
      (
         Hook::Rows,
         Surface::Menus.name(),
         MenusKind::Rows.name(),
         settings,
      ),
      (
         Hook::Pressed,
         Surface::Menus.name(),
         MenusKind::Pressed.name(),
         settings,
      ),
      (
         Hook::Opened,
         Surface::Window.name(),
         WindowKind::ChannelChanged.name(),
         "null",
      ),
      (
         Hook::Pill,
         Surface::Decorations.name(),
         DecorationsKind::HeaderMenu.name(),
         "null",
      ),
   ]
   .into_iter()
   .filter_map(|(hook, area, kind, options)| {
      listen(hook.into(), area, kind, options)
         .inspect_err(|err| write(Level::Info, &format!("no {area} {kind}: {}", err.name())))
         .ok()
   })
   .collect()
}

fn draws_pills() -> bool {
   call(
      Surface::Decorations.name(),
      DecorationsOp::Supports.name(),
      "null",
   )
   .is_ok_and(|parts| DecorationParts::new(parts).has(DecorationPart::HeaderPill))
}

fn cut(name: &str) -> String {
   match name.char_indices().nth(NAME_MAX) {
      Some((at, _)) => format!("{}\u{2026}", &name[..at]),
      None => name.to_owned(),
   }
}

/// Forgets the servers' roles and who has them, so they are read again.
fn forget() {
   STATE.with_borrow_mut(|state| {
      state.forgotten = state.forgotten.wrapping_add(1);
      state.roles.clear();
      state.people.clear();
      state.redraw(None);
   });
}

struct ShowRolesInChat;

#[sunbird_sdk::plugin(
   platform: "desktop",
   tags: Hook,
   settings: Options,
   grants: [gateway, surfaces],
   description: "Shows a user's highest role next to their name in chat messages. Hide/show specific roles in their context menu (right-click).",
   version: "1.0.0",
   min_sunbird: "2026.12.25.1200",
   author: "luca.beyer",
)]
impl Plugin for ShowRolesInChat {
   async fn init() -> Result<(), String> {
      let decorators = [(Hook::Shield, 0), (Hook::Name, 1)]
         .into_iter()
         .map(|(hook, priority)| decorate(hook.into(), Decoration::AuthorName.name(), priority))
         .collect::<Result<Vec<_>, _>>()
         .map_err(|err| format!("nothing can go after names: {}", err.name()))?;
      let hooks = [
         (Hook::Message, Event::MessageCreate.name()),
         (Hook::Member, Event::GuildMemberUpdate.name()),
         (Hook::Members, "GUILD_MEMBERS_CHUNK"),
         (Hook::Role, "GUILD_ROLE_CREATE"),
         (Hook::Role, "GUILD_ROLE_UPDATE"),
         (Hook::RoleGone, "GUILD_ROLE_DELETE"),
         (Hook::Settings, Event::UserSettingsProtoUpdate.name()),
         (Hook::Ready, Event::Ready.name()),
      ]
      .into_iter()
      .filter_map(|(hook, event)| {
         subscribe(hook.into(), event, Filter {
            channel: None,
            guild:   None,
            author:  None,
         })
         .inspect_err(|err| write(Level::Info, &format!("{event}: {}", err.name())))
         .ok()
      })
      .collect();
      let options = Options::load();
      let excluded = storage::get(EXCLUDED)
         .and_then(|text| Vec::<String>::parse(&text))
         .unwrap_or_default();
      let listeners = hook_menus();
      let pills = draws_pills();
      STATE.with_borrow_mut(|state| {
         state.bots_shown = options.bots;
         state.colors = options.colors;
         state.pills = pills;
         state.excluded = excluded;
         state.guild = current_place().guild;
         state.decorators = decorators;
         state.listeners = listeners;
         state.hooks = hooks;
      });
      read_compact().await;
      STATE.with_borrow(|state| state.redraw(None));
      Ok(())
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      STATE.with_borrow_mut(|state| {
         state.bots_shown = options.bots;
         state.colors = options.colors;
         state.redraw(None);
      });
   }

   async fn account_switched(_user: u64) {
      STATE.with_borrow_mut(|state| state.switches = state.switches.wrapping_add(1));
      forget();
      read_compact().await;
      STATE.with_borrow(|state| state.redraw(None));
   }

   fn render(tag: Hook, user: u64) -> Option<Rendered> {
      STATE.with_borrow_mut(|state| {
         let guild = current_place().guild?;
         state.guild = Some(guild);
         let known = state.roles.contains_key(&guild)
            && state.people.contains_key(&(guild, user))
            && state.bots.contains_key(&user);
         if !known && state.asked.insert((guild, user)) {
            defer(Hook::Load.into(), user);
         }
         let role = state.highest(guild, user)?;
         if tag == Hook::Name && (state.compact || state.pills) {
            return None;
         }
         // Older hosts draw them without a tooltip.
         let _ = call(
            Surface::Decorations.name(),
            DecorationsOp::Detail.name(),
            &Detail {
               pieces: &[PieceDetail {
                  tooltip: Some(&role.name),
                  color: (tag == Hook::Name || state.pills).then_some("text-default"),
                  ..PieceDetail::default()
               }],
               background: state.pills.then_some("background-mod-strong"),
               ..Detail::default()
            }
            .json(),
         );
         let (text, icons) = if tag == Hook::Name {
            (cut(&role.name), Vec::new())
         } else {
            let name = if state.pills && !state.compact {
               role.name.clone()
            } else {
               String::new()
            };
            (name, vec![Glyph {
               art:   GlyphArt::Svg(SHIELD.to_owned()),
               color: (state.colors && role.color != 0).then_some(0xFF00_0000 | role.color),
               uri:   None,
            }])
         };
         Some(Rendered {
            pieces: vec![Piece {
               text,
               color: None,
               icons,
            }],
            tint:   None,
         })
      })
   }

   async fn deferred(_tag: Hook, user: u64) {
      let guilds = STATE.with_borrow(|state| {
         state
            .asked
            .iter()
            .filter(|(_, asked)| *asked == user)
            .map(|(guild, _)| *guild)
            .collect::<Vec<_>>()
      });
      for guild in guilds {
         load(guild, user).await;
      }
   }

   fn surface_filter(tag: Hook, _area: String, _kind: String, payload: String) -> Option<String> {
      if tag != Hook::Rows {
         return None;
      }
      let payload = Value::parse(&payload)?;
      let context = payload.get("context")?;
      // The settings may be another server's than the one on screen.
      if payload.get("target").and_then(|target| target.text()).as_deref() != Some("settings-role") {
         let guild = current_place().guild?;
         if unsigned(&context, "guild_id").is_some_and(|of| of != guild) {
            return None;
         }
      }
      let role = unsigned(&context, "role_id")?;
      let (label, icon) = if STATE.with_borrow(|state| state.excludes(role)) {
         ("Show Role in Chat", "Eye")
      } else {
         ("Hide Role in Chat", "EyeSlash")
      };
      Some(format!(
         r#"[{{"id":"{TOGGLE}","label":"{label}","icon":"{icon}","apart":true}}]"#
      ))
   }

   async fn surface_event(tag: Hook, _area: String, _kind: String, payload: String) {
      let Some(payload) = Value::parse(&payload) else {
         return;
      };
      match tag {
         Hook::Opened => {
            STATE.with_borrow_mut(|state| {
               let guild = unsigned(&payload, "guild");
               if std::mem::replace(&mut state.guild, guild) != guild {
                  state.redraw(None);
               }
            });
         },
         Hook::Pill => {
            if payload.get("menu").and_then(|menu| menu.boolean()) == Some(true) {
               let rows = current_place()
                  .guild
                  .zip(unsigned(&payload, "user"))
                  .and_then(|(guild, user)| STATE.with_borrow(|state| state.menu(guild, user)));
               if let Some(rows) = rows
                  && let Err(err) = call(
                     Surface::Decorations.name(),
                     DecorationsOp::PinMenu.name(),
                     &rows,
                  )
               {
                  write(Level::Warn, &format!("opening the menu: {}", err.name()));
               }
               return;
            }
            let role = payload
               .get("row")
               .and_then(|row| row.text())
               .and_then(|row| row.rsplit_once('-')?.1.parse().ok());
            if let Some(role) = role {
               STATE.with_borrow_mut(|state| state.toggle(role));
            }
         },
         Hook::Pressed if payload.get("id").and_then(|id| id.text()).as_deref() == Some(TOGGLE) => {
            let role = payload
               .get("context")
               .and_then(|context| unsigned(&context, "role_id"));
            if let Some(role) = role {
               STATE.with_borrow_mut(|state| state.toggle(role));
            }
         },
         _ => {},
      }
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      if tag == Hook::Ready {
         // Roles may have changed while the client was away.
         sleep(CACHE_LAG_MS).await;
         forget();
         return;
      }
      let json = payload.json();
      if tag == Hook::Settings {
         let compact = json
            .get("settings")
            .filter(|settings| unsigned(settings, "type") == Some(1))
            .and_then(|settings| UserSettings::decode(&settings.get("proto")?.text()?))
            .and_then(|proto| compact::read(&proto));
         STATE.with_borrow_mut(|state| {
            if let Some(compact) = compact {
               state.switches = state.switches.wrapping_add(1);
               if std::mem::replace(&mut state.compact, compact) != compact {
                  state.redraw(None);
               }
            }
         });
         return;
      }
      let Some(guild) = payload.guild().or_else(|| unsigned(&json, "guild_id")) else {
         return;
      };
      match tag {
         Hook::Message => {
            // A webhook has no member, and so no roles.
            if let Some(member) = json.get("member") {
               on_member(guild, &member, json.get("author").as_ref());
            }
         },
         Hook::Member => on_member(guild, &json, json.get("user").as_ref()),
         Hook::Members => {
            let members = json
               .get("members")
               .map(|list| list.items())
               .unwrap_or_default();
            for member in members {
               on_member(guild, &member, member.get("user").as_ref());
            }
         },
         Hook::Role | Hook::RoleGone => {
            let made = json.get("role").and_then(|role| Role::of(&role));
            let gone = unsigned(&json, "role_id");
            STATE.with_borrow_mut(|state| {
               let Some(roles) = state.roles.get_mut(&guild) else {
                  return;
               };
               let id = made.as_ref().map(|role| role.id).or(gone);
               roles.retain(|role| Some(role.id) != id);
               roles.extend(made);
               sort(roles);
               state.redraw(None);
            });
         },
         _ => {},
      }
   }
}
