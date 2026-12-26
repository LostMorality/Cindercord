//! Clickable roles: pressing a role in a profile, or its heading in the member
//! list, opens a popout beside it with the role's name, how many have it and
//! the first 20 of them, "and N more" under those, as the original's does.
//! Member lists are kept for a minute.

use std::{
   cell::RefCell,
   collections::HashMap,
};

use sunbird::plugin::{
   discord::get,
   gateway,
   host::{
      now,
      sleep,
   },
   json::Value,
   stores::{
      Cell,
      sql,
   },
   surfaces::{
      Listener,
      call,
      listen,
   },
   ui::current_place,
};
use sunbird_sdk::{
   PresenceKind,
   PresenceOp,
   ProfileKind,
   ProfileOp,
   Surface,
};

const TAG_PROFILE: u32 = 1;
const TAG_PRESENCE: u32 = 2;
/// Members listed before the rest fold into "and N more".
const SHOWN: usize = 20;
/// How long a role's member list is reused, in milliseconds.
const KEEP_MS: u64 = 60_000;
/// How long the server gets to answer a request for members.
const ANSWER_MS: u32 = 5_000;

/// Someone in the list: what they're called and the hash of their picture.
#[derive(Clone)]
struct Person {
   name:   String,
   avatar: Option<String>,
}

/// The list of who has a role, but for their names.
struct Popout {
   guild: String,
   role:  String,
   head:  String,
   shown: Vec<String>,
   more:  String,
}

impl Popout {
   /// Draws it with the members `people` knows, or `note` when it knows none.
   fn draw(&self, people: &HashMap<String, Person>, note: &str) {
      if people.is_empty() {
         show(&self.role, false, &self.head, note);
      } else {
         let list = rows(&self.shown, people);
         show(
            &self.role,
            false,
            &self.head,
            &format!("\"rows\":[{list}],\"more\":{}", self.more),
         );
      }
   }

   fn missing(&self, people: &HashMap<String, Person>) -> Vec<String> {
      self
         .shown
         .iter()
         .filter(|id| !people.contains_key(*id))
         .cloned()
         .collect()
   }
}

#[derive(Default)]
struct State {
   /// The `profile` surface's pressed hook, and the answers to
   /// [`State::asked`].
   hooks: Vec<Listener>,
   /// Whether members can be asked for on Discord's own connection.
   asks:  bool,
   /// The list that waits for members, by its request's nonce.
   asked: Option<(String, Popout, HashMap<String, Person>)>,
   /// Member ids by `(guild, role)`, with when they were read.
   ids:   HashMap<(String, String), (u64, Vec<String>)>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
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

/// Who a user object describes, if it has a name.
fn person(user: &Value) -> Option<Person> {
   Some(Person {
      name:   display_name(user)?,
      avatar: field(user, "avatar"),
   })
}

/// The people behind `ids` from the user cache, whose keys are ids padded to 20
/// digits; ids it doesn't know stay out.
async fn cached_people(ids: &[String]) -> HashMap<String, Person> {
   let keys = ids
      .iter()
      .filter_map(|id| id.parse::<u64>().ok())
      .map(|id| format!("{id:020}"))
      .collect::<Vec<_>>();
   if keys.is_empty() {
      return HashMap::new();
   }
   let marks = vec!["?"; keys.len()].join(",");
   let query = format!("SELECT k, CAST(v AS TEXT) AS v FROM users WHERE k IN ({marks})");
   let Ok(rows) = sql(query, keys).await else {
      return HashMap::new();
   };
   let column = |name: &str| rows.columns.iter().position(|column| column == name);
   let (Some(key), Some(value)) = (column("k"), column("v")) else {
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
         Some((
            id.to_string(),
            person(&Value::parse(&cell(row.get(value))?)?)?,
         ))
      })
      .collect()
}

/// Asks for the members `ids` of `guild` in one request on Discord's own
/// connection, like the original's `requestMembersById`. Answers its nonce.
fn ask(guild: &str, ids: &[String]) -> Option<String> {
   let ids = ids
      .iter()
      .map(|id| format!("\"{id}\""))
      .collect::<Vec<_>>()
      .join(",");
   let asked = call(
      Surface::Presence.name(),
      PresenceOp::RequestMembers.name(),
      &format!("{{\"guild\":\"{guild}\",\"user_ids\":[{ids}]}}"),
   )
   .ok()?;
   field(&Value::parse(&asked)?, "nonce")
}

/// Adds the members the server answered with to the list that waits for them.
fn answered(payload: &Value) {
   let waits = STATE.with_borrow_mut(|state| {
      let nonce = field(payload, "nonce");
      state
         .asked
         .take_if(|(asked, ..)| nonce.as_ref() == Some(asked))
   });
   let Some((_, popout, mut people)) = waits else {
      return;
   };
   for member in payload.get("members").map(|list| list.items()).unwrap_or_default() {
      let Some(user) = member.get("user") else { continue };
      if let (Some(id), Some(person)) = (field(&user, "id"), person(&user)) {
         people.insert(id, person);
      }
   }
   popout.draw(&people, NOBODY);
}

/// The people the user cache lacks, where Discord's connection takes no
/// requests: read one by one from the server's member list, or from their
/// profile, since Discord refuses `/users/{id}`. Ids that fail stay out.
async fn fetched_people(guild: &str, ids: &[String]) -> HashMap<String, Person> {
   let mut people = HashMap::new();
   for id in ids {
      let member = body(format!("/guilds/{guild}/members/{id}")).await.ok();
      let mut found = member
         .as_ref()
         .and_then(|member| member.get("user"))
         .as_ref()
         .and_then(person);
      if found.is_none() {
         found = body(format!("/users/{id}/profile?with_mutual_guilds=false"))
            .await
            .ok()
            .and_then(|profile| profile.get("user"))
            .as_ref()
            .and_then(person);
      }
      if let Some(found) = found {
         people.insert(id.clone(), found);
      }
   }
   people
}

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

/// Someone's picture, or the default one their id picks.
fn picture(id: &str, avatar: Option<&str>) -> String {
   match avatar {
      Some(hash) => format!("https://cdn.discordapp.com/avatars/{id}/{hash}.webp?size=48"),
      None => {
         let pick = (id.parse::<u64>().unwrap_or(0) >> 22) % 6;
         format!("https://cdn.discordapp.com/embed/avatars/{pick}.png")
      },
   }
}

/// The popout's list for `ids`, in their order, without the ones nobody is
/// known for.
fn rows(ids: &[String], people: &HashMap<String, Person>) -> String {
   ids.iter()
      .filter_map(|id| {
         let person = people.get(id)?;
         Some(format!(
            "{{\"user\":\"{id}\",\"image\":{},\"label\":{}}}",
            quote(&picture(id, person.avatar.as_deref())),
            quote(&person.name)
         ))
      })
      .collect::<Vec<_>>()
      .join(",")
}

/// Draws the popout of `role`: `title` is its JSON title, `rest` the members or
/// a note.
fn show(role: &str, open: bool, title: &str, rest: &str) {
   let args =
      format!("{{\"id\":\"role-{role}\",\"open\":{open},\"width\":250,\"title\":{title},{rest}}}");
   let _ = call(Surface::Profile.name(), ProfileOp::Popout.name(), &args);
}

/// The popout's title: the role's colour, its name and how many have it.
fn title(name: &str, color: Option<u64>, count: usize) -> String {
   let dot = color
      .filter(|color| *color != 0)
      .map_or_else(|| "null".to_owned(), |color| color.to_string());
   format!(
      "{{\"dot\":{dot},\"text\":{},\"count\":\"{count}\"}}",
      quote(name)
   )
}

/// The server `guild` as the client has it stored.
async fn cached_server(guild: &str) -> Option<Value> {
   let id = guild.parse::<u64>().ok()?;
   first_json(
      "SELECT CAST(v AS TEXT) FROM guilds WHERE k = ? LIMIT 1".to_owned(),
      vec![format!("{id:020}")],
   )
   .await
}

/// `role` where newer builds keep it, in a table of its own.
async fn stored_role(guild: &str, role: &str) -> Option<(String, Option<u64>)> {
   let (guild, role) = (guild.parse::<u64>().ok()?, role.parse::<u64>().ok()?);
   let role = first_json(
      "SELECT CAST(v AS TEXT) FROM roles WHERE k = ? LIMIT 1".to_owned(),
      vec![format!("{guild:020}:{role:020}")],
   )
   .await?;
   Some((
      field(&role, "name")?,
      role.get("color").and_then(|color| color.unsigned()),
   ))
}

/// The first cell `query` finds, read as JSON.
async fn first_json(query: String, args: Vec<String>) -> Option<Value> {
   let rows = sql(query, args).await.ok()?;
   match rows.rows.first()?.first()? {
      Cell::Text(text) => Value::parse(text),
      Cell::Blob(bytes) => Value::parse(std::str::from_utf8(bytes).ok()?),
      _ => None,
   }
}

/// The role's name and colour: from the server the client has stored, else
/// from the server's role list.
async fn named(guild: &str, role: &str) -> (String, Option<u64>) {
   let find = |roles: &[Value]| {
      let role = roles
         .iter()
         .find(|item| field(item, "id").as_deref() == Some(role))?;
      Some((
         field(role, "name")?,
         role.get("color").and_then(|color| color.unsigned()),
      ))
   };
   let known = cached_server(guild)
      .await
      .and_then(|server| server.get("roles"))
      .and_then(|roles| find(&roles.items()));
   if let Some(known) = known {
      return known;
   }
   if let Some(stored) = stored_role(guild, role).await {
      return stored;
   }
   let listed = body(format!("/guilds/{guild}/roles")).await.ok();
   listed
      .and_then(|roles| find(&roles.items()))
      .unwrap_or_else(|| ("Unknown Role".to_owned(), None))
}

const LOADING: &str = "\"note\":\"Loading members...\"";
const NOBODY: &str = "\"note\":\"No members found.\"";

/// Opens the list of who has `role` in the server that's open.
async fn open_role(role: &str) {
   let Some(guild) = current_place().guild.map(|guild| guild.to_string()) else {
      return;
   };
   STATE.with_borrow_mut(|state| state.asked = None);
   show(role, true, &title("", None, 0), LOADING);
   let (name, color) = named(&guild, role).await;
   show(role, false, &title(&name, color, 0), LOADING);
   let ids = member_ids(&guild, role).await.unwrap_or_default();
   let head = title(&name, color, ids.len());
   let shown = &ids[..ids.len().min(SHOWN)];
   if shown.is_empty() {
      show(role, false, &head, NOBODY);
      return;
   }
   let more = match ids.len() - shown.len() {
      0 => "null".to_owned(),
      rest => format!("\"and {rest} more\""),
   };
   let popout = Popout {
      guild,
      role: role.to_owned(),
      shown: shown.to_vec(),
      head,
      more,
   };
   let mut people = cached_people(shown).await;
   let missing = popout.missing(&people);
   if missing.is_empty() {
      popout.draw(&people, NOBODY);
      return;
   }
   popout.draw(&people, LOADING);
   let nonce = STATE
      .with_borrow(|state| state.asks)
      .then(|| ask(&popout.guild, &missing))
      .flatten();
   let Some(nonce) = nonce else {
      people.extend(fetched_people(&popout.guild, &missing).await);
      popout.draw(&people, NOBODY);
      return;
   };
   STATE.with_borrow_mut(|state| state.asked = Some((nonce.clone(), popout, people)));
   sleep(ANSWER_MS).await;
   // The server says nothing when it has none of them.
   let waits =
      STATE.with_borrow_mut(|state| state.asked.take_if(|(asked, ..)| *asked == nonce));
   if let Some((_, popout, people)) = waits {
      popout.draw(&people, NOBODY);
   }
}

struct ClickableRoles;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [discord_read, gateway, surfaces],
   description: "Click on roles in user profiles and the member list to see which members have them",
   version: "0.5.0",
   author: "Cindercord",
)]
impl Plugin for ClickableRoles {
   async fn init() -> Result<(), String> {
      // A grant holds only while its import is in the build.
      std::hint::black_box(gateway::online_friends as fn() -> _);
      let pressed = listen(
         TAG_PROFILE,
         Surface::Profile.name(),
         ProfileKind::Pressed.name(),
         "null",
      )
      .map_err(|err| format!("needs the profile surface: {}", err.name()))?;
      let chunks = listen(
         TAG_PRESENCE,
         Surface::Presence.name(),
         PresenceKind::MembersChunk.name(),
         "null",
      )
      .ok();
      STATE.with_borrow_mut(|state| {
         state.asks = chunks.is_some();
         state.hooks = std::iter::once(pressed).chain(chunks).collect();
      });
      Ok(())
   }

   async fn surface_event(tag: u32, _area: String, kind: String, payload: String) {
      if tag == TAG_PRESENCE {
         if let Some(payload) = Value::parse(&payload) {
            answered(&payload);
         }
         return;
      }
      if tag != TAG_PROFILE || kind != ProfileKind::Pressed.name() {
         return;
      }
      let Some(payload) = Value::parse(&payload) else { return };
      if field(&payload, "what").as_deref() != Some("role") {
         return;
      }
      if let Some(role) = field(&payload, "id").filter(|id| id.parse::<u64>().is_ok()) {
         open_role(&role).await;
      }
   }
}
