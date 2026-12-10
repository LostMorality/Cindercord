use std::{
   cell::RefCell,
   collections::HashMap,
};

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   host::current_user,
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
   types::Place,
   ui::{
      Align,
      Component,
      Image,
      Mounted,
      Node,
      ProfileTab,
      Space,
      Stack,
      Text,
      TextStyle,
      add_profile_tab,
   },
};

const TAB: u32 = 1;
const PAGE: u32 = 2;
const GROUP_DM: u64 = 3;
const ICON_PX: u32 = 40;

struct Group {
   id:           u64,
   name:         String,
   icon:         Option<String>,
   members:      usize,
   last_message: u64,
}

thread_local! {
   static TAB_HANDLE: RefCell<Option<ProfileTab>> = const { RefCell::new(None) };
   static SHOWN: RefCell<Option<(Node, Mounted)>> = const { RefCell::new(None) };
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

fn group_row(group: &Group) -> Result<Node, String> {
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
   Ok(row)
}

fn fill(root: &Node, user: u64, groups: Result<Vec<Group>, String>) -> Result<(), String> {
   let groups = match groups {
      Ok(groups) => groups,
      Err(err) => {
         write(Level::Warn, &format!("group DMs for {user}: {err}"));
         root.insert(&text("Couldn't read your group chats".to_owned(), TextStyle::Muted)?, None);
         return Ok(());
      },
   };
   root.insert(&text(count_text(groups.len()), TextStyle::Heading)?, None);
   if groups.is_empty() {
      root.insert(
         &text("You don't have any group chats in common".to_owned(), TextStyle::Muted)?,
         None,
      );
      return Ok(());
   }
   let list = node(&Component::Scroll(sunbird::plugin::ui::Scroll {
      max_height: None,
      columns:    1,
   }))?;
   let column = node(&Component::Column(stack(Space::Sm, Align::Stretch)))?;
   for group in &groups {
      column.insert(&group_row(group)?, None);
   }
   list.insert(&column, None);
   root.insert(&list, None);
   Ok(())
}

async fn open(user: u64) -> Result<(), String> {
   let root = Node::create(PAGE, &Component::Column(stack(Space::Md, Align::Stretch)))
      .map_err(|err| err.name().to_owned())?;
   if current_user() == Some(user) {
      root.insert(&text("This is you".to_owned(), TextStyle::Muted)?, None);
   } else {
      fill(&root, user, mutual_groups(user).await)?;
   }
   let mounted = TAB_HANDLE
      .with_borrow(|tab| tab.as_ref().map(|tab| tab.show(user, &root)))
      .ok_or("no profile tab")?
      .map_err(|err| err.name().to_owned())?;
   SHOWN.set(Some((root, mounted)));
   Ok(())
}

struct MutualGroupDms;

#[sunbird_sdk::plugin(
   grants: [gateway],
   description: "Shows the group chats you share with someone in a Mutual Groups tab on their profile",
   version: "1.0.0",
   author: "Cindercord",
)]
impl Plugin for MutualGroupDms {
   async fn init() -> Result<(), String> {
      let tab = add_profile_tab(TAB, "Mutual Groups", 0).map_err(|err| err.name().to_owned())?;
      TAB_HANDLE.set(Some(tab));
      Ok(())
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match (tag, event) {
         (TAB, Event::Opened(user)) => {
            if let Err(err) = open(user).await {
               write(Level::Warn, &format!("mutual groups tab: {err}"));
            }
         },
         (PAGE, Event::Dismissed) => {
            SHOWN.take();
         },
         _ => {},
      }
   }
}
