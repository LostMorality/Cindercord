//! Clickable roles: a Roles button on profiles opens the person's roles in the
//! server that's open, and pressing a role lists who has it (the first 20 by
//! name, then "and N more"), as the original's role popout does. Member lists
//! are kept for a minute.

use std::{
   cell::RefCell,
   collections::HashMap,
};

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   discord::get,
   host::now,
   json::Value,
   stores::{
      Cell,
      sql,
   },
   surfaces::{
      Listener,
      listen,
   },
   types::Place,
   ui::{
      Align,
      Button,
      ButtonStyle,
      Component,
      Dialog,
      DialogSize,
      Mounted,
      Node,
      Scroll,
      Space,
      Stack,
      Text,
      TextStyle,
      UiError,
      current_place,
      open_dialog,
      toast,
   },
};
use sunbird_sdk::{
   ProfileKind,
   Surface,
};

const TAG_PROFILE: u32 = 1;
const TAG_DIALOG: u32 = 2;
const TAG_INERT: u32 = 3;
const TAG_ROLE: u32 = 1000;
const BUTTON: &str = "clickable-roles";
/// Members named under a role before the rest fold into "and N more".
const SHOWN: usize = 20;
/// How long a role's member list is reused, in milliseconds.
const KEEP_MS: u64 = 60_000;

/// One role on the open dialog.
struct Row {
   role:    String,
   name:    String,
   members: Node,
   button:  Node,
   open:    bool,
}

#[derive(Default)]
struct State {
   /// The `profile` surface's buttons and pressed hooks.
   hooks:  Vec<Listener>,
   guild:  String,
   dialog: Option<(Mounted, Node)>,
   rows:   Vec<Row>,
   /// Member ids by `(guild, role)`, with when they were read.
   ids:    HashMap<(String, String), (u64, Vec<String>)>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

fn stack(gap: Space, align: Align) -> Stack {
   Stack { gap, align, wrap: false }
}

fn text(value: String, style: TextStyle) -> Component {
   Component::Text(Text { value, style, color: None })
}

fn button(label: &str, disabled: bool) -> Component {
   Component::Button(Button {
      label: label.to_owned(),
      icon: None,
      style: ButtonStyle::Secondary,
      active: false,
      disabled,
   })
}

fn field(value: &Value, key: &str) -> Option<String> {
   value.get(key)?.text().filter(|text| !text.is_empty())
}

async fn body(path: String) -> Result<Value, String> {
   let response = get(path).await.map_err(|err| err.name().to_owned())?;
   if response.status != 200 {
      return Err(format!("HTTP {}", response.status));
   }
   Value::parse(&response.body).ok_or_else(|| "bad reply".to_owned())
}

/// `user`'s roles in `guild` as `(id, name)`, highest first, without @everyone.
async fn roles_of(user: u64, guild: &str) -> Result<Vec<(String, String)>, String> {
   let profile = body(format!("/users/{user}/profile?guild_id={guild}")).await?;
   let member = profile.get("guild_member").ok_or("not in this server")?;
   let ids = member
      .get("roles")
      .map(|roles| roles.items().into_iter().filter_map(|role| role.text()).collect::<Vec<_>>())
      .unwrap_or_default();
   if ids.is_empty() {
      return Ok(Vec::new());
   }
   let all = body(format!("/guilds/{guild}/roles")).await?;
   let mut named = all
      .items()
      .into_iter()
      .filter_map(|role| {
         let id = field(&role, "id")?;
         if id == guild || !ids.contains(&id) {
            return None;
         }
         let position = role.get("position").and_then(|position| position.unsigned()).unwrap_or(0);
         let name = field(&role, "name").unwrap_or_else(|| format!("Role {id}"));
         Some((position, id, name))
      })
      .collect::<Vec<_>>();
   named.sort_by(|a, b| b.0.cmp(&a.0));
   Ok(named.into_iter().map(|(_, id, name)| (id, name)).collect())
}

/// Everyone with `role` in `guild`, kept for a minute.
async fn member_ids(guild: &str, role: &str) -> Result<Vec<String>, String> {
   let key = (guild.to_owned(), role.to_owned());
   let at = now();
   let kept = STATE.with_borrow(|state| {
      state
         .ids
         .get(&key)
         .filter(|(read, _)| at.saturating_sub(*read) < KEEP_MS)
         .map(|(_, ids)| ids.clone())
   });
   if let Some(ids) = kept {
      return Ok(ids);
   }
   let list = body(format!("/guilds/{guild}/roles/{role}/member-ids")).await?;
   let ids = list.items().into_iter().filter_map(|id| id.text()).collect::<Vec<_>>();
   STATE.with_borrow_mut(|state| {
      state.ids.retain(|_, (read, _)| at.saturating_sub(*read) < KEEP_MS);
      state.ids.insert(key, (at, ids.clone()));
   });
   Ok(ids)
}

/// The name the original shows for a user object: the global name, else the username.
fn display_name(user: &Value) -> Option<String> {
   field(user, "global_name").or_else(|| field(user, "username"))
}

/// Display names for `ids` from the user cache, whose keys are ids padded to 20 digits; ids it
/// doesn't know stay out.
async fn cached_names(ids: &[String]) -> HashMap<String, String> {
   let keys = ids
      .iter()
      .filter_map(|id| id.parse::<u64>().ok())
      .map(|id| format!("{id:020}"))
      .collect::<Vec<_>>();
   if keys.is_empty() {
      return HashMap::new();
   }
   let marks = vec!["?"; keys.len()].join(",");
   let query = format!(
      "SELECT k, COALESCE(json_extract(CAST(v AS TEXT), '$.global_name'), \
       json_extract(CAST(v AS TEXT), '$.username')) AS name FROM users WHERE k IN ({marks})"
   );
   let Ok(rows) = sql(query, keys).await else {
      return HashMap::new();
   };
   let column = |name: &str| rows.columns.iter().position(|column| column == name);
   let (Some(key), Some(name)) = (column("k"), column("name")) else {
      return HashMap::new();
   };
   let cell = |cell: Option<&Cell>| {
      match cell {
         Some(Cell::Text(text)) => Some(text.clone()),
         Some(Cell::Integer(value)) => Some(value.to_string()),
         Some(Cell::Blob(bytes)) => String::from_utf8(bytes.clone()).ok(),
         _ => None,
      }
   };
   rows
      .rows
      .iter()
      .filter_map(|row| {
         let id = cell(row.get(key))?.trim().parse::<u64>().ok()?;
         let name = cell(row.get(name)).filter(|name| !name.is_empty())?;
         Some((id.to_string(), name))
      })
      .collect()
}

/// Names for the `ids` the user cache lacks, read from the server's member list, as the
/// original's `requestMembersById` loads them into the user store. Ids that fail stay out.
async fn fetched_names(guild: &str, ids: &[&String]) -> HashMap<String, String> {
   let mut names = HashMap::new();
   for id in ids {
      let member = body(format!("/guilds/{guild}/members/{id}")).await.ok();
      let mut name = member.as_ref().and_then(|member| member.get("user")).as_ref().and_then(display_name);
      if name.is_none() {
         name = body(format!("/users/{id}")).await.ok().as_ref().and_then(display_name);
      }
      if let Some(name) = name {
         names.insert((*id).clone(), name);
      }
   }
   names
}

/// The members line under a role: up to 20 names, then "and N more".
async fn members_line(guild: &str, role: &str) -> Result<String, String> {
   let ids = member_ids(guild, role).await?;
   let shown = &ids[..ids.len().min(SHOWN)];
   let mut names = cached_names(shown).await;
   let missing = shown.iter().filter(|id| !names.contains_key(*id)).collect::<Vec<_>>();
   if !missing.is_empty() {
      names.extend(fetched_names(guild, &missing).await);
   }
   let mut line = shown.iter().filter_map(|id| names.get(id).cloned()).collect::<Vec<_>>().join(", ");
   if line.is_empty() {
      line.push_str("No members found.");
   }
   if ids.len() > SHOWN {
      line.push_str(&format!(" and {} more", ids.len() - SHOWN));
   }
   Ok(line)
}

fn show(guild: &str, roles: Vec<(String, String)>) -> Result<(), UiError> {
   let root = Node::create(TAG_DIALOG, &Component::Scroll(Scroll {
      max_height: Some(560),
      columns:    1,
   }))?;
   let column = Node::create(TAG_INERT, &Component::Column(stack(Space::Md, Align::Stretch)))?;
   root.insert(&column, None);
   let mut rows = Vec::with_capacity(roles.len());
   for (index, (role, name)) in roles.into_iter().enumerate() {
      let tag = TAG_ROLE + u32::try_from(index).unwrap_or(u32::MAX - TAG_ROLE);
      let block = Node::create(TAG_INERT, &Component::Column(stack(Space::Xs, Align::Stretch)))?;
      let pill = Node::create(tag, &button(&name, false))?;
      let members = Node::create(TAG_INERT, &text(String::new(), TextStyle::Muted))?;
      block.insert(&pill, None);
      block.insert(&members, None);
      column.insert(&block, None);
      rows.push(Row {
         role,
         name,
         members,
         button: pill,
         open: false,
      });
   }
   let count = rows.len();
   let mounted = open_dialog(
      &Dialog {
         title:    "Roles".to_owned(),
         subtitle: Some(format!("{count} in this server · press one to see who has it")),
         size:     DialogSize::Medium,
      },
      &root,
      None,
   )?;
   STATE.with_borrow_mut(|state| {
      state.guild = guild.to_owned();
      state.dialog = Some((mounted, root));
      state.rows = rows;
   });
   Ok(())
}

/// Opens `user`'s roles in the server that's open.
async fn open_roles(user: u64) {
   let Some(guild) = current_place().guild else {
      toast("Open a server to see roles");
      return;
   };
   let guild = guild.to_string();
   match roles_of(user, &guild).await {
      Ok(roles) if roles.is_empty() => toast("No roles in this server"),
      Ok(roles) => {
         if let Err(err) = show(&guild, roles) {
            toast(&format!("Couldn't open the roles: {}", err.name()));
         }
      },
      Err(err) => toast(&format!("Couldn't load roles: {err}")),
   }
}

/// A press on a role: shows or hides who has it.
async fn press_role(index: usize) {
   let Some((guild, role, open)) = STATE.with_borrow(|state| {
      let row = state.rows.get(index)?;
      Some((state.guild.clone(), row.role.clone(), row.open))
   }) else {
      return;
   };
   if open {
      STATE.with_borrow_mut(|state| {
         if let Some(row) = state.rows.get_mut(index) {
            row.open = false;
            let _ = row.members.update(&text(String::new(), TextStyle::Muted));
         }
      });
      return;
   }
   STATE.with_borrow_mut(|state| {
      if let Some(row) = state.rows.get_mut(index) {
         row.open = true;
         let _ = row.members.update(&text("Loading…".to_owned(), TextStyle::Muted));
         let _ = row.button.update(&button(&row.name, true));
      }
   });
   let result = members_line(&guild, &role).await;
   STATE.with_borrow_mut(|state| {
      if state.guild != guild {
         return;
      }
      let Some(row) = state.rows.get_mut(index).filter(|row| row.role == role) else {
         return;
      };
      let _ = row.button.update(&button(&row.name, false));
      match result {
         Ok(line) => {
            let _ = row.members.update(&text(line, TextStyle::Body));
         },
         Err(err) => {
            row.open = false;
            let _ = row.members.update(&text(format!("Couldn't load members: {err}"), TextStyle::Muted));
         },
      }
   });
}

struct ClickableRoles;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [discord_read, gateway, surfaces],
   description: "Adds a Roles button on profiles: press a role to see who has it",
   version: "0.2.0",
   author: "Cindercord",
)]
impl Plugin for ClickableRoles {
   async fn init() -> Result<(), String> {
      let tag = TAG_PROFILE;
      let buttons = listen(tag, Surface::Profile.name(), ProfileKind::Buttons.name(), "null")
         .map_err(|err| format!("needs the profile surface: {}", err.name()))?;
      let pressed = listen(tag, Surface::Profile.name(), ProfileKind::Pressed.name(), "null")
         .map_err(|err| format!("needs the profile surface: {}", err.name()))?;
      STATE.with_borrow_mut(|state| state.hooks = vec![buttons, pressed]);
      Ok(())
   }

   fn surface_filter(tag: u32, _area: String, kind: String, _payload: String) -> Option<String> {
      if tag != TAG_PROFILE || kind != ProfileKind::Buttons.name() {
         return None;
      }
      // Roles only mean something inside a server.
      current_place().guild?;
      Some(format!("[{{\"id\":\"{BUTTON}\",\"label\":\"Roles\"}}]"))
   }

   async fn surface_event(tag: u32, _area: String, kind: String, payload: String) {
      if tag != TAG_PROFILE || kind != ProfileKind::Pressed.name() {
         return;
      }
      let Some(payload) = Value::parse(&payload) else { return };
      let what = payload.get("what").and_then(|what| what.text());
      let id = payload.get("id").and_then(|id| id.text());
      if what.as_deref() != Some("button") || id.as_deref() != Some(BUTTON) {
         return;
      }
      if let Some(user) = payload.get("user").and_then(|user| user.text()).and_then(|user| user.parse().ok()) {
         open_roles(user).await;
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match (tag, event) {
         (TAG_DIALOG, Event::Dismissed) => {
            STATE.with_borrow_mut(|state| {
               state.dialog = None;
               state.rows.clear();
            });
         },
         (tag, Event::Press) if tag >= TAG_ROLE => press_role((tag - TAG_ROLE) as usize).await,
         _ => {},
      }
   }
}
