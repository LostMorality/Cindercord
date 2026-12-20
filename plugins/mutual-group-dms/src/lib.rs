use std::{
   cell::{
      Cell as Counter,
      RefCell,
   },
   collections::HashMap,
};

use sunbird::plugin::{
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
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
   ui::{
      open_url,
      toast,
   },
};
use sunbird_sdk::{
   ProfileKind,
   ProfileOp,
   Surface,
};

const PROFILE: u32 = 1;
const CHANNELS: u32 = 2;
const COUNT: u32 = 3;
const KEPT: usize = 256;
const GROUP_DM: u64 = 3;
const TAB_ID: &str = "mutual-groups";
/// What can change which groups two people share.
const CHANNEL_EVENTS: [&str; 5] = [
   "CHANNEL_CREATE",
   "CHANNEL_UPDATE",
   "CHANNEL_DELETE",
   "CHANNEL_RECIPIENT_ADD",
   "CHANNEL_RECIPIENT_REMOVE",
];

/// What a profile shows: bots get nothing, like the original.
enum Known {
   Bot,
   Groups(Vec<Group>),
}

struct Group {
   id:           u64,
   name:         String,
   icon:         Option<String>,
   members:      usize,
   last_message: u64,
}

thread_local! {
   /// Mutual groups by user, `None` while they are being read.
   static KNOWN: RefCell<HashMap<u64, Option<Known>>> = RefCell::new(HashMap::new());
   /// Goes up when what is known is dropped, so a read begun before is too.
   static GENERATION: Counter<u64> = const { Counter::new(0) };
   static LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
   static SUBSCRIPTIONS: RefCell<Vec<Subscription>> = const { RefCell::new(Vec::new()) };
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

fn count_text(count: usize) -> String {
   let lead = if count == 0 { "No".to_owned() } else { count.to_string() };
   format!("{lead} Mutual Group{}", if count == 1 { "" } else { "s" })
}

/// `text` as a JSON string.
fn quote(text: &str) -> String {
   let mut out = String::with_capacity(text.len() + 2);
   out.push('"');
   for c in text.chars() {
      match c {
         '"' => out.push_str("\\\""),
         '\\' => out.push_str("\\\\"),
         c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
         c => out.push(c),
      }
   }
   out.push('"');
   out
}

/// The tab as `profile`'s `tabs` filter takes it.
fn tab(groups: &[Group]) -> String {
   let items = groups
      .iter()
      .map(|group| {
         let icon = group
            .icon
            .as_ref()
            .map(|url| format!(",\"icon\":{}", quote(url)))
            .unwrap_or_default();
         format!(
            "{{\"id\":\"{}\",\"title\":{},\"subtitle\":\"{} Members\"{icon}}}",
            group.id,
            quote(&group.name),
            group.members
         )
      })
      .collect::<Vec<_>>()
      .join(",");
   format!(
      "[{{\"id\":\"{TAB_ID}\",\"title\":{},\"empty\":\"You don't have any group chats in \
       common\",\"items\":[{items}]}}]",
      quote(&count_text(groups.len()))
   )
}

/// `user`'s tab, `None` for a bot and while the groups are being read.
fn answer(user: u64) -> Option<String> {
   KNOWN.with_borrow_mut(|known| {
      if let Some(entry) = known.get(&user) {
         return match entry {
            Some(Known::Groups(groups)) => Some(tab(groups)),
            Some(Known::Bot) | None => None,
         };
      }
      if known.len() >= KEPT {
         known.clear();
      }
      known.insert(user, None);
      defer(COUNT, user);
      None
   })
}

fn refresh(args: &str) {
   let _ = call(Surface::Profile.name(), ProfileOp::Refresh.name(), args);
}

/// Drops what is known. Answers whether there was anything.
fn forget() -> bool {
   GENERATION.set(GENERATION.get().wrapping_add(1));
   KNOWN.with_borrow_mut(|known| !std::mem::take(known).is_empty())
}

/// Reads `user`'s mutual groups, or notes that they are a bot. A change while
/// reading drops the answer; the profile has asked again by then.
async fn read(user: u64) {
   let generation = GENERATION.get();
   let found = match is_bot(user).await {
      Ok(true) => Ok(Known::Bot),
      Ok(false) => mutual_groups(user).await.map(Known::Groups),
      Err(err) => Err(err),
   };
   if GENERATION.get() != generation {
      return;
   }
   match found {
      Ok(found) => {
         let shows = matches!(found, Known::Groups(_));
         KNOWN.with_borrow_mut(|known| known.insert(user, Some(found)));
         if shows {
            refresh(&format!("{{\"user\":\"{user}\"}}"));
         }
      },
      Err(err) => {
         KNOWN.with_borrow_mut(|known| known.remove(&user));
         write(Level::Warn, &format!("group DMs for {user}: {err}"));
      },
   }
}

struct MutualGroupDms;

#[sunbird_sdk::plugin(
   grants: [gateway, surfaces],
   description: "Shows the group chats you share with someone in a Mutual Groups tab on their full profile",
   version: "2.0.0",
   author: "Cindercord",
)]
impl Plugin for MutualGroupDms {
   async fn init() -> Result<(), String> {
      let on = |kind: ProfileKind| {
         listen(PROFILE, Surface::Profile.name(), kind.name(), "null")
            .map_err(|err| format!("no tab on profiles: {}", err.name()))
      };
      LISTENERS.set(vec![on(ProfileKind::Tabs)?, on(ProfileKind::Pressed)?]);
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      SUBSCRIPTIONS.set(
         CHANNEL_EVENTS
            .iter()
            .map(|event| {
               subscribe(CHANNELS, event, all)
                  .map_err(|err| format!("no {event} events here: {}", err.name()))
            })
            .collect::<Result<_, _>>()?,
      );
      Ok(())
   }

   async fn account_switched(_user: u64) {
      forget();
      refresh("null");
   }

   async fn gateway_event(_tag: u32, payload: &Payload) {
      let json = payload.json();
      if json.get("guild_id").is_some_and(|id| id.text().is_some()) {
         return;
      }
      if forget() {
         refresh("null");
      }
   }

   async fn deferred(tag: u32, id: u64) {
      if tag == COUNT {
         read(id).await;
      }
   }

   fn surface_filter(_tag: u32, _area: String, kind: String, payload: String) -> Option<String> {
      if kind != ProfileKind::Tabs.name() {
         return None;
      }
      let user = Value::parse(&payload)?.get("user")?.unsigned()?;
      (current_user() != Some(user))
         .then(|| answer(user))
         .flatten()
   }

   async fn surface_event(_tag: u32, _area: String, kind: String, payload: String) {
      if kind != ProfileKind::Pressed.name() {
         return;
      }
      let Some(json) = Value::parse(&payload) else {
         return;
      };
      if text_of(&json, "what").as_deref() != Some("tab-item") {
         return;
      }
      let channel = json.get("id").and_then(|id| id.unsigned());
      let user = json.get("user").and_then(|user| user.unsigned());
      let (Some(channel), Some(user)) = (channel, user) else {
         return;
      };
      let ours = KNOWN.with_borrow(|known| {
         matches!(known.get(&user), Some(Some(Known::Groups(groups)))
            if groups.iter().any(|group| group.id == channel))
      });
      if !ours {
         return;
      }
      if let Err(err) = open_url(&format!("discord://-/channels/@me/{channel}")) {
         write(
            Level::Warn,
            &format!("opening group {channel}: {}", err.name()),
         );
         toast("Couldn't open the group chat");
      }
   }
}
