use std::{
   cell::RefCell,
   collections::HashMap,
};

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   host::{
      current_user,
      defer,
   },
   json::Value,
   log::{
      Level,
      write,
   },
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
   types::Place,
   ui::{
      Action,
      Align,
      Button,
      ButtonStyle,
      Choice,
      Component,
      Image,
      MenuAction,
      MenuTarget,
      Mounted,
      Node,
      ProfileTab,
      Space,
      Stack,
      Text,
      TextStyle,
      add_menu_action,
      add_profile_tab,
      open_page,
      open_url,
      toast,
   },
};

use sunbird_sdk::{
   ProfileKind,
   ProfileOp,
   Surface,
};

const TAB: u32 = 1;
const PAGE: u32 = 2;
const MENU: u32 = 3;
const PROFILE: u32 = 4;
const COUNT: u32 = 5;
const BUTTON: &str = "mutual-groups";
const COUNTS_KEPT: usize = 256;
/// Each group's Open button is tagged this plus its index in the list shown.
const OPEN_BASE: u32 = 1000;
const GROUP_DM: u64 = 3;
const ICON_PX: u32 = 40;

/// What a profile shows: bots get nothing, like the original.
#[derive(Clone, Copy)]
enum Count {
   Bot,
   Groups(usize),
}

struct Group {
   id:           u64,
   name:         String,
   icon:         Option<String>,
   members:      usize,
   last_message: u64,
}

/// The list on screen: its nodes, kept alive while it shows, and the group ids by row.
struct Shown {
   _root:    Node,
   _mounted: Mounted,
   groups:   Vec<u64>,
}

thread_local! {
   static TAB_HANDLE: RefCell<Option<ProfileTab>> = const { RefCell::new(None) };
   static MENU_ROW: RefCell<Option<Action>> = const { RefCell::new(None) };
   static SHOWN: RefCell<Option<Shown>> = const { RefCell::new(None) };
   /// The `profile` surface's buttons and pressed hooks, where the host has them.
   static PROFILE_HOOKS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
   /// Mutual group counts by user, `None` while one is being counted.
   static COUNTS: RefCell<HashMap<u64, Option<Count>>> = RefCell::new(HashMap::new());
}

fn text_cell(rows: &Rows, row: usize, column: usize) -> Option<String> {
   match rows.rows.get(row)?.get(column)? {
      Cell::Text(text) => Some(text.clone()),
      Cell::Blob(bytes) => String::from_utf8(bytes.clone()).ok(),
      Cell::Integer(value) => Some(value.to_string()),
      _ => None,
   }
}

fn json_rows(rows: &Rows) -> Vec<Value> {
   (0..rows.rows.len())
      .filter_map(|row| text_cell(rows, row, 0))
      .filter_map(|text| Value::parse(&text))
      .collect()
}

fn text_of(value: &Value, key: &str) -> Option<String> {
   value.get(key)?.text().filter(|text| !text.is_empty())
}

/// Display names for `ids`: a friend nickname first, then the global name, then the username.
async fn names(ids: &[u64]) -> Result<HashMap<u64, String>, String> {
   let mut names = HashMap::new();
   if ids.is_empty() {
      return Ok(names);
   }
   for chunk in ids.chunks(500) {
      let marks = vec!["?"; chunk.len()].join(",");
      let keys: Vec<String> = chunk.iter().map(|id| format!("{id:020}")).collect();
      let users = sql(format!("SELECT CAST(v AS TEXT) FROM users WHERE k IN ({marks})"), keys.clone())
         .await?;
      for user in json_rows(&users) {
         let Some(id) = user.get("id").and_then(|id| id.unsigned()) else {
            continue;
         };
         if let Some(name) = text_of(&user, "global_name").or_else(|| text_of(&user, "username")) {
            names.insert(id, name);
         }
      }
      let friends = sql(
         format!("SELECT CAST(v AS TEXT) FROM relationships WHERE k IN ({marks})"),
         keys,
      )
      .await?;
      for friend in json_rows(&friends) {
         if let (Some(id), Some(nick)) = (
            friend.get("user_id").or_else(|| friend.get("id")).and_then(|id| id.unsigned()),
            text_of(&friend, "nickname"),
         ) {
            names.insert(id, nick);
         }
      }
   }
   Ok(names)
}

fn recipient_ids(channel: &Value) -> Vec<u64> {
   let from_ids: Vec<u64> = channel
      .get("recipient_ids")
      .map(|ids| ids.items())
      .unwrap_or_default()
      .iter()
      .filter_map(Value::unsigned)
      .collect();
   if !from_ids.is_empty() {
      return from_ids;
   }
   channel
      .get("recipients")
      .map(|users| users.items())
      .unwrap_or_default()
      .iter()
      .filter_map(|user| user.get("id")?.unsigned())
      .collect()
}

async fn is_bot(user: u64) -> Result<bool, String> {
   let rows = sql(
      "SELECT CAST(v AS TEXT) FROM users WHERE k = ? LIMIT 1".to_owned(),
      vec![format!("{user:020}")],
   )
   .await?;
   Ok(json_rows(&rows)
      .first()
      .and_then(|user| user.get("bot"))
      .and_then(|bot| bot.boolean())
      .unwrap_or(false))
}

/// Group DMs that `user` is in, newest activity first.
async fn mutual_groups(user: u64) -> Result<Vec<Group>, String> {
   let rows = sql(
      format!(
         "SELECT CAST(v AS TEXT) FROM channels \
          WHERE json_extract(CAST(v AS TEXT), '$.type') = {GROUP_DM}"
      ),
      Vec::new(),
   )
   .await?;
   let found: Vec<(Value, Vec<u64>)> = json_rows(&rows)
      .into_iter()
      .map(|channel| {
         let recipients = recipient_ids(&channel);
         (channel, recipients)
      })
      .filter(|(_, recipients)| recipients.contains(&user))
      .collect();
   let mut unnamed: Vec<u64> = found
      .iter()
      .filter(|(channel, _)| text_of(channel, "name").is_none())
      .flat_map(|(_, recipients)| recipients.iter().copied())
      .collect();
   unnamed.sort_unstable();
   unnamed.dedup();
   let names = names(&unnamed).await?;
   let mut groups: Vec<Group> = found
      .into_iter()
      .filter_map(|(channel, recipients)| {
         let id = channel.get("id")?.unsigned()?;
         let name = text_of(&channel, "name").unwrap_or_else(|| {
            recipients
               .iter()
               .filter_map(|id| names.get(id).cloned())
               .collect::<Vec<_>>()
               .join(", ")
         });
         let icon = text_of(&channel, "icon")
            .filter(|hash| hash.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
            .map(|hash| format!("https://cdn.discordapp.com/channel-icons/{id}/{hash}.png?size=80"));
         Some(Group {
            id,
            name: if name.is_empty() { "Unnamed group".to_owned() } else { name },
            icon,
            members: recipients.len() + 1,
            last_message: channel
               .get("last_message_id")
               .and_then(|id| id.unsigned())
               .unwrap_or(id),
         })
      })
      .collect();
   groups.sort_by(|a, b| b.last_message.cmp(&a.last_message).then(a.id.cmp(&b.id)));
   Ok(groups)
}

fn node(component: &Component) -> Result<Node, String> {
   Node::create(0, component).map_err(|err| err.name().to_owned())
}

fn stack(gap: Space, align: Align) -> Stack {
   Stack {
      gap,
      align,
      wrap: false,
   }
}

fn text(value: String, style: TextStyle) -> Result<Node, String> {
   node(&Component::Text(Text {
      value,
      style,
      color: None,
   }))
}

fn count_text(count: usize) -> String {
   let lead = if count == 0 { "No".to_owned() } else { count.to_string() };
   format!("{lead} Mutual Group{}", if count == 1 { "" } else { "s" })
}

fn group_row(index: usize, group: &Group) -> Result<Node, String> {
   let row = node(&Component::Row(stack(Space::Md, Align::Center)))?;
   if let Some(url) = &group.icon {
      let image = node(&Component::Image(Image {
         url:    url.clone(),
         width:  ICON_PX,
         height: ICON_PX,
      }))?;
      row.insert(&image, None);
   }
   let details = node(&Component::Column(stack(Space::Xs, Align::Start)))?;
   details.insert(&text(group.name.clone(), TextStyle::Label)?, None);
   details.insert(&text(format!("{} Members", group.members), TextStyle::Muted)?, None);
   row.insert(&details, None);
   let tag = OPEN_BASE + u32::try_from(index).map_err(|_| "too many groups".to_owned())?;
   let open = Node::create(
      tag,
      &Component::Button(Button {
         label:    "Open".to_owned(),
         icon:     None,
         style:    ButtonStyle::Secondary,
         active:   false,
         disabled: false,
      }),
   )
   .map_err(|err| err.name().to_owned())?;
   row.insert(&open, None);
   Ok(row)
}

/// Fills `root` with the list and returns the ids of the groups it lists, in order.
fn fill(root: &Node, user: u64, groups: Result<Vec<Group>, String>) -> Result<Vec<u64>, String> {
   let groups = match groups {
      Ok(groups) => groups,
      Err(err) => {
         write(Level::Warn, &format!("group DMs for {user}: {err}"));
         root.insert(&text("Couldn't read your group chats".to_owned(), TextStyle::Muted)?, None);
         return Ok(Vec::new());
      },
   };
   root.insert(&text(count_text(groups.len()), TextStyle::Heading)?, None);
   if groups.is_empty() {
      root.insert(
         &text("You don't have any group chats in common".to_owned(), TextStyle::Muted)?,
         None,
      );
      return Ok(Vec::new());
   }
   let list = node(&Component::Scroll(sunbird::plugin::ui::Scroll {
      max_height: None,
      columns:    1,
   }))?;
   let column = node(&Component::Column(stack(Space::Sm, Align::Stretch)))?;
   for (index, group) in groups.iter().enumerate() {
      column.insert(&group_row(index, group)?, None);
   }
   list.insert(&column, None);
   root.insert(&list, None);
   Ok(groups.iter().map(|group| group.id).collect())
}

/// Builds the list for `user`, with its count as the title the original gives its tab.
async fn build(user: u64) -> Result<(Node, String, Vec<u64>), String> {
   let root = Node::create(PAGE, &Component::Column(stack(Space::Md, Align::Stretch)))
      .map_err(|err| err.name().to_owned())?;
   if current_user() == Some(user) {
      root.insert(&text("This is you".to_owned(), TextStyle::Muted)?, None);
      return Ok((root, "Mutual Groups".to_owned(), Vec::new()));
   }
   if is_bot(user).await.unwrap_or(false) {
      root.insert(&text("Bots aren't in group chats".to_owned(), TextStyle::Muted)?, None);
      return Ok((root, "Mutual Groups".to_owned(), Vec::new()));
   }
   let groups = fill(&root, user, mutual_groups(user).await)?;
   Ok((root, count_text(groups.len()), groups))
}

/// The list as the profile tab's page.
async fn open_tab(user: u64) -> Result<(), String> {
   let (root, _, groups) = build(user).await?;
   let mounted = TAB_HANDLE
      .with_borrow(|tab| tab.as_ref().map(|tab| tab.show(user, &root)))
      .ok_or("no profile tab")?
      .map_err(|err| err.name().to_owned())?;
   SHOWN.set(Some(Shown {
      _root: root,
      _mounted: mounted,
      groups,
   }));
   Ok(())
}

/// The list as a page of its own, from the row on people's context menu.
async fn open_from_menu(user: u64) -> Result<(), String> {
   let (root, title, groups) = build(user).await?;
   let mounted = open_page(&title, &root).map_err(|err| err.name().to_owned())?;
   SHOWN.set(Some(Shown {
      _root: root,
      _mounted: mounted,
      groups,
   }));
   Ok(())
}

/// Opens group `index` of the list on screen and closes the list, as the original's rows do.
fn open_group(index: usize) {
   let Some(channel) = SHOWN.with_borrow(|shown| shown.as_ref()?.groups.get(index).copied()) else {
      return;
   };
   match open_url(&format!("discord://-/channels/@me/{channel}")) {
      Ok(()) => {
         SHOWN.take();
      },
      Err(err) => {
         write(Level::Warn, &format!("opening group {channel}: {}", err.name()));
         toast("Couldn't open the group chat");
      },
   }
}

/// One button of the `profile` surface.
#[derive(sunbird_sdk::ToJson)]
struct ProfileButton {
   id:    String,
   label: String,
}

fn payload_user(payload: &Value) -> Option<u64> {
   payload.get("user")?.text()?.parse().ok()
}

/// The `buttons` answer for the profile in `payload`: one button titled with
/// the count, as the original titles its tab. Nothing on your own profile.
fn profile_buttons(payload: &str) -> Option<String> {
   let user = payload_user(&Value::parse(payload)?)?;
   if current_user() == Some(user) {
      return None;
   }
   let count = known(user);
   if matches!(count, Some(Count::Bot)) {
      return None;
   }
   let label = match count {
      Some(Count::Groups(count)) => count_text(count),
      _ => "Mutual Groups".to_owned(),
   };
   Some(
      vec![ProfileButton {
         id: BUTTON.to_owned(),
         label,
      }]
      .to_json(),
   )
}

/// `user`'s count, `None` while unknown, which asks for it.
fn known(user: u64) -> Option<Count> {
   let count = COUNTS.with_borrow_mut(|counts| {
      match counts.get(&user) {
         Some(count) => Some(*count),
         None => {
            if counts.len() >= COUNTS_KEPT {
               counts.clear();
            }
            counts.insert(user, None);
            None
         },
      }
   });
   if count.is_none() {
      defer(COUNT, user);
   }
   count.flatten()
}

/// Counts `user`'s mutual groups for the profile button, then redraws it.
async fn count(user: u64) {
   let counted = match is_bot(user).await {
      Ok(true) => Ok(Count::Bot),
      Ok(false) => mutual_groups(user).await.map(|groups| Count::Groups(groups.len())),
      Err(err) => Err(err),
   };
   match counted {
      Ok(count) => {
         COUNTS.with_borrow_mut(|counts| counts.insert(user, Some(count)));
         let _ = call(
            Surface::Profile.name(),
            ProfileOp::Refresh.name(),
            &format!("{{\"user\":\"{user}\"}}"),
         );
      },
      Err(err) => {
         COUNTS.with_borrow_mut(|counts| counts.remove(&user));
         write(Level::Warn, &format!("group DMs for {user}: {err}"));
      },
   }
}

/// A press on the profile button: the list on a page, its count refreshed.
async fn pressed(payload: &str) {
   let Some(payload) = Value::parse(payload) else { return };
   let what = payload.get("what").and_then(|what| what.text());
   let id = payload.get("id").and_then(|id| id.text());
   if what.as_deref() != Some("button") || id.as_deref() != Some(BUTTON) {
      return;
   }
   let Some(user) = payload_user(&payload) else { return };
   COUNTS.with_borrow_mut(|counts| counts.remove(&user));
   if let Err(err) = open_from_menu(user).await {
      write(Level::Warn, &format!("mutual groups page: {err}"));
      toast("Couldn't show mutual groups");
   }
}

/// Listens for the profile's buttons and their presses. Empty where the host
/// has no profile surface.
fn listen_profile() -> Vec<Listener> {
   let buttons = listen(PROFILE, Surface::Profile.name(), ProfileKind::Buttons.name(), "null");
   let pressed = listen(PROFILE, Surface::Profile.name(), ProfileKind::Pressed.name(), "null");
   match (buttons, pressed) {
      (Ok(buttons), Ok(pressed)) => vec![buttons, pressed],
      (Err(err), _) | (_, Err(err)) => {
         write(Level::Info, &format!("no profile buttons, using the tab and menu row: {}", err.name()));
         Vec::new()
      },
   }
}

struct MutualGroupDms;

#[sunbird_sdk::plugin(
   grants: [gateway, surfaces],
   description: "Shows the group chats you share with someone in a Mutual Groups tab on their profile and in their right-click menu",
   version: "1.2.0",
   author: "Cindercord",
)]
impl Plugin for MutualGroupDms {
   async fn init() -> Result<(), String> {
      // A "N Mutual Groups" button on profiles, standing in for the original's
      // profile tab; without the surface, the older tab and a menu row.
      let hooks = listen_profile();
      if !hooks.is_empty() {
         PROFILE_HOOKS.set(hooks);
         return Ok(());
      }
      let tab = add_profile_tab(TAB, "Mutual Groups", 0).map_err(|err| err.name().to_owned())?;
      TAB_HANDLE.set(Some(tab));
      let menu = add_menu_action(MENU, MenuTarget::User, &MenuAction {
         row:         Choice {
            label:  "Mutual Groups".to_owned(),
            icon:   None,
            danger: false,
         },
         priority:    0,
         conditional: true,
         children:    Vec::new(),
      })
      .map_err(|err| write(Level::Info, &format!("no menu row on people: {}", err.name())))
      .ok();
      MENU_ROW.set(menu);
      Ok(())
   }

   fn menu_action_visible(tag: u32, target: MenuTarget, id: u64) -> bool {
      tag == MENU
         && matches!(target, MenuTarget::User)
         && current_user() != Some(id)
         && !matches!(known(id), Some(Count::Bot))
   }

   async fn menu_action(tag: u32, _child: Option<u32>, target: MenuTarget, id: u64) {
      if tag != MENU || !matches!(target, MenuTarget::User) {
         return;
      }
      if let Err(err) = open_from_menu(id).await {
         write(Level::Warn, &format!("mutual groups page: {err}"));
         toast("Couldn't show mutual groups");
      }
   }

   async fn deferred(tag: u32, id: u64) {
      if tag == COUNT {
         count(id).await;
      }
   }

   fn surface_filter(tag: u32, _area: String, kind: String, payload: String) -> Option<String> {
      (tag == PROFILE && kind == ProfileKind::Buttons.name()).then(|| profile_buttons(&payload))?
   }

   async fn surface_event(tag: u32, _area: String, kind: String, payload: String) {
      if tag == PROFILE && kind == ProfileKind::Pressed.name() {
         pressed(&payload).await;
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match (tag, event) {
         (TAB, Event::Opened(user)) => {
            if let Err(err) = open_tab(user).await {
               write(Level::Warn, &format!("mutual groups tab: {err}"));
            }
         },
         (PAGE, Event::Dismissed) => {
            SHOWN.take();
         },
         (tag, Event::Press) if tag >= OPEN_BASE => open_group((tag - OPEN_BASE) as usize),
         _ => {},
      }
   }
}
