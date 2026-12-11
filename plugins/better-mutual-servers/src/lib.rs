use std::{
   cell::RefCell,
   collections::HashMap,
};

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   discord::get,
   json::Value,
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

const TAG_MENU: u32 = 0;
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

/// "Joined <date>, <n> roles" and the nickname, from the profile in one server.
async fn member_line(user: u64, guild: &str) -> Result<String, String> {
   let profile = body(format!("/users/{user}/profile?guild_id={guild}")).await?;
   let member = profile.get("guild_member").ok_or("not a member")?;
   let mut parts = Vec::new();
   if let Some(nick) = field(&member, "nick") {
      parts.push(format!("Nickname: {nick}"));
   }
   if let Some(joined) = field(&member, "joined_at") {
      parts.push(format!("Joined {}", joined.get(..10).unwrap_or(&joined)));
   }
   let roles = member.get("roles").map_or(0, |roles| roles.items().len());
   parts.push(match roles {
      0 => "No roles".to_owned(),
      1 => "1 role".to_owned(),
      count => format!("{count} roles"),
   });
   Ok(parts.join(" · "))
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

struct BetterMutualServers;

#[sunbird_sdk::plugin(
   grants: [discord_read],
   platform: "desktop",
   description: "Adds Mutual servers to the menu on people, listing the servers you share with your nickname, roles and join date in each",
   version: "0.1.0",
   author: "Cindercord",
)]
impl Plugin for BetterMutualServers {
   async fn init() -> Result<(), String> {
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
      if tag != TAG_MENU {
         return;
      }
      let servers = match mutual(id).await {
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
      if let Err(err) = show(id, servers, &names) {
         toast(&format!("Couldn't open the list: {}", err.name()));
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
