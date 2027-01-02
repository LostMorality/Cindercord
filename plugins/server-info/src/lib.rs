//! Port of Equicord's ServerInfo by V, Nuckyz and Z1xus.
//! https://github.com/Equicord/Equicord/tree/main/src/plugins/serverInfo

mod presence;

use std::{
   cell::{
      Cell as StdCell,
      RefCell,
   },
   collections::{
      HashMap,
      HashSet,
   },
};

use exports::sunbird::plugin::ui_handler::Event;
use presence::Status;
use sunbird::plugin::{
   discord::{
      RequestError,
      get,
   },
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      current_user,
      local_offset,
      now,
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
   types::{
      Icon,
      Place,
   },
   ui::{
      Action,
      Align,
      BoxHover,
      BoxStyle,
      Button,
      ButtonStyle,
      Choice,
      Component,
      Dialog,
      DialogSize,
      Image,
      Justify,
      Label,
      Layer,
      MenuAction,
      MenuSide,
      MenuTarget,
      Mounted,
      Node,
      Scroll,
      Space,
      Stack,
      UiError,
      add_menu_action,
      open_dialog,
      open_image,
      open_url,
      toast,
   },
};
use sunbird_sdk::{
   MenuRow,
   MenusKind,
   PresenceKind,
   PresenceOp,
   Surface,
};

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Sorting {
   #[choice(value = "username", label = "Username")]
   Username,
   #[choice(value = "displayname", label = "Display Name")]
   DisplayName,
   #[choice(value = "none", label = "Dont Sort")]
   None,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "sorting",
      title = "Sorting",
      description = "Username or if applicable Display Name",
      default = Sorting::DisplayName
   )]
   sorting: Sorting,
}

const TAG_STATIC: u32 = 0;
const TAG_MENU: u32 = 1;
const TAG_ROOT: u32 = 2;
const TAG_ICON: u32 = 3;
const TAG_BANNER: u32 = 4;
const TAG_OWNER: u32 = 5;
const TAG_MORE: u32 = 6;
const TAG_SURFACE_ROWS: u32 = 7;
const TAG_SURFACE_PRESSED: u32 = 8;
const TAG_MEMBERS: u32 = 9;
const TAG_TAB: u32 = 10;
/// Plus the person's place in the open tab's list.
const TAG_PERSON: u32 = 1000;

const ROW: &str = "server-info";
const LABEL: &str = "Server Info";
const ROW_ICON: &str = "CircleInformation";

const TAB_NAMES: [&str; 5] = [
   "Server Info",
   "Friends",
   "Mutual Users",
   "Blocked Users",
   "Ignored Users",
];
const INFO: usize = 0;
const FRIENDS: usize = 1;
const MUTUAL: usize = 2;
const BLOCKED_USERS: usize = 3;
const IGNORED_USERS: usize = 4;
/// Discord answers for this many people a request.
const PEOPLE_ASKED: usize = 100;
/// Discord's relationship types for a friend and a blocked user.
const FRIEND: u64 = 1;
const BLOCKED: u64 = 2;
const DISCORD_EPOCH_MS: u64 = 1_420_070_400_000;
const USER_CHUNK: usize = 400;

/// The space at the sides of a dialog, which its title's row covers too.
const DIALOG_SIDE: u32 = 24;
const ICON_SIZE: u32 = 48;
/// How far below the title's place the tabs start.
const TABS_ABOVE: u32 = 41;
/// About how many letters of a description fit on a line.
const DESCRIPTION_LINE: usize = 75;
const COLUMNS: usize = 3;
const COLUMN_WIDTH: u32 = 184;
const BANNER_SIZE: (u32, u32) = (612, 334);
const LIST_HEIGHT: u32 = 480;
const MUTUAL_ICONS: usize = 3;
/// How many more people a list draws at a time.
const LIST_STEP: usize = 200;

#[derive(Clone)]
struct Person {
   id:       u64,
   username: String,
   global:   Option<String>,
   avatar:   Option<String>,
}

impl Person {
   fn display(&self) -> &str {
      self.global.as_deref().unwrap_or(&self.username)
   }
}

struct Server {
   name:        String,
   description: Option<String>,
   icon:        Option<String>,
   banner:      Option<String>,
}

/// What the Server Info tab shows besides the owner. `None` where it is
/// unknown.
#[derive(Clone, Default)]
struct Details {
   owner:        Option<u64>,
   joined:       Option<u64>,
   vanity:       Option<String>,
   locale:       Option<String>,
   verification: Option<u64>,
   boosts:       u64,
   tier:         u64,
   channels:     Option<u64>,
   roles:        Option<u64>,
}

struct Owner {
   id:     u64,
   avatar: String,
}

struct Mutual {
   person:  Person,
   servers: Vec<u64>,
}

#[derive(Default)]
struct Lists {
   friends: Vec<Person>,
   mutual:  Vec<Mutual>,
   blocked: Vec<Person>,
   ignored: Vec<Person>,
   /// Who else each tab would show, were they members the client knows.
   missing: [Vec<u64>; TAB_NAMES.len()],
   /// Name and icon of each server in `mutual`.
   servers: HashMap<u64, (String, Option<String>)>,
}

impl Lists {
   fn len(&self, tab: usize) -> usize {
      match tab {
         FRIENDS => self.friends.len(),
         MUTUAL => self.mutual.len(),
         BLOCKED_USERS => self.blocked.len(),
         IGNORED_USERS => self.ignored.len(),
         _ => 0,
      }
   }

   /// Puts `person`, who is a member after all, on the tabs that lacked them,
   /// and whether there were any.
   fn found(&mut self, person: &Person) -> bool {
      let mut any = false;
      for (tab, list) in [
         (FRIENDS, &mut self.friends),
         (BLOCKED_USERS, &mut self.blocked),
         (IGNORED_USERS, &mut self.ignored),
      ] {
         let missing = &mut self.missing[tab];
         if let Some(at) = missing.iter().position(|id| *id == person.id) {
            missing.swap_remove(at);
            list.push(person.clone());
            sort_people(list, |person| person);
            any = true;
         }
      }
      any
   }

   fn person(&self, tab: usize, index: usize) -> Option<&Person> {
      match tab {
         FRIENDS => self.friends.get(index),
         MUTUAL => self.mutual.get(index).map(|mutual| &mutual.person),
         BLOCKED_USERS => self.blocked.get(index),
         IGNORED_USERS => self.ignored.get(index),
         _ => None,
      }
   }
}

/// One of the account's relationships.
struct Relationship {
   id:      u64,
   kind:    u64,
   /// None when the source did not say.
   ignored: Option<bool>,
}

struct Page {
   _mounted:   Mounted,
   _footer:    Node,
   generation: u64,
   guild:      u64,
   root:       Node,
   header:     Node,
   body:       Option<Node>,
   tab:        usize,
   /// A tab shows its count once it has been open.
   visited:    [bool; TAB_NAMES.len()],
   /// Whether Discord was asked for the people a tab misses, and the requests.
   asked:      [bool; TAB_NAMES.len()],
   nonces:     Vec<String>,
   /// Those it was asked how they are.
   checked:    HashSet<u64>,
   shown:      usize,
   server:     Server,
   details:    Details,
   owner:      Option<Owner>,
   lists:      Option<Lists>,
   /// What of the people drawn changes with their presence.
   rows:       RefCell<HashMap<u64, Row>>,
}

struct Row {
   picture: Node,
   dot:     Option<Node>,
   text:    Node,
   line:    Option<Node>,
}

thread_local! {
   static HOOKS: RefCell<Vec<Subscription>> = const { RefCell::new(Vec::new()) };
   static ACTION: RefCell<Option<Action>> = const { RefCell::new(None) };
   static LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
   static PAGE: RefCell<Option<Page>> = const { RefCell::new(None) };
   static GENERATION: StdCell<u64> = const { StdCell::new(0) };
}

fn request_error(err: RequestError) -> &'static str {
   match err {
      RequestError::NoSessionYet => "not signed in yet",
      RequestError::BadPath => "bad request path",
      RequestError::Network => "network error",
   }
}

async fn fetch_json(path: &str) -> Result<Value, String> {
   let response = get(path.to_owned()).await.map_err(|err| request_error(err).to_owned())?;
   if !(200..300).contains(&response.status) {
      return Err(format!("Discord returned HTTP {}", response.status));
   }
   Value::parse(&response.body).ok_or_else(|| "Discord sent no JSON".to_owned())
}

fn cell_text(cell: Option<&Cell>) -> Option<String> {
   match cell? {
      Cell::Text(text) => Some(text.clone()),
      Cell::Integer(value) => Some(value.to_string()),
      Cell::Real(value) => Some(value.to_string()),
      Cell::Blob(bytes) => String::from_utf8(bytes.clone()).ok(),
      Cell::Null => None,
   }
}

fn cell_u64(cell: Option<&Cell>) -> Option<u64> {
   match cell? {
      Cell::Integer(value) => u64::try_from(*value).ok(),
      other => cell_text(Some(other))?.trim().parse().ok(),
   }
}

fn non_empty(text: Option<String>) -> Option<String> {
   text.filter(|text| !text.is_empty())
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
   let year = if month <= 2 { year - 1 } else { year };
   let era = year.div_euclid(400);
   let yoe = year - era * 400;
   let mp = (month + 9) % 12;
   let doy = (153 * mp + 2) / 5 + day - 1;
   let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
   era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
   let z = days + 719_468;
   let era = z.div_euclid(146_097);
   let doe = z - era * 146_097;
   let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
   let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
   let mp = (5 * doy + 2) / 153;
   let day = doy - (153 * mp + 2) / 5 + 1;
   let month = if mp < 10 { mp + 3 } else { mp - 9 };
   let year = yoe + era * 400 + i64::from(month <= 2);
   (year, month, day)
}

/// Milliseconds since the epoch from an ISO 8601 UTC timestamp like Discord's `joined_at`.
fn parse_iso(text: &str) -> Option<u64> {
   let part = |range: std::ops::Range<usize>| text.get(range)?.parse::<i64>().ok();
   let days = days_from_civil(part(0..4)?, part(5..7)?, part(8..10)?);
   let seconds = days * 86_400 + part(11..13)? * 3600 + part(14..16)? * 60 + part(17..19)?;
   u64::try_from(seconds).ok().map(|seconds| seconds * 1000)
}

/// `ms` on the user's clock, in seconds.
fn local_seconds(ms: u64) -> i64 {
   i64::try_from(ms / 1000).unwrap_or(0) + i64::from(local_offset(ms).unwrap_or(0))
}

/// As Discord's timestamps read: the time alone today, `Yesterday at 9:04 AM`,
/// and `12/11/26, 9:04 AM` before that.
fn format_time(ms: u64) -> String {
   let seconds = local_seconds(ms);
   let days = seconds.div_euclid(86_400);
   let (year, month, day) = civil_from_days(days);
   let rest = seconds.rem_euclid(86_400);
   let hour = rest / 3600;
   let half = if hour < 12 { "AM" } else { "PM" };
   let hour = match hour % 12 {
      0 => 12,
      hour => hour,
   };
   let clock = format!("{hour}:{:02} {half}", rest % 3600 / 60);
   match local_seconds(now()).div_euclid(86_400) - days {
      0 => clock,
      1 => format!("Yesterday at {clock}"),
      _ => format!("{month}/{day}/{:02}, {clock}", year.rem_euclid(100)),
   }
}

/// The picture `hash` at `path` of Discord's CDN, moving where it can.
fn picture_url(path: &str, hash: &str, size: u32) -> Option<String> {
   let valid = !hash.is_empty() && hash.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
   let kind = if hash.starts_with("a_") { "gif" } else { "png" };
   valid.then(|| format!("https://cdn.discordapp.com/{path}/{hash}.{kind}?size={size}"))
}

fn avatar_url(person: &Person, size: u32) -> String {
   person
      .avatar
      .as_deref()
      .and_then(|hash| picture_url(&format!("avatars/{}", person.id), hash, size))
      .unwrap_or_else(|| {
         format!(
            "https://cdn.discordapp.com/embed/avatars/{}.png",
            (person.id >> 22) % 6
         )
      })
}

/// Equicord's acronym of a server without an icon: the first letter of each
/// word.
fn acronym(name: &str) -> String {
   let mut letters = String::new();
   let mut inside = false;
   for c in name.replace("'s ", " ").chars() {
      let word = c.is_ascii_alphanumeric() || c == '_';
      if !(c.is_whitespace() || word && inside) {
         letters.push(c);
      }
      inside = word;
   }
   letters
}

fn sort_people<T>(list: &mut [T], person: impl Fn(&T) -> &Person) {
   match Options::load().sorting {
      Sorting::Username => {
         list.sort_by_cached_key(|item| person(item).username.to_lowercase());
      },
      Sorting::DisplayName => {
         list.sort_by_cached_key(|item| {
            let person = person(item);
            (person.display().to_lowercase(), person.username.to_lowercase())
         });
      },
      Sorting::None => {},
   }
}

/// Users from the client's cache, by id. Ids it lacks are left out.
async fn cached_users(ids: &[u64]) -> Result<HashMap<u64, Person>, String> {
   let mut people = HashMap::new();
   for chunk in ids.chunks(USER_CHUNK) {
      let marks = vec!["?"; chunk.len()].join(",");
      let query = format!(
         "SELECT k, json_extract(CAST(v AS TEXT), '$.username'), json_extract(CAST(v AS TEXT), \
          '$.global_name'), json_extract(CAST(v AS TEXT), '$.avatar') FROM users WHERE k IN ({marks})"
      );
      let rows = sql(query, chunk.iter().map(|id| format!("{id:020}")).collect()).await?;
      for row in &rows.rows {
         let Some(id) = cell_u64(row.first()) else {
            continue;
         };
         let username = non_empty(cell_text(row.get(1))).unwrap_or_else(|| id.to_string());
         people.insert(id, Person {
            id,
            username,
            global: non_empty(cell_text(row.get(2))),
            avatar: non_empty(cell_text(row.get(3))),
         });
      }
   }
   Ok(people)
}

fn person_or_id(people: &HashMap<u64, Person>, id: u64) -> Person {
   people.get(&id).cloned().unwrap_or_else(|| Person {
      id,
      username: id.to_string(),
      global: None,
      avatar: None,
   })
}

fn person_from_json(json: &Value) -> Option<Person> {
   let id = json.get("id")?.unsigned()?;
   let text = |key: &str| non_empty(json.get(key).and_then(|value| value.text()));
   Some(Person {
      id,
      username: text("username").unwrap_or_else(|| id.to_string()),
      global: text("global_name"),
      avatar: text("avatar"),
   })
}

/// The ids of the guild's members the client has cached. Member keys are `guild:user`, both
/// zero-padded to 20 digits.
async fn cached_members(guild: u64) -> Result<HashSet<u64>, String> {
   let rows = sql(
      "SELECT substr(k, 22) FROM members WHERE k LIKE ?".to_owned(),
      vec![format!("{guild:020}:%")],
   )
   .await?;
   Ok(rows.rows.iter().filter_map(|row| cell_u64(row.first())).collect())
}

/// Cached members of the guild who share at least one other cached server, with
/// all their servers, the ones with the most first.
async fn mutual_servers(guild: u64) -> Result<Vec<(u64, Vec<u64>)>, String> {
   let rows: Rows = sql(
      "SELECT substr(k, 22) AS u, group_concat(substr(k, 1, 20)) FROM members WHERE substr(k, 22) IN \
       (SELECT substr(k, 22) FROM members WHERE k LIKE ?) GROUP BY u HAVING COUNT(*) > 1 \
       ORDER BY COUNT(*) DESC"
         .to_owned(),
      vec![format!("{guild:020}:%")],
   )
   .await?;
   Ok(rows
      .rows
      .iter()
      .filter_map(|row| {
         let servers = cell_text(row.get(1))?;
         Some((
            cell_u64(row.first())?,
            servers.split(',').filter_map(|server| server.parse().ok()).collect(),
         ))
      })
      .collect())
}

/// Name and icon of every cached server.
async fn cached_servers() -> Result<HashMap<u64, (String, Option<String>)>, String> {
   let rows = sql(
      "SELECT k, COALESCE(json_extract(CAST(v AS TEXT), '$.properties.name'), json_extract(CAST(v \
       AS TEXT), '$.name')), COALESCE(json_extract(CAST(v AS TEXT), '$.properties.icon'), \
       json_extract(CAST(v AS TEXT), '$.icon')) FROM guilds"
         .to_owned(),
      Vec::new(),
   )
   .await?;
   Ok(rows
      .rows
      .iter()
      .filter_map(|row| {
         Some((
            cell_u64(row.first())?,
            (
               cell_text(row.get(1)).unwrap_or_default(),
               non_empty(cell_text(row.get(2))),
            ),
         ))
      })
      .collect())
}

fn relationship_from_json(item: &Value) -> Option<Relationship> {
   Some(Relationship {
      id:      item.get("id")?.unsigned()?,
      kind:    item.get("type")?.unsigned()?,
      ignored: Some(item.get("user_ignored").and_then(|ignored| ignored.boolean()).unwrap_or(false)),
   })
}

/// Each relationship, from the cache, else from Discord. Discord is asked too when the cache does
/// not say who is ignored.
async fn relationships() -> Result<Vec<Relationship>, String> {
   let query = "SELECT COALESCE(json_extract(CAST(v AS TEXT), '$.user_id'), \
                json_extract(CAST(v AS TEXT), '$.id')), json_extract(CAST(v AS TEXT), '$.type'), \
                json_extract(CAST(v AS TEXT), '$.user_ignored') FROM relationships";
   match sql(query.to_owned(), Vec::new()).await {
      Ok(rows) => {
         let cached: Vec<Relationship> = rows
            .rows
            .iter()
            .filter_map(|row| {
               Some(Relationship {
                  id:      cell_u64(row.first())?,
                  kind:    cell_u64(row.get(1))?,
                  ignored: cell_u64(row.get(2)).map(|ignored| ignored != 0),
               })
            })
            .collect();
         if cached.is_empty() || cached.iter().any(|relationship| relationship.ignored.is_some()) {
            return Ok(cached);
         }
         match fetch_json("/users/@me/relationships").await {
            Ok(json) => Ok(json.items().iter().filter_map(relationship_from_json).collect()),
            Err(err) => {
               write(Level::Debug, &format!("ignored users unknown: {err}"));
               Ok(cached)
            },
         }
      },
      Err(err) => {
         write(Level::Debug, &format!("relationship cache: {err}, asking Discord"));
         let json = fetch_json("/users/@me/relationships").await?;
         Ok(json.items().iter().filter_map(relationship_from_json).collect())
      },
   }
}

async fn joined_at(guild: u64) -> Option<u64> {
   let me = current_user()?;
   let rows = sql(
      "SELECT json_extract(CAST(v AS TEXT), '$.joined_at') FROM members WHERE k = ?".to_owned(),
      vec![format!("{guild:020}:{me:020}")],
   )
   .await
   .ok()?;
   parse_iso(&cell_text(rows.rows.first()?.first())?)
}

/// `key` of a server, which the client's cache keeps under `properties`.
fn property(server: &Value, key: &str) -> Option<Value> {
   server
      .get("properties")
      .and_then(|properties| properties.get(key))
      .or_else(|| server.get(key))
}

fn property_text(server: &Value, key: &str) -> Option<String> {
   non_empty(property(server, key)?.text())
}

fn property_number(server: &Value, key: &str) -> Option<u64> {
   property(server, key)?.unsigned()
}

fn server_from_json(json: &Value) -> Option<Server> {
   Some(Server {
      name:        property_text(json, "name")?,
      description: property_text(json, "description"),
      icon:        property_text(json, "icon"),
      banner:      property_text(json, "banner"),
   })
}

fn details_from_json(json: &Value) -> Details {
   Details {
      owner: property_number(json, "owner_id"),
      vanity: property_text(json, "vanity_url_code"),
      locale: property_text(json, "preferred_locale"),
      verification: property_number(json, "verification_level"),
      boosts: property_number(json, "premium_subscription_count").unwrap_or(0),
      tier: property_number(json, "premium_tier").unwrap_or(0),
      ..Details::default()
   }
}

/// The server's row in the client's cache.
async fn cached_server(guild: u64) -> Option<Value> {
   let rows = sql(
      "SELECT CAST(v AS TEXT) FROM guilds WHERE k = ? OR k = ? LIMIT 1".to_owned(),
      vec![format!("{guild:020}"), guild.to_string()],
   )
   .await
   .map_err(|err| write(Level::Warn, &format!("server cache unreadable: {err}")))
   .ok()?;
   Value::parse(&cell_text(rows.rows.first()?.first())?)
}

/// How many of the server's channels and roles the client has cached.
async fn cached_counts(guild: u64) -> (Option<u64>, Option<u64>) {
   let range = [format!("{guild:020}:"), format!("{guild:020};")];
   let rows = sql(
      "SELECT (SELECT COUNT(*) FROM channels WHERE k > ? AND k < ?), (SELECT COUNT(*) FROM roles \
       WHERE k > ? AND k < ?)"
         .to_owned(),
      range.iter().chain(&range).cloned().collect(),
   )
   .await;
   match rows {
      Ok(rows) => {
         let row = rows.rows.first();
         let count =
            |at: usize| cell_u64(row.and_then(|row| row.get(at))).filter(|count| *count > 0);
         (count(0), count(1))
      },
      Err(err) => {
         write(Level::Debug, &format!("cached channels and roles: {err}"));
         (None, None)
      },
   }
}

/// What Discord says of the server now, keeping from `known` what it doesn't
/// answer.
async fn fetch_details(guild: u64, known: Details) -> (Option<Server>, Details) {
   let count = |list: &Value| {
      u64::try_from(list.items().len())
         .ok()
         .filter(|count| *count > 0)
   };
   let (server, mut details) = match fetch_json(&format!("/guilds/{guild}?with_counts=true")).await
   {
      Ok(json) => {
         let fresh = details_from_json(&json);
         (server_from_json(&json), Details {
            owner: fresh.owner.or(known.owner),
            joined: known.joined,
            channels: known.channels,
            roles: json.get("roles").as_ref().and_then(count).or(known.roles),
            ..fresh
         })
      },
      Err(err) => {
         write(Level::Warn, &format!("server details unavailable: {err}"));
         (None, known)
      },
   };
   match fetch_json(&format!("/guilds/{guild}/channels")).await {
      Ok(channels) => details.channels = count(&channels).or(details.channels),
      Err(err) => write(Level::Warn, &format!("channels unavailable: {err}")),
   }
   (server, details)
}

/// The owner's avatar, the one they set for this server first.
async fn load_owner(guild: u64, owner: u64) -> Owner {
   let member = sql(
      "SELECT json_extract(CAST(v AS TEXT), '$.avatar') FROM members WHERE k = ?".to_owned(),
      vec![format!("{guild:020}:{owner:020}")],
   )
   .await
   .ok()
   .and_then(|rows| cell_text(rows.rows.first()?.first()))
   .and_then(|hash| picture_url(&format!("guilds/{guild}/users/{owner}/avatars"), &hash, 512));
   if let Some(avatar) = member {
      return Owner { id: owner, avatar };
   }
   let mut people = cached_users(&[owner]).await.unwrap_or_default();
   let cached = people.contains_key(&owner);
   if !cached {
      // Discord refuses `/users/{id}`.
      let profile = fetch_json(&format!("/users/{owner}/profile?with_mutual_guilds=false")).await;
      let user = profile.ok().and_then(|profile| profile.get("user"));
      if let Some(person) = user.as_ref().and_then(person_from_json) {
         people.insert(owner, person);
      }
   }
   Owner {
      id:     owner,
      avatar: avatar_url(&person_or_id(&people, owner), 512),
   }
}

async fn load_lists(guild: u64) -> Lists {
   let me = current_user();
   let failed = |what: &str, err: &str| write(Level::Warn, &format!("{what} unavailable: {err}"));

   let members = cached_members(guild).await.unwrap_or_else(|err| {
      failed("members", &err);
      HashSet::new()
   });
   let relationships = relationships().await.unwrap_or_else(|err| {
      failed("relationships", &err);
      Vec::new()
   });
   let pick = |wanted: &dyn Fn(&Relationship) -> bool| -> (Vec<u64>, Vec<u64>) {
      relationships
         .iter()
         .filter(|relationship| wanted(relationship))
         .map(|relationship| relationship.id)
         .partition(|id| members.contains(id))
   };
   let mut missing = <[Vec<u64>; TAB_NAMES.len()]>::default();
   let friend_ids;
   let blocked_ids;
   let ignored_ids;
   (friend_ids, missing[FRIENDS]) = pick(&|relationship| relationship.kind == FRIEND);
   (blocked_ids, missing[BLOCKED_USERS]) = pick(&|relationship| relationship.kind == BLOCKED);
   (ignored_ids, missing[IGNORED_USERS]) = pick(&|relationship| relationship.ignored == Some(true));
   let mut mutual_ids = mutual_servers(guild).await.unwrap_or_else(|err| {
      failed("mutual users", &err);
      Vec::new()
   });
   mutual_ids.retain(|(id, _)| Some(*id) != me);
   let servers = cached_servers().await.unwrap_or_else(|err| {
      failed("servers", &err);
      HashMap::new()
   });

   let mut wanted: Vec<u64> =
      friend_ids.iter().chain(&blocked_ids).chain(&ignored_ids).copied().collect();
   wanted.extend(mutual_ids.iter().map(|(id, _)| *id));
   wanted.sort_unstable();
   wanted.dedup();
   let people = cached_users(&wanted).await.unwrap_or_else(|err| {
      failed("users", &err);
      HashMap::new()
   });

   let sorted = |ids: Vec<u64>| {
      let mut list: Vec<Person> = ids
         .into_iter()
         .map(|id| person_or_id(&people, id))
         .collect();
      sort_people(&mut list, |person| person);
      list
   };
   let mut mutual: Vec<Mutual> = mutual_ids
      .into_iter()
      .map(|(id, servers)| {
         Mutual {
            person: person_or_id(&people, id),
            servers,
         }
      })
      .collect();
   sort_people(&mut mutual, |mutual| &mutual.person);

   Lists {
      friends: sorted(friend_ids),
      mutual,
      blocked: sorted(blocked_ids),
      ignored: sorted(ignored_ids),
      missing,
      servers,
   }
}

/// Asks Discord for the members `ids` of `guild`, with how they are if
/// `presences`, and gives the requests' nonces.
fn request_members(guild: u64, ids: &[u64], presences: bool) -> Vec<String> {
   let mut nonces = Vec::new();
   for some in ids.chunks(PEOPLE_ASKED) {
      let ids = some
         .iter()
         .map(|id| format!("\"{id}\""))
         .collect::<Vec<_>>()
         .join(",");
      match call(
         Surface::Presence.name(),
         PresenceOp::RequestMembers.name(),
         &format!(r#"{{"guild":"{guild}","user_ids":[{ids}],"presences":{presences}}}"#),
      ) {
         Ok(answer) => {
            nonces.extend(
               Value::parse(&answer)
                  .and_then(|answer| answer.get("nonce"))
                  .and_then(|nonce| nonce.text()),
            );
         },
         Err(err) => write(Level::Info, &format!("asking for members: {}", err.name())),
      }
   }
   nonces
}

/// Asks Discord how the people drawn are, each once, where the plugin came on
/// too late to be told. The answer is one of [`presence::EVENTS`].
fn ask_presences(page: &mut Page) {
   if presence::complete() {
      return;
   }
   let new = page
      .rows
      .borrow()
      .keys()
      .copied()
      .filter(|user| page.checked.insert(*user))
      .collect::<Vec<_>>();
   for some in new.chunks(PEOPLE_ASKED) {
      // Refused, as while Discord reconnects, so the next drawing asks again.
      if request_members(page.guild, some, true).is_empty() {
         for user in some {
            page.checked.remove(user);
         }
      }
   }
}

/// Asks Discord, once a tab, which of the people the open one misses are
/// members the client doesn't know yet.
fn ask_missing(page: &mut Page) {
   let Some(lists) = &page.lists else {
      return;
   };
   let missing = &lists.missing[page.tab];
   if missing.is_empty() || std::mem::replace(&mut page.asked[page.tab], true) {
      return;
   }
   page
      .nonces
      .extend(request_members(page.guild, missing, false));
}

/// Adds the members a request of [`ask_missing`] found.
fn answered(payload: &Value) {
   let Some(nonce) = payload.get("nonce").and_then(|nonce| nonce.text()) else {
      return;
   };
   PAGE.with_borrow_mut(|page| {
      let Some(page) = page.as_mut().filter(|page| page.nonces.contains(&nonce)) else {
         return;
      };
      let Some(lists) = &mut page.lists else {
         return;
      };
      let mut any = false;
      for member in payload
         .get("members")
         .map(|list| list.items())
         .unwrap_or_default()
      {
         if let Some(person) = member.get("user").as_ref().and_then(person_from_json) {
            any |= lists.found(&person);
         }
      }
      if any {
         draw(page);
      }
   });
}

fn node(component: &Component) -> Result<Node, UiError> {
   Node::create(TAG_STATIC, component)
}

const fn style(row: bool, gap: u32, align: Align) -> BoxStyle {
   BoxStyle {
      row,
      gap,
      align,
      justify: Justify::Start,
      wrap: false,
      fill: false,
      width: None,
      min_width: None,
      max_width: None,
      height: None,
      padding: (0, 0),
      margin: (0, 0),
      background: None,
      border: None,
      border_width: 0,
      radius: 0,
      opacity: 1.0,
      hover: None,
      pressable: false,
   }
}

fn boxed(style: &BoxStyle) -> Result<Node, UiError> {
   Node::create_box(TAG_STATIC, style)
}

/// `inner` in a box that sends `tag` when pressed.
fn pressable(tag: u32, inner: &Node) -> Result<Node, UiError> {
   let press = Node::create_box(tag, &BoxStyle {
      pressable: true,
      ..style(true, 0, Align::Center)
   })?;
   press.insert(inner, None);
   Ok(press)
}

fn look(text: &str, size: u32, weight: u32, color: &str) -> Label {
   Label {
      text: text.to_owned(),
      size,
      weight,
      color: Some(color.to_owned()),
      opacity: 1.0,
      clip: false,
   }
}

fn label(text: &str, size: u32, weight: u32, color: &str) -> Result<Node, UiError> {
   Node::create_label(TAG_STATIC, &look(text, size, weight, color))
}

/// A field's value, which the original leaves at the size of chat text.
fn value(text: &str, color: &str) -> Result<Node, UiError> {
   Node::create_chat_label(TAG_STATIC, &look(text, 16, 400, color))
}

/// A server without an icon: its acronym on a tile.
fn acronym_tile(
   name: &str,
   size: u32,
   radius: u32,
   letters: u32,
   weight: u32,
) -> Result<Node, UiError> {
   let tile = boxed(&BoxStyle {
      justify: Justify::Center,
      width: Some(size),
      min_width: Some(size),
      height: Some(size),
      radius,
      background: Some("background-base-low".to_owned()),
      ..style(true, 0, Align::Center)
   })?;
   tile.insert(
      &label(&acronym(name), letters, weight, "text-default")?,
      None,
   );
   Ok(tile)
}

fn icon_url(guild: u64, server: &Server) -> Option<String> {
   picture_url(&format!("icons/{guild}"), server.icon.as_deref()?, 512)
}

fn banner_url(guild: u64, server: &Server) -> Option<String> {
   picture_url(&format!("banners/{guild}"), server.banner.as_deref()?, 1024)
}

/// Icon, name and description, which the dialog draws in its title's place.
fn build_header(guild: u64, server: &Server) -> Result<Node, UiError> {
   let header = boxed(&BoxStyle {
      fill: true,
      padding: (DIALOG_SIDE + 10, 0),
      margin: (10, 0),
      ..style(true, 10, Align::Center)
   })?;
   if let Some(url) = icon_url(guild, server) {
      let icon = node(&Component::Image(Image {
         url,
         width: ICON_SIZE,
         height: ICON_SIZE,
      }))?;
      header.insert(&pressable(TAG_ICON, &icon)?, None);
   } else {
      header.insert(&acronym_tile(&server.name, ICON_SIZE, 14, 16, 500)?, None);
   }
   let words = boxed(&BoxStyle {
      // Ends short of the dialog's own close button.
      width: Some(540),
      ..style(false, 4, Align::Stretch)
   })?;
   words.insert(&label(&server.name, 16, 600, "text-strong")?, None);
   if let Some(description) = &server.description {
      words.insert(&label(description, 14, 400, "text-default")?, None);
   }
   header.insert(&words, None);
   Ok(header)
}

/// How much taller than its icon the header is. It is drawn over the dialog,
/// which leaves no room for it on its own.
fn header_overflow(server: &Server) -> u32 {
   let lines: usize = server.description.as_deref().map_or(0, |text| {
      text
         .lines()
         .map(|line| line.chars().count().div_ceil(DESCRIPTION_LINE).max(1))
         .sum()
   });
   let lines = u32::try_from(lines.min(20)).unwrap_or(0);
   (24 + lines * 18).saturating_sub(ICON_SIZE)
}

fn build_tabs(page: &Page) -> Result<Node, UiError> {
   let bar = boxed(&BoxStyle {
      fill: true,
      padding: (12, 0),
      margin: (TABS_ABOVE + header_overflow(&page.server), 0),
      ..style(false, 0, Align::Stretch)
   })?;
   let row = boxed(&BoxStyle {
      fill: true,
      justify: Justify::Center,
      ..style(true, 24, Align::Stretch)
   })?;
   for (index, (name, tag)) in TAB_NAMES.iter().zip(TAG_TAB..).enumerate() {
      let open = index == page.tab;
      let color = if open {
         "interactive-text-active"
      } else {
         "interactive-icon-default"
      };
      let tab = Node::create_box(tag, &BoxStyle {
         justify: Justify::Between,
         pressable: !open,
         ..style(false, 12, Align::Stretch)
      })?;
      let words = boxed(&style(false, 0, Align::Center))?;
      words.insert(&label(name, 14, 500, color)?, None);
      if index != INFO
         && page.visited[index]
         && let Some(lists) = &page.lists
      {
         words.insert(
            &label(&format!("({})", lists.len(index)), 14, 500, color)?,
            None,
         );
      }
      tab.insert(&words, None);
      tab.insert(
         &boxed(&BoxStyle {
            height: Some(2),
            background: open.then(|| "text-brand".to_owned()),
            ..style(true, 0, Align::Stretch)
         })?,
         None,
      );
      row.insert(&tab, None);
   }
   bar.insert(&row, None);
   bar.insert(
      &boxed(&BoxStyle {
         height: Some(1),
         background: Some("border-subtle".to_owned()),
         ..style(true, 0, Align::Stretch)
      })?,
      None,
   );
   Ok(bar)
}

fn owner_value(owner: &Owner) -> Result<Node, UiError> {
   let row = boxed(&style(true, 4, Align::Center))?;
   let avatar = Node::create_avatar(TAG_STATIC, &owner.avatar, 20)?;
   row.insert(&pressable(TAG_OWNER, &avatar)?, None);
   row.insert(
      &Node::create_message_text(TAG_STATIC, &format!("<@{}>", owner.id), None, None)?,
      None,
   );
   Ok(row)
}

fn build_info(page: &Page) -> Result<Node, UiError> {
   let details = &page.details;
   let dash = || "-".to_owned();
   let plain = |text: String| value(&text, "text-default");
   let count = |count: Option<u64>| count.map_or_else(|| "?".to_owned(), |count| count.to_string());
   let level = details
      .verification
      .and_then(|level| usize::try_from(level).ok())
      .and_then(|level| {
         ["None", "Low", "Medium", "High", "Highest"]
            .get(level)
            .copied()
      })
      .unwrap_or("?");
   let fields = [
      ("Server Owner", match &page.owner {
         Some(owner) => owner_value(owner)?,
         None => plain("Loading...".to_owned())?,
      }),
      (
         "Created At",
         plain(format_time((page.guild >> 22) + DISCORD_EPOCH_MS))?,
      ),
      (
         "Joined At",
         plain(details.joined.map_or_else(dash, format_time))?,
      ),
      ("Vanity Link", match &details.vanity {
         Some(code) => value(&format!("discord.gg/{code}"), "text-link")?,
         None => plain(dash())?,
      }),
      (
         "Preferred Locale",
         plain(details.locale.clone().unwrap_or_else(dash))?,
      ),
      ("Verification Level", plain(level.to_owned())?),
      (
         "Server Boosts",
         plain(format!("{} (Level {})", details.boosts, details.tier))?,
      ),
      // One less than there are, which is what the original shows.
      (
         "Channels",
         plain(count(
            details
               .channels
               .and_then(|channels| channels.checked_sub(1))
               .filter(|channels| *channels > 0),
         ))?,
      ),
      // Without @everyone.
      (
         "Roles",
         plain(count(details.roles.map(|roles| roles.saturating_sub(1))))?,
      ),
   ];
   let grid = boxed(&BoxStyle {
      fill: true,
      ..style(false, 18, Align::Stretch)
   })?;
   for line in fields.chunks(COLUMNS) {
      let row = boxed(&BoxStyle {
         fill: true,
         ..style(true, 20, Align::Start)
      })?;
      for (name, shown) in line {
         let pair = boxed(&BoxStyle {
            width: Some(COLUMN_WIDTH),
            max_width: Some(COLUMN_WIDTH),
            ..style(false, 8, Align::Start)
         })?;
         pair.insert(&label(name, 16, 600, "text-strong")?, None);
         pair.insert(shown, None);
         row.insert(&pair, None);
      }
      grid.insert(&row, None);
   }
   Ok(grid)
}

fn mutual_icons(mutual: &Mutual, lists: &Lists) -> Result<Node, UiError> {
   let icons = boxed(&style(true, 4, Align::Center))?;
   for guild in mutual.servers.iter().take(MUTUAL_ICONS) {
      let (name, hash) = lists
         .servers
         .get(guild)
         .map_or(("", None), |(name, hash)| (name.as_str(), hash.as_deref()));
      let icon = match hash.and_then(|hash| picture_url(&format!("icons/{guild}"), hash, 32)) {
         Some(url) => Node::create_avatar(TAG_STATIC, &url, 20)?,
         None => acronym_tile(&name.to_uppercase(), 20, 10, 8, 600)?,
      };
      icons.insert(&icon, None);
   }
   if let Some(more) = mutual
      .servers
      .len()
      .checked_sub(MUTUAL_ICONS)
      .filter(|more| *more > 0)
   {
      icons.insert(&label(&format!("+{more}"), 12, 600, "text-muted")?, None);
   }
   Ok(icons)
}

/// Discord's dot for `status` in the middle of the 20 pixels an icon has, its
/// color and how high it is: a phone is higher.
fn status_art(status: Status) -> (&'static str, &'static str, u32) {
   macro_rules! dot {
      ($cut:literal) => {
         concat!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="-5 -5 20 20"><mask id="cut"><rect width="10" height="10" fill="#fff"/>"##,
            $cut,
            r##"</mask><circle cx="5" cy="5" r="5" fill="#fff" mask="url(#cut)"/></svg>"##
         )
      };
   }
   match status {
      Status::Online => (dot!(""), "icon-status-online", 10),
      Status::Mobile => {
         (
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="-5 -3 20 20"><mask id="cut"><rect width="10" height="15" fill="#fff"/><rect x="1.25" y="2.5" width="7.5" height="7.5" fill="#000"/><circle cx="5" cy="12.5" r="1.25" fill="#000"/></mask><rect width="10" height="15" rx="1.875" fill="#fff" mask="url(#cut)"/></svg>"##,
            "icon-status-online",
            15,
         )
      },
      Status::Idle => {
         (
            dot!(r##"<circle cx="2.5" cy="2.5" r="3.75" fill="#000"/>"##),
            "icon-status-idle",
            10,
         )
      },
      Status::Busy => {
         (
            dot!(r##"<rect x="1.25" y="3.75" width="7.5" height="2.5" rx="1.25" fill="#000"/>"##),
            "icon-status-dnd",
            10,
         )
      },
      Status::Offline => {
         (
            dot!(r##"<circle cx="5" cy="5" r="2.5" fill="#000"/>"##),
            "icon-status-offline",
            10,
         )
      },
   }
}

/// The dot in the lower right of an avatar, on a ring in the dialog's color.
fn status_dot(status: Status) -> Result<Node, UiError> {
   const RING: u32 = 3;
   let (art, color, height) = status_art(status);
   let ring = boxed(&BoxStyle {
      justify: Justify::Center,
      width: Some(10 + 2 * RING),
      height: Some(height + 2 * RING),
      radius: if height > 10 { 5 } else { 8 },
      background: Some("background-surface-high".to_owned()),
      ..style(true, 0, Align::Center)
   })?;
   let dot = node(&Component::Icon(Icon::Svg(art.to_owned())))?;
   dot.set_icon_color(Some(color))?;
   dot.set_layer(Some(Layer {
      top:    Some(if height > 10 { 0 } else { -2 }),
      right:  None,
      bottom: None,
      left:   Some(-2),
      floats: false,
   }))?;
   ring.insert(&dot, None);
   ring.set_layer(Some(Layer {
      top:    None,
      right:  Some(-3),
      bottom: Some(-3),
      left:   None,
      floats: false,
   }))?;
   Ok(ring)
}

impl Row {
   /// Draws how `user` is now and what they do.
   fn show(&mut self, user: u64) {
      let now = presence::of(user);
      if let Some(old) = self.dot.take() {
         self.picture.remove(&old);
      }
      // A host that lays nothing over a picture goes without.
      self.dot = status_dot(now.status).ok();
      if let Some(dot) = &self.dot {
         self.picture.insert(dot, None);
      }
      if let Some(old) = self.line.take() {
         self.text.remove(&old);
      }
      if now.emoji.is_none() && now.line.is_empty() {
         return;
      }
      let line = || {
         let line = boxed(&style(true, 4, Align::Center))?;
         if let Some(url) = now.emoji {
            let emoji = node(&Component::Image(Image {
               url,
               width: 14,
               height: 14,
            }))?;
            line.insert(&emoji, None);
         }
         if !now.line.is_empty() {
            let words = Node::create_label(TAG_STATIC, &Label {
               clip: true,
               ..look(&now.line, 12, 400, "text-muted")
            })?;
            line.insert(&words, None);
         }
         Ok::<_, UiError>(line)
      };
      self.line = line().ok();
      if let Some(line) = &self.line {
         self.text.insert(line, None);
      }
   }
}

fn person_row(
   tag: u32,
   person: &Person,
   icons: Option<&Node>,
) -> Result<(Node, Row), UiError> {
   let row = Node::create_box(tag, &BoxStyle {
      fill: true,
      justify: Justify::Between,
      height: Some(48),
      padding: (8, 4),
      margin: (1, 1),
      radius: 8,
      hover: Some(BoxHover {
         background: Some("background-mod-subtle".to_owned()),
         border:     None,
         opacity:    1.0,
      }),
      pressable: true,
      ..style(true, 8, Align::Center)
   })?;
   let who = boxed(&style(true, 12, Align::Center))?;
   let picture = boxed(&style(true, 0, Align::Center))?;
   picture.insert(
      &Node::create_avatar(TAG_STATIC, &avatar_url(person, 64), 32)?,
      None,
   );
   who.insert(&picture, None);
   let names = boxed(&style(true, 6, Align::Center))?;
   names.insert(&label(person.display(), 16, 600, "text-strong")?, None);
   names.insert(&label(&person.username, 14, 400, "text-muted")?, None);
   let text = boxed(&style(false, 0, Align::Start))?;
   text.insert(&names, None);
   who.insert(&text, None);
   row.insert(&who, None);
   if let Some(icons) = icons {
      row.insert(icons, None);
   }
   let mut parts = Row {
      picture,
      dot: None,
      text,
      line: None,
   };
   parts.show(person.id);
   Ok((row, parts))
}

fn build_list(page: &Page, lists: &Lists) -> Result<Node, UiError> {
   let list = boxed(&BoxStyle {
      fill: true,
      ..style(false, 0, Align::Stretch)
   })?;
   let total = lists.len(page.tab);
   for (index, tag) in (0..total.min(page.shown)).zip(TAG_PERSON..) {
      let icons = match lists.mutual.get(index).filter(|_| page.tab == MUTUAL) {
         Some(mutual) => Some(mutual_icons(mutual, lists)?),
         None => None,
      };
      if let Some(person) = lists.person(page.tab, index) {
         let (row, parts) = person_row(tag, person, icons.as_ref())?;
         list.insert(&row, None);
         page.rows.borrow_mut().insert(person.id, parts);
      }
   }
   if total > page.shown {
      let more = Component::Button(Button {
         label:    "Show More".to_owned(),
         icon:     None,
         style:    ButtonStyle::Secondary,
         active:   false,
         disabled: false,
      });
      list.insert(&Node::create(TAG_MORE, &more)?, None);
   }
   Ok(list)
}

fn build_body(page: &Page) -> Result<Node, UiError> {
   let body = boxed(&BoxStyle {
      fill: true,
      ..style(false, 0, Align::Stretch)
   })?;
   body.insert(&build_tabs(page)?, None);
   let content = boxed(&BoxStyle {
      fill: true,
      ..style(false, 0, Align::Stretch)
   })?;
   let banner = banner_url(page.guild, &page.server).filter(|_| page.tab == INFO);
   let scrolls = page.tab != INFO || banner.is_some();
   if let Some(url) = banner {
      let picture = node(&Component::Image(Image {
         url,
         width: BANNER_SIZE.0,
         height: BANNER_SIZE.1,
      }))?;
      let holder = boxed(&BoxStyle {
         fill: true,
         padding: (10, 0),
         ..style(true, 0, Align::Start)
      })?;
      holder.insert(&pressable(TAG_BANNER, &picture)?, None);
      content.insert(&holder, None);
   }
   let inner = boxed(&BoxStyle {
      fill: true,
      padding: (20, 0),
      margin: (31, 20),
      ..style(false, 0, Align::Stretch)
   })?;
   if page.tab == INFO {
      inner.insert(&build_info(page)?, None);
   } else if let Some(lists) = &page.lists {
      inner.insert(&build_list(page, lists)?, None);
   }
   content.insert(&inner, None);
   if scrolls {
      let scroll = node(&Component::Scroll(Scroll {
         max_height: Some(LIST_HEIGHT),
         columns:    1,
      }))?;
      scroll.insert(&content, None);
      body.insert(&scroll, None);
   } else {
      body.insert(&content, None);
   }
   Ok(body)
}

fn draw(page: &mut Page) {
   page.rows.borrow_mut().clear();
   match build_body(page) {
      Ok(body) => {
         if let Some(old) = page.body.take() {
            page.root.remove(&old);
         }
         page.root.insert(&body, None);
         page.body = Some(body);
      },
      Err(err) => {
         write(
            Level::Warn,
            &format!("drawing tab {}: {}", page.tab, err.name()),
         )
      },
   }
   ask_presences(page);
}

/// Shows `server` in the header, which was drawn before its name was known.
fn rename(page: &mut Page, server: Server) {
   match build_header(page.guild, &server) {
      Ok(header) => {
         page.root.remove(&page.header);
         page.root.insert(&header, page.body.as_ref());
         page.header = header;
         page.server = server;
      },
      Err(err) => write(Level::Warn, &format!("drawing the header: {}", err.name())),
   }
}

/// Runs `change` on the window opened as `generation`, unless it is gone.
/// Redraws only when the open tab shows what changed (`info` for the first
/// one), as a redraw scrolls a list back up.
fn update(generation: u64, info: bool, change: impl FnOnce(&mut Page)) {
   PAGE.with_borrow_mut(|page| {
      if let Some(page) = page.as_mut().filter(|page| page.generation == generation) {
         change(page);
         if (page.tab == INFO) == info {
            draw(page);
         }
      }
   });
}

async fn open(guild: u64) -> Result<(), String> {
   let named = |err: UiError| err.name().to_owned();
   let cached = cached_server(guild).await;
   let known = cached.as_ref().and_then(server_from_json);
   let nameless = known.is_none();
   let server = known.unwrap_or_else(|| {
      Server {
         name:        format!("Server {guild}"),
         description: None,
         icon:        None,
         banner:      None,
      }
   });
   let (channels, roles) = cached_counts(guild).await;
   let known = Details {
      joined: joined_at(guild).await,
      channels,
      roles,
      ..cached.as_ref().map(details_from_json).unwrap_or_default()
   };
   let owner = known.owner;

   let root = Node::create(
      TAG_ROOT,
      &Component::Column(Stack {
         gap:   Space::None,
         align: Align::Stretch,
         wrap:  false,
      }),
   )
   .map_err(named)?;
   let header = build_header(guild, &server).map_err(named)?;
   root.insert(&header, None);
   // Empty, so the dialog has no Close button under it.
   let footer = boxed(&style(true, 0, Align::Center)).map_err(named)?;
   let dialog = Dialog {
      title:    String::new(),
      subtitle: None,
      size:     DialogSize::Medium,
   };
   let generation = GENERATION.get() + 1;
   GENERATION.set(generation);
   let mut page = Page {
      _mounted: open_dialog(&dialog, &root, Some(&footer)).map_err(named)?,
      _footer: footer,
      generation,
      guild,
      root,
      header,
      body: None,
      tab: INFO,
      visited: [false; TAB_NAMES.len()],
      asked: [false; TAB_NAMES.len()],
      nonces: Vec::new(),
      checked: HashSet::new(),
      shown: LIST_STEP,
      server,
      details: known.clone(),
      owner: None,
      lists: None,
      rows: RefCell::default(),
   };
   draw(&mut page);
   PAGE.set(Some(page));

   if let Some(owner) = owner {
      let loaded = load_owner(guild, owner).await;
      update(generation, true, |page| page.owner = Some(loaded));
   }
   let lists = load_lists(guild).await;
   update(generation, false, |page| {
      page.lists = Some(lists);
      ask_missing(page);
   });

   let (server, fresh) = fetch_details(guild, known).await;
   let now = fresh.owner;
   update(generation, true, |page| {
      page.details = fresh;
      if let Some(server) = server.filter(|_| nameless) {
         rename(page, server);
      }
   });
   if let Some(now) = now.filter(|now| Some(*now) != owner) {
      let loaded = load_owner(guild, now).await;
      update(generation, true, |page| page.owner = Some(loaded));
   }
   Ok(())
}

fn show_picture(url: &str) {
   if let Err(err) = open_image(url) {
      write(Level::Warn, &format!("opening {url}: {}", err.name()));
      toast("Couldn't open the picture");
   }
}

fn show_profile(user: u64) {
   if let Err(err) = open_url(&format!("discord://-/users/{user}")) {
      write(
         Level::Warn,
         &format!("opening the profile of {user}: {}", err.name()),
      );
      toast("Couldn't open the profile");
   } else {
      // So the dialog doesn't cover the profile.
      PAGE.set(None);
   }
}

fn pressed(tag: u32) {
   enum Outcome {
      Picture(String),
      Profile(u64),
   }

   let outcome = PAGE.with_borrow_mut(|page| {
      let page = page.as_mut()?;
      match tag {
         TAG_ICON => icon_url(page.guild, &page.server).map(Outcome::Picture),
         TAG_BANNER => banner_url(page.guild, &page.server).map(Outcome::Picture),
         TAG_OWNER => {
            page
               .owner
               .as_ref()
               .map(|owner| Outcome::Picture(owner.avatar.clone()))
         },
         TAG_MORE => {
            page.shown = page.shown.saturating_add(LIST_STEP);
            draw(page);
            None
         },
         TAG_PERSON.. => {
            let index = usize::try_from(tag - TAG_PERSON).ok()?;
            let person = page.lists.as_ref()?.person(page.tab, index)?;
            Some(Outcome::Profile(person.id))
         },
         _ => {
            let tab = usize::try_from(tag.checked_sub(TAG_TAB)?).ok()?;
            *page.visited.get_mut(tab)? = true;
            page.tab = tab;
            page.shown = LIST_STEP;
            draw(page);
            ask_missing(page);
            None
         },
      }
   });
   match outcome {
      Some(Outcome::Picture(url)) => show_picture(&url),
      Some(Outcome::Profile(user)) => show_profile(user),
      None => {},
   }
}

/// Listens for the rows and presses of the menu on `target`, `guild` or
/// `guild-header`.
fn listen_menu(target: &str) -> Result<[Listener; 2], String> {
   let only = format!(r#"{{"target":"{target}"}}"#);
   let on = |tag: u32, kind: MenusKind| {
      listen(tag, Surface::Menus.name(), kind.name(), &only).map_err(|err| err.name().to_owned())
   };
   Ok([
      on(TAG_SURFACE_ROWS, MenusKind::Rows)?,
      on(TAG_SURFACE_PRESSED, MenusKind::Pressed)?,
   ])
}

/// The row for builds without the `menus` surface, in both server menus.
fn fixed_row() -> Result<Action, String> {
   let action = add_menu_action(TAG_MENU, MenuTarget::Guild, &MenuAction {
      row:         Choice {
         label:  LABEL.to_owned(),
         icon:   Some(Icon::Mana(ROW_ICON.to_owned())),
         danger: false,
      },
      priority:    0,
      conditional: false,
      children:    Vec::new(),
   })
   .map_err(|err| format!("no menu row on servers: {}", err.name()))?;
   let _ = action.place(MenuSide::With, MenuRow::Privacy.name());
   Ok(action)
}

async fn opened(id: u64) {
   if let Err(err) = open(id).await {
      write(Level::Warn, &format!("opening server info for {id}: {err}"));
      toast(&format!("Server Info failed: {err}"));
   }
}

struct ServerInfo;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [gateway, discord_read, surfaces],
   description: "Allows you to view info about a server",
   version: "1.1.0",
   min_sunbird: "2027.01.02.0130",
   author: "V, Nuckyz, Z1xus",
   settings: Options,
)]
impl Plugin for ServerInfo {
   async fn init() -> Result<(), String> {
      // The fixed row shows in both server menus, so it stands in unless both
      // have the surface.
      match listen_menu("guild").and_then(|menu| Ok([menu, listen_menu("guild-header")?])) {
         Ok(menus) => LISTENERS.set(menus.into_iter().flatten().collect()),
         Err(err) => {
            write(
               Level::Info,
               &format!("server menu surface: {err}; using the fixed row"),
            );
            ACTION.set(Some(fixed_row()?));
         },
      }
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      HOOKS.set(
         presence::EVENTS
            .iter()
            .filter_map(|event| subscribe(0, event, all).ok())
            .collect(),
      );
      match listen(
         TAG_MEMBERS,
         Surface::Presence.name(),
         PresenceKind::MembersChunk.name(),
         "null",
      ) {
         Ok(listener) => LISTENERS.with_borrow_mut(|listeners| listeners.push(listener)),
         Err(err) => {
            write(
               Level::Info,
               &format!("only the members in the cache: {}", err.name()),
            )
         },
      }
      Ok(())
   }

   async fn gateway_event(_tag: u32, payload: &Payload) {
      let changed = presence::read(&payload.json());
      PAGE.with_borrow(|page| {
         let Some(page) = page else {
            return;
         };
         let mut rows = page.rows.borrow_mut();
         for user in changed {
            if let Some(row) = rows.get_mut(&user) {
               row.show(user);
            }
         }
      });
   }

   fn surface_filter(_tag: u32, _area: String, _kind: String, payload: String) -> Option<String> {
      let target = Value::parse(&payload)?.get("target")?.text()?;
      // The right-click menu of the original has no icon.
      let icon = if target == "guild-header" {
         ROW_ICON
      } else {
         ""
      };
      Some(format!(
         r#"[{{"id":"{ROW}","label":"{LABEL}","icon":"{icon}","group":["privacy"]}}]"#
      ))
   }

   async fn surface_event(tag: u32, _area: String, _kind: String, payload: String) {
      let Some(pressed) = Value::parse(&payload) else {
         return;
      };
      if tag == TAG_MEMBERS {
         answered(&pressed);
         return;
      }
      if pressed.get("id").and_then(|id| id.text()).as_deref() != Some(ROW) {
         return;
      }
      let guild = pressed
         .get("context")
         .and_then(|context| context.get("guild_id"))
         .and_then(|id| id.unsigned());
      if let Some(guild) = guild {
         opened(guild).await;
      }
   }

   async fn menu_action(tag: u32, _child: Option<u32>, target: MenuTarget, id: u64) {
      if tag != TAG_MENU || target != MenuTarget::Guild {
         return;
      }
      opened(id).await;
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match (tag, event) {
         (TAG_ROOT, Event::Dismissed) => PAGE.set(None),
         (tag, Event::Press) => pressed(tag),
         _ => {},
      }
   }
}
