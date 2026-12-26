//! Port of Equicord's InRole by nin0dev.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/inRole

use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::HashSet,
};

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   commands::{
      Argument,
      Command,
      Outcome,
      Parameter,
      ParameterKind,
      Value as Given,
      declare,
   },
   discord_write::set_account_switch,
   entities::Message,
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
   messages::{
      LocalMessage,
      show_local,
   },
   settings::{
      Field,
      FieldKind,
      define_page,
   },
   stores::{
      Cell as Stored,
      sql,
   },
   surfaces::{
      Listener,
      listen,
   },
   types::{
      Icon,
      Place,
   },
   ui::{
      Action,
      Align,
      BoxStyle,
      Choice,
      Component,
      Dialog,
      DialogSize,
      Justify,
      MarkupLook,
      MessageAction,
      Mounted,
      Node,
      Scroll,
      Space,
      Stack,
      Text,
      TextStyle,
      UiError,
      add_message_action,
      current_place,
      open_dialog,
   },
};
use sunbird_sdk::{
   AccountSwitch,
   Event as Gateway,
   MenusKind,
   Surface,
   ToJson,
   WindowKind,
};

const LABEL: &str = "View Members in Role";
const ROW: &str = "vc-view-inrole";
const ICON: &str = "CircleInformation";
const NO_SERVER: &str = "Make sure that you are in a server.";
const NOBODY: &str = "Looks like no online cached members with that role were found. Try \
                      scrolling down on your member list to cache more users!";
const LIMITS: &str = "If you don't have mod permissions on the server, and that server is large \
                      (over 100 members), the plugin may be limited in the following \
                      ways:\n\u{2022} Offline members won't be listed\n\u{2022} Up to 100 members \
                      will be listed by default. To get more, scroll down in the member list to \
                      load more members.\n\u{2022} However, friends will always be shown \
                      regardless of their status.";
/// Discord writes a change to its cache within a few seconds.
const CACHE_LAG_MS: u64 = 10_000;
/// Mentions drawn one by one, past which each text holds several.
const TEXTS: usize = 250;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Command,
   Message,
   Rows,
   Pressed,
   Opened,
   Ready,
   RoleMade,
   RoleGone,
   Joined,
   Changed,
   Left,
   Dialog,
   Plain,
}

/// Someone whose roles changed too recently to be in the cache, without any
/// once they left.
struct Fresh {
   at:    u64,
   guild: u64,
   user:  u64,
   roles: Option<Vec<u64>>,
}

impl Fresh {
   /// Whether the cache may still lack the change `now`.
   const fn outruns_cache(&self, now: u64) -> bool {
      now.saturating_sub(self.at) < CACHE_LAG_MS
   }
}

#[derive(Default)]
struct State {
   command:   Option<Command>,
   action:    Option<Action>,
   listeners: Vec<Listener>,
   hooks:     Vec<Subscription>,
   dialog:    Option<Mounted>,
   /// The answers in the chat, which go with the plugin.
   said:      Vec<LocalMessage>,
   /// The open server and its roles, which a message's menu is asked about
   /// where the cache can't be read.
   roles:     Option<(u64, HashSet<u64>)>,
   fresh:     Vec<Fresh>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
   /// Whether Discord took Developer Mode, without which it has no menu on a
   /// role.
   static DEVELOPER: Cell<bool> = const { Cell::new(false) };
}

fn unsigned(value: &Value, key: &str) -> Option<u64> {
   value.get(key)?.unsigned()
}

fn role_ids(member: &Value) -> Option<Vec<u64>> {
   let roles = member.get("roles")?;
   Some(roles.items().iter().filter_map(Value::unsigned).collect())
}

async fn first_column(query: &str, args: Vec<String>) -> Result<Vec<String>, String> {
   let rows = sql(query.to_owned(), args).await?;
   Ok(rows
      .rows
      .into_iter()
      .filter_map(|row| {
         match row.into_iter().next()? {
            Stored::Text(text) => Some(text),
            Stored::Blob(bytes) => String::from_utf8(bytes).ok(),
            Stored::Integer(number) => Some(number.to_string()),
            _ => None,
         }
      })
      .collect())
}

/// The bounds of a server's keys in a table keyed by server and then id.
fn within(guild: u64) -> [String; 2] {
   [format!("{guild:020}:"), format!("{guild:020};")]
}

/// The roles of `guild` the client keeps: in a table of their own, or in older
/// builds with the server.
async fn read_roles(guild: u64) -> HashSet<u64> {
   let [from, to] = within(guild);
   let own = first_column(
      "SELECT substr(k, 22) FROM roles WHERE k > ? AND k < ?",
      vec![from, to],
   )
   .await
   .unwrap_or_default();
   if !own.is_empty() {
      return own.iter().filter_map(|id| id.parse().ok()).collect();
   }
   let server = first_column(
      "SELECT CAST(v AS TEXT) FROM guilds WHERE k = ? LIMIT 1",
      vec![format!("{guild:020}")],
   )
   .await
   .unwrap_or_default();
   server
      .first()
      .and_then(|text| Value::parse(text)?.get("roles"))
      .map(|roles| {
         roles
            .items()
            .into_iter()
            .chain(roles.entries().into_iter().map(|(_, role)| role))
            .filter_map(|role| unsigned(&role, "id"))
            .collect()
      })
      .unwrap_or_default()
}

/// Learns the roles of the open server when it is another than before.
async fn follow(guild: Option<u64>) {
   let known = STATE.with_borrow(|state| state.roles.as_ref().map(|(guild, _)| *guild));
   if known == guild {
      return;
   }
   let roles = match guild {
      Some(guild) => Some((guild, read_roles(guild).await)),
      None => None,
   };
   STATE.with_borrow_mut(|state| state.roles = roles);
}

/// The role `message` mentions, when it is the only one and still exists. The
/// original finds none for a message with several.
fn mentioned(message: &Message) -> Option<(u64, u64)> {
   let guild = current_place().guild?;
   let content = message.content()?;
   let mut roles = content.split("<@&").skip(1).filter_map(|rest| {
      let (id, _) = rest.split_once('>')?;
      id.bytes()
         .all(|byte| byte.is_ascii_digit())
         .then(|| id.parse::<u64>().ok())
         .flatten()
   });
   let (Some(role), None) = (roles.next(), roles.next()) else {
      return None;
   };
   let gone = STATE.with_borrow(|state| {
      state
         .roles
         .as_ref()
         .is_some_and(|(open, roles)| *open == guild && !roles.is_empty() && !roles.contains(&role))
   });
   (!gone).then_some((guild, role))
}

/// The members of `guild` the client knows to have `role`.
async fn members_in(guild: u64, role: u64) -> Result<Vec<u64>, String> {
   let [from, to] = within(guild);
   // What the cache lacks as the read starts, it may lack in the answer.
   let at = now();
   let cached = first_column(
      "SELECT substr(k, 22) FROM members WHERE k > ? AND k < ? AND EXISTS (SELECT 1 FROM \
       json_each(CAST(v AS TEXT), '$.roles') WHERE value = ?) ORDER BY k",
      vec![from, to, role.to_string()],
   )
   .await?;
   let mut members = cached
      .iter()
      .filter_map(|id| id.parse().ok())
      .collect::<Vec<u64>>();
   STATE.with_borrow(|state| {
      for fresh in state
         .fresh
         .iter()
         .filter(|fresh| fresh.guild == guild && fresh.outruns_cache(at))
      {
         let has = fresh
            .roles
            .as_ref()
            .is_some_and(|roles| roles.contains(&role));
         if !has {
            members.retain(|member| *member != fresh.user);
         } else if !members.contains(&fresh.user) {
            members.push(fresh.user);
         }
      }
   });
   Ok(members)
}

/// One mention under the other, 11 pixels apart.
fn list(members: &[u64]) -> Result<Node, UiError> {
   let list = Node::create_box(Hook::Plain.into(), &BoxStyle {
      row:          false,
      gap:          11,
      align:        Align::Start,
      justify:      Justify::Start,
      wrap:         false,
      fill:         true,
      width:        None,
      min_width:    None,
      max_width:    None,
      height:       None,
      padding:      (4, 11),
      margin:       (0, 0),
      background:   None,
      border:       None,
      border_width: 0,
      radius:       0,
      opacity:      1.0,
      hover:        None,
      pressable:    false,
   })?;
   for some in members.chunks(members.len().div_ceil(TEXTS).max(1)) {
      let text = some
         .iter()
         .map(|member| format!("<@{member}>"))
         .collect::<Vec<_>>()
         .join("\n");
      list.insert(&Node::create_markup(Hook::Plain.into(), &text)?, None);
   }
   Ok(list)
}

fn draw(role: u64, members: &[u64]) -> Result<Mounted, UiError> {
   let root = Node::create(
      Hook::Dialog.into(),
      &Component::Column(Stack {
         gap:   Space::Md,
         align: Align::Stretch,
         wrap:  false,
      }),
   )?;
   let title = Node::create_markup(
      Hook::Plain.into(),
      &format!("Members of role <@&{role}> ({})", members.len()),
   )?;
   let _ = title.set_markup_look(&MarkupLook {
      centered: false,
      color:    None,
      size:     Some(19),
      weight:   Some(700),
   });
   // An untitled dialog draws its first child in the title's place.
   root.insert(&title, None);
   if members.is_empty() {
      let nobody = Node::create(
         Hook::Plain.into(),
         &Component::Text(Text {
            value: NOBODY.to_owned(),
            style: TextStyle::Body,
            color: None,
         }),
      )?;
      root.insert(&nobody, None);
   } else {
      let scroll = Node::create(
         Hook::Plain.into(),
         &Component::Scroll(Scroll {
            max_height: Some(400),
            columns:    1,
         }),
      )?;
      scroll.insert(&list(members)?, None);
      root.insert(&scroll, None);
   }
   open_dialog(
      &Dialog {
         title:    String::new(),
         subtitle: None,
         size:     DialogSize::Medium,
      },
      &root,
      None,
   )
}

/// Says `text` in the chat as Discord's bot, for the user alone.
fn say(place: Place, text: &str) -> Outcome {
   let Some(said) = show_local(place, text, "Clyde") else {
      return Outcome::Reply(text.to_owned());
   };
   STATE.with_borrow_mut(|state| state.said.push(said));
   Outcome::None
}

async fn show(guild: u64, role: u64) {
   let members = members_in(guild, role).await.unwrap_or_else(|err| {
      write(Level::Warn, &format!("reading the members: {err}"));
      Vec::new()
   });
   match draw(role, &members) {
      Ok(dialog) => STATE.with_borrow_mut(|state| state.dialog = Some(dialog)),
      Err(err) => write(Level::Warn, &format!("no dialog: {}", err.name())),
   }
}

/// Turns Developer Mode on, once, as the original does when it starts.
async fn develop() {
   if DEVELOPER.get() {
      return;
   }
   match set_account_switch(AccountSwitch::DeveloperMode.name().to_owned(), true).await {
      Ok(()) => DEVELOPER.set(true),
      Err(err) => write(Level::Info, &format!("Developer Mode is not on yet: {err}")),
   }
}

/// The row in the menu on a role.
fn role_menu() -> Vec<Listener> {
   [
      (Hook::Rows, MenusKind::Rows.name()),
      (Hook::Pressed, MenusKind::Pressed.name()),
   ]
   .into_iter()
   .filter_map(|(hook, kind)| {
      listen(
         hook.into(),
         Surface::Menus.name(),
         kind,
         r#"{"target":"role"}"#,
      )
      .inspect_err(|err| write(Level::Info, &format!("no row on roles: {}", err.name())))
      .ok()
   })
   .collect()
}

struct InRole;

#[sunbird_sdk::plugin(
   platform: "desktop",
   tags: Hook,
   grants: [discord_write, gateway, messages, surfaces],
   description: "Know who is in a role with the role context menu or /inrole command (read plugin info!)",
   version: "1.0.0",
   min_sunbird: "2026.12.25.1200",
   author: "nin0dev",
)]
impl Plugin for InRole {
   async fn init() -> Result<(), String> {
      define_page(&[Field {
         key:         "limitations".to_owned(),
         title:       "\u{26A0}\u{FE0F} Limitations".to_owned(),
         description: Some(LIMITS.to_owned()),
         kind:        FieldKind::Notice(false),
      }]);
      let command = declare(
         Hook::Command.into(),
         "inrole",
         "Know who is in a role",
         None,
         &[Parameter {
            name:        "role".to_owned(),
            description: "The role".to_owned(),
            kind:        ParameterKind::Role,
            required:    true,
         }],
      )
      .map_err(|err| format!("/inrole: {err:?}"))?;
      let action = add_message_action(Hook::Message.into(), &MessageAction {
         row:         Choice {
            label:  LABEL.to_owned(),
            icon:   Some(Icon::Mana(ICON.to_owned())),
            danger: false,
         },
         priority:    0,
         conditional: true,
         children:    Vec::new(),
      })
      .map_err(|err| format!("no message menu row: {}", err.name()))?;
      let mut listeners = role_menu();
      listeners.extend(
         listen(
            Hook::Opened.into(),
            Surface::Window.name(),
            WindowKind::ChannelChanged.name(),
            "null",
         )
         .ok(),
      );
      let hooks = [
         (Hook::Ready, Gateway::Ready.name()),
         (Hook::RoleMade, "GUILD_ROLE_CREATE"),
         (Hook::RoleGone, "GUILD_ROLE_DELETE"),
         (Hook::Joined, "GUILD_MEMBER_ADD"),
         (Hook::Changed, Gateway::GuildMemberUpdate.name()),
         (Hook::Left, "GUILD_MEMBER_REMOVE"),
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
      STATE.with_borrow_mut(|state| {
         state.command = Some(command);
         state.action = Some(action);
         state.listeners = listeners;
         state.hooks = hooks;
      });
      develop().await;
      follow(current_place().guild).await;
      Ok(())
   }

   async fn command_with(_tag: Hook, arguments: Vec<Argument>, place: Place) -> Outcome {
      let Some(guild) = place.guild else {
         return say(place, NO_SERVER);
      };
      let role = arguments.into_iter().find_map(|argument| {
         match argument.value {
            Given::Role(role) => Some(role),
            _ => None,
         }
      });
      if let Some(role) = role {
         show(guild, role).await;
      }
      Outcome::None
   }

   fn action_visible(_tag: Hook, message: &Message) -> bool {
      mentioned(message).is_some()
   }

   async fn message_action(_tag: Hook, _child: Option<u32>, message: &Message) {
      if let Some((guild, role)) = mentioned(message) {
         show(guild, role).await;
      }
   }

   fn surface_filter(tag: Hook, _area: String, _kind: String, payload: String) -> Option<String> {
      let guild = current_place().guild.filter(|_| tag == Hook::Rows)?;
      let context = Value::parse(&payload)?.get("context")?;
      if unsigned(&context, "guild_id").is_some_and(|of| of != guild) {
         return None;
      }
      Some(format!(
         r#"[{{"id":"{ROW}","label":"{LABEL}","icon":{}}}]"#,
         ICON.to_owned().to_json()
      ))
   }

   async fn surface_event(tag: Hook, _area: String, _kind: String, payload: String) {
      let Some(payload) = Value::parse(&payload) else {
         return;
      };
      match tag {
         Hook::Opened => follow(unsigned(&payload, "guild")).await,
         Hook::Pressed if payload.get("id").and_then(|id| id.text()).as_deref() == Some(ROW) => {
            let role = payload
               .get("context")
               .and_then(|context| unsigned(&context, "role_id"));
            if let (Some(guild), Some(role)) = (current_place().guild, role) {
               show(guild, role).await;
            }
         },
         _ => {},
      }
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      if tag == Hook::Ready {
         develop().await;
         return;
      }
      let json = payload.json();
      let Some(guild) = payload.guild().or_else(|| unsigned(&json, "guild_id")) else {
         return;
      };
      let member = match tag {
         Hook::RoleMade | Hook::RoleGone => {
            let role = match tag {
               Hook::RoleMade => json.get("role").and_then(|role| unsigned(&role, "id")),
               _ => unsigned(&json, "role_id"),
            };
            STATE.with_borrow_mut(|state| {
               if let Some(role) = role
                  && let Some((open, roles)) = &mut state.roles
                  && *open == guild
               {
                  if tag == Hook::RoleMade {
                     roles.insert(role);
                  } else {
                     roles.remove(&role);
                  }
               }
            });
            return;
         },
         Hook::Left => None,
         _ => {
            let Some(roles) = role_ids(&json) else {
               return;
            };
            Some(roles)
         },
      };
      let Some(user) = json.get("user").and_then(|user| unsigned(&user, "id")) else {
         return;
      };
      STATE.with_borrow_mut(|state| {
         let at = now();
         state.fresh.retain(|fresh| {
            // A read going on may still need one that just got old.
            at.saturating_sub(fresh.at) < 2 * CACHE_LAG_MS
               && (fresh.guild, fresh.user) != (guild, user)
         });
         state.fresh.push(Fresh {
            at,
            guild,
            user,
            roles: member,
         });
      });
   }

   async fn ui_event(tag: Hook, event: Event, _place: Place) {
      if tag == Hook::Dialog && matches!(event, Event::Dismissed) {
         STATE.with_borrow_mut(|state| state.dialog = None);
      }
   }
}
