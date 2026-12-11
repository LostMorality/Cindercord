use std::{
   cell::RefCell,
   collections::HashMap,
};

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   discord::get,
   json::Value,
   surfaces::{
      Listener,
      listen,
   },
   types::Place,
   ui::{
      Action,
      Align,
      Button,
      ButtonStyle,
      Choice,
      Component,
      Dialog,
      DialogSize,
      MenuAction,
      MenuTarget,
      Mounted,
      Node,
      Scroll,
      Space,
      Stack,
      Text,
      TextStyle,
      UiError,
      add_menu_action,
      open_dialog,
      toast,
   },
};

use sunbird_sdk::{
   ProfileKind,
   Surface,
};

const TAG_MENU: u32 = 0;
const TAG_PROFILE: u32 = 3;
const BUTTON: &str = "mutual-servers";
const MONTHS: [&str; 12] = [
   "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
/// Role names shown before the rest fold into "+N", as the original does.
const ROLES_SHOWN: usize = 2;
const TAG_DIALOG: u32 = 1;
const TAG_INERT: u32 = 2;
const TAG_DETAILS: u32 = 1000;
/// The most servers `/users/@me/guilds` returns at once.
const PAGE: usize = 200;

/// One mutual server on the open dialog.
struct Row {
   guild:   String,
   details: Node,
   button:  Node,
   loaded:  bool,
}

#[derive(Default)]
struct State {
   /// The `profile` surface's buttons and pressed hooks, where the host has them.
   hooks:  Vec<Listener>,
   menu:   Option<Action>,
   names:  HashMap<String, String>,
   user:   u64,
   dialog: Option<(Mounted, Node)>,
   rows:   Vec<Row>,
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

/// Every server the user is in, by id, read once per session.
async fn server_names() -> Result<HashMap<String, String>, String> {
   let cached = STATE.with_borrow(|state| state.names.clone());
   if !cached.is_empty() {
      return Ok(cached);
   }
   let mut names = HashMap::new();
   let mut after: Option<String> = None;
   loop {
      let path = match &after {
         Some(id) => format!("/users/@me/guilds?limit={PAGE}&after={id}"),
         None => format!("/users/@me/guilds?limit={PAGE}"),
      };
      let page = body(path).await?.items();
      let count = page.len();
      for guild in &page {
         if let (Some(id), Some(name)) = (field(guild, "id"), field(guild, "name")) {
            after = Some(id.clone());
            names.insert(id, name);
         }
      }
      if count < PAGE {
         break;
      }
   }
   STATE.with_borrow_mut(|state| state.names.clone_from(&names));
   Ok(names)
}

/// The mutual servers' ids and the user's nickname in each.
async fn mutual(user: u64) -> Result<Vec<(String, Option<String>)>, String> {
   let profile = body(format!("/users/{user}/profile?with_mutual_guilds=true")).await?;
   let list = profile.get("mutual_guilds").map(|list| list.items()).unwrap_or_default();
   Ok(list
      .iter()
      .filter_map(|guild| Some((field(guild, "id")?, field(guild, "nick"))))
      .collect())
}

fn show(user: u64, servers: Vec<(String, Option<String>)>, names: &HashMap<String, String>) -> Result<(), UiError> {
   let root = Node::create(TAG_DIALOG, &Component::Scroll(Scroll {
      max_height: Some(560),
      columns:    1,
   }))?;
   let column = Node::create(TAG_INERT, &Component::Column(stack(Space::Md, Align::Stretch)))?;
   root.insert(&column, None);
   let mut sorted = servers
      .into_iter()
      .map(|(id, nick)| {
         let name = names.get(&id).cloned().unwrap_or_else(|| format!("Server {id}"));
         (name, id, nick)
      })
      .collect::<Vec<_>>();
   sorted.sort_by_key(|(name, ..)| name.to_lowercase());
   let mut rows = Vec::with_capacity(sorted.len());
   for (index, (name, id, nick)) in sorted.into_iter().enumerate() {
      let tag = TAG_DETAILS + u32::try_from(index).unwrap_or(u32::MAX - TAG_DETAILS);
      let row = Node::create(TAG_INERT, &Component::Row(stack(Space::Md, Align::Center)))?;
      let about = Node::create(TAG_INERT, &Component::Column(stack(Space::Xs, Align::Start)))?;
      about.insert(&Node::create(TAG_INERT, &text(name, TextStyle::Label))?, None);
      let line = nick.map_or_else(String::new, |nick| format!("Nickname: {nick}"));
      let details = Node::create(TAG_INERT, &text(line, TextStyle::Muted))?;
      about.insert(&details, None);
      let more = Node::create(tag, &button("Roles and join date", false))?;
      row.insert(&about, None);
      row.insert(&more, None);
      column.insert(&row, None);
      rows.push(Row {
         guild: id,
         details,
         button: more,
         loaded: false,
      });
   }
   let count = rows.len();
   let mounted = open_dialog(
      &Dialog {
         title:    "Mutual Servers".to_owned(),
         subtitle: Some(format!("{count} in common")),
         size:     DialogSize::Medium,
      },
      &root,
      None,
   )?;
   STATE.with_borrow_mut(|state| {
      state.user = user;
      state.dialog = Some((mounted, root));
      state.rows = rows;
   });
   Ok(())
}

/// `2023-04-01T…` as "Apr 1, 2023".
fn joined_date(iso: &str) -> Option<String> {
   let year = iso.get(..4)?;
   let month = iso.get(5..7)?.parse::<usize>().ok()?;
   let day = iso.get(8..10)?.parse::<u32>().ok()?;
   Some(format!("{} {day}, {year}", MONTHS.get(month.checked_sub(1)?)?))
}

/// The member's role names, highest first, the first two named and the rest
/// as "+N"; `None` without roles or when the server's roles can't be read.
async fn role_line(guild: &str, ids: &[String]) -> Option<String> {
   if ids.is_empty() {
      return None;
   }
   let roles = body(format!("/guilds/{guild}/roles")).await.ok()?;
   let mut named = roles
      .items()
      .into_iter()
      .filter_map(|role| {
         let id = field(&role, "id")?;
         ids.contains(&id).then(|| {
            let position = role.get("position").and_then(|position| position.unsigned()).unwrap_or(0);
            (position, field(&role, "name").unwrap_or_default())
         })
      })
      .collect::<Vec<_>>();
   named.sort_by(|a, b| b.0.cmp(&a.0));
   let mut parts = named
      .iter()
      .take(ROLES_SHOWN)
      .map(|(_, name)| name.clone())
      .collect::<Vec<_>>();
   if ids.len() > ROLES_SHOWN {
      parts.push(format!("+{}", ids.len() - ROLES_SHOWN));
   }
   Some(parts.join(", "))
}

/// "Joined <date>", the first two roles and "+N", and the nickname, from the
/// profile in one server.
async fn member_line(user: u64, guild: &str) -> Result<String, String> {
   let profile = body(format!("/users/{user}/profile?guild_id={guild}")).await?;
   let member = profile.get("guild_member").ok_or("not a member")?;
   let mut parts = Vec::new();
   if let Some(nick) = field(&member, "nick") {
      parts.push(format!("Nickname: {nick}"));
   }
   if let Some(joined) = field(&member, "joined_at") {
      let date = joined_date(&joined).unwrap_or_else(|| joined.get(..10).unwrap_or(&joined).to_owned());
      parts.push(format!("Joined {date}"));
   }
   let ids = member
      .get("roles")
      .map(|roles| roles.items().into_iter().filter_map(|role| role.text()).collect::<Vec<_>>())
      .unwrap_or_default();
   parts.push(match role_line(guild, &ids).await {
      Some(line) => line,
      None if ids.is_empty() => "No roles".to_owned(),
      None if ids.len() == 1 => "1 role".to_owned(),
      None => format!("{} roles", ids.len()),
   });
   Ok(parts.join(" · "))
}

/// Lists the servers you share with `user` in the dialog.
async fn open_list(user: u64) {
   let servers = match mutual(user).await {
      Ok(servers) => servers,
      Err(err) => {
         toast(&format!("Couldn't load mutual servers: {err}"));
         return;
      },
   };
   if servers.is_empty() {
      toast("No servers in common");
      return;
   }
   let names = server_names().await.unwrap_or_default();
   if let Err(err) = show(user, servers, &names) {
      toast(&format!("Couldn't open the list: {}", err.name()));
   }
}

/// Listens for the profile's buttons and their presses. Empty where the host
/// has no profile surface.
fn listen_profile() -> Vec<Listener> {
   let buttons = listen(TAG_PROFILE, Surface::Profile.name(), ProfileKind::Buttons.name(), "null");
   let pressed = listen(TAG_PROFILE, Surface::Profile.name(), ProfileKind::Pressed.name(), "null");
   match (buttons, pressed) {
      (Ok(buttons), Ok(pressed)) => vec![buttons, pressed],
      _ => Vec::new(),
   }
}

async fn load_row(index: usize) {
   let Some((user, guild)) = STATE.with_borrow(|state| {
      let row = state.rows.get(index).filter(|row| !row.loaded)?;
      Some((state.user, row.guild.clone()))
   }) else {
      return;
   };
   STATE.with_borrow_mut(|state| {
      if let Some(row) = state.rows.get_mut(index) {
         row.loaded = true;
         let _ = row.button.update(&button("Loading", true));
      }
   });
   let result = member_line(user, &guild).await;
   STATE.with_borrow_mut(|state| {
      if state.user != user {
         return;
      }
      let Some(row) = state.rows.get_mut(index).filter(|row| row.guild == guild) else {
         return;
      };
      match result {
         Ok(line) => {
            let _ = row.details.update(&text(line, TextStyle::Muted));
            row.button.update(&button("Loaded", true)).ok();
         },
         Err(err) => {
            row.loaded = false;
            let _ = row.button.update(&button("Retry", false));
            toast(&format!("Couldn't load that server: {err}"));
         },
      }
   });
}

/// Whether the profile in a `profile` surface payload is the signed-in
/// user's own, where this button means nothing.
fn is_me(payload: &str) -> bool {
   let user = (|| sunbird::plugin::json::Value::parse(payload)?.get("user")?.text()?.parse::<u64>().ok())();
   user.is_some_and(|user| sunbird::plugin::host::current_user() == Some(user))
}

struct BetterMutualServers;

#[sunbird_sdk::plugin(
   grants: [discord_read, surfaces],
   platform: "desktop",
   description: "Adds a Mutual Servers button on profiles (or the menu on people), listing the servers you share with your nickname, roles and join date in each",
   version: "0.2.1",
   author: "Cindercord",
)]
impl Plugin for BetterMutualServers {
   async fn init() -> Result<(), String> {
      // A Mutual Servers button on profiles, next to the profile's own
      // mutual servers; without the surface, a row in the menu on people.
      let hooks = listen_profile();
      if !hooks.is_empty() {
         STATE.with_borrow_mut(|state| state.hooks = hooks);
         return Ok(());
      }
      let action = add_menu_action(TAG_MENU, MenuTarget::User, &MenuAction {
         row:         Choice {
            label:  "Mutual servers".to_owned(),
            icon:   None,
            danger: false,
         },
         priority:    0,
         conditional: false,
         children:    Vec::new(),
      })
      .map_err(|err| format!("no row in the menu on people: {}", err.name()))?;
      STATE.with_borrow_mut(|state| state.menu = Some(action));
      Ok(())
   }

   async fn menu_action(tag: u32, _child: Option<u32>, _target: MenuTarget, id: u64) {
      if tag == TAG_MENU {
         open_list(id).await;
      }
   }

   fn surface_filter(tag: u32, _area: String, kind: String, payload: String) -> Option<String> {
      (tag == TAG_PROFILE && kind == ProfileKind::Buttons.name() && !is_me(&payload))
         .then(|| format!("[{{\"id\":\"{BUTTON}\",\"label\":\"Mutual Servers\"}}]"))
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
         open_list(user).await;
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
         (tag, Event::Press) if tag >= TAG_DETAILS => load_row((tag - TAG_DETAILS) as usize).await,
         _ => {},
      }
   }
}
