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
use sunbird::plugin::{
   discord::{
      RequestError,
      get,
   },
   host::{
      current_user,
      local_offset,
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
      Scroll,
      Select,
      SelectEntry,
      Space,
      Stack,
      Text,
      TextStyle,
      add_menu_action,
      open_page,
      toast,
   },
};

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Sorting {
   #[choice(value = "username", label = "Username")]
   Username,
   #[choice(value = "displayname", label = "Display Name")]
   DisplayName,
   #[choice(value = "none", label = "Don't sort")]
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

const TAG_MENU: u32 = 1;
const TAG_ROOT: u32 = 2;
const TAG_TABS: u32 = 3;
const TAG_TAB_BUTTON: u32 = 10;
const TAG_STATIC: u32 = 0;

const TAB_NAMES: [&str; 5] = [
   "Server Info",
   "Friends",
   "Mutual Members",
   "Blocked Users",
   "Ignored Users",
];
/// Discord's relationship types for a friend and a blocked user.
const FRIEND: u64 = 1;
const BLOCKED: u64 = 2;
const DISCORD_EPOCH_MS: u64 = 1_420_070_400_000;
const USER_CHUNK: usize = 400;
/// The original's `.vc-gp-scroller` height.
const BODY_HEIGHT: u32 = 334;
const AVATAR_SIZE: u32 = 24;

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

struct Data {
   info:    Vec<(&'static str, String)>,
   friends: Vec<Person>,
   mutual:  Vec<(Person, u64)>,
   blocked: Vec<Person>,
   ignored: Vec<Person>,
   notes:   Vec<String>,
}

/// One of the account's relationships.
struct Relationship {
   id:      u64,
   kind:    u64,
   /// None when the source did not say.
   ignored: Option<bool>,
}

enum Tabs {
   Segmented(Node),
   Buttons(Vec<Node>),
}

struct Page {
   _mounted:   Mounted,
   guild:      u64,
   generation: u64,
   _root:      Node,
   frame:      Node,
   tabs:       Tabs,
   body:       Option<Node>,
   tab:        usize,
   data:       Option<Data>,
}

thread_local! {
   static ACTION: RefCell<Option<Action>> = const { RefCell::new(None) };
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

fn format_time(ms: u64) -> String {
   let offset = i64::from(local_offset(ms).unwrap_or(0));
   let seconds = i64::try_from(ms / 1000).unwrap_or(0) + offset;
   let (year, month, day) = civil_from_days(seconds.div_euclid(86_400));
   let rest = seconds.rem_euclid(86_400);
   format!("{year:04}-{month:02}-{day:02} {:02}:{:02}", rest / 3600, rest % 3600 / 60)
}

fn avatar_url(person: &Person) -> String {
   match person.avatar.as_deref().filter(|hash| hash.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')) {
      Some(hash) => format!("https://cdn.discordapp.com/avatars/{}/{hash}.png?size=64", person.id),
      None => format!("https://cdn.discordapp.com/embed/avatars/{}.png", (person.id >> 22) % 6),
   }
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

/// Cached members of the guild who share at least one other cached server, with their count.
async fn mutual_counts(guild: u64) -> Result<Vec<(u64, u64)>, String> {
   let rows: Rows = sql(
      "SELECT substr(k, 22) AS u, COUNT(*) AS c FROM members WHERE substr(k, 22) IN \
       (SELECT substr(k, 22) FROM members WHERE k LIKE ?) GROUP BY u HAVING c > 1"
         .to_owned(),
      vec![format!("{guild:020}:%")],
   )
   .await?;
   Ok(rows
      .rows
      .iter()
      .filter_map(|row| Some((cell_u64(row.first())?, cell_u64(row.get(1))?)))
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

async fn owner_name(owner: u64) -> String {
   let cached = cached_users(&[owner]).await.ok().and_then(|mut people| people.remove(&owner));
   let person = match cached {
      Some(person) => Some(person),
      // Discord refuses `/users/{id}`.
      None => fetch_json(&format!("/users/{owner}/profile?with_mutual_guilds=false"))
         .await
         .ok()
         .and_then(|profile| profile.get("user"))
         .as_ref()
         .and_then(person_from_json),
   };
   match person {
      Some(person) if person.global.is_some() => format!("{} (@{})", person.display(), person.username),
      Some(person) => format!("@{}", person.username),
      None => owner.to_string(),
   }
}

async fn server_fields(guild: u64, notes: &mut Vec<String>) -> Vec<(&'static str, String)> {
   let mut info = Vec::new();
   let json = match fetch_json(&format!("/guilds/{guild}?with_counts=true")).await {
      Ok(json) => Some(json),
      Err(err) => {
         notes.push(format!("Server details unavailable: {err}"));
         None
      },
   };
   let text = |key: &str| {
      json.as_ref()
         .and_then(|json| json.get(key))
         .and_then(|value| value.text())
         .filter(|text| !text.is_empty())
   };
   let number = |key: &str| json.as_ref().and_then(|json| json.get(key)).and_then(|value| value.unsigned());

   if let Some(name) = text("name") {
      info.push(("Name", name));
   }
   if let Some(owner) = json.as_ref().and_then(|json| json.get("owner_id")).and_then(|value| value.unsigned()) {
      info.push(("Server Owner", owner_name(owner).await));
   }
   info.push(("Created At", format_time((guild >> 22) + DISCORD_EPOCH_MS)));
   info.push((
      "Joined At",
      joined_at(guild).await.map_or_else(|| "-".to_owned(), format_time),
   ));
   info.push((
      "Vanity Link",
      text("vanity_url_code").map_or_else(|| "-".to_owned(), |code| format!("discord.gg/{code}")),
   ));
   info.push(("Preferred Locale", text("preferred_locale").unwrap_or_else(|| "-".to_owned())));
   if json.is_some() {
      let level = number("verification_level")
         .and_then(|level| ["None", "Low", "Medium", "High", "Highest"].get(usize::try_from(level).ok()?).copied())
         .unwrap_or("?");
      info.push(("Verification Level", level.to_owned()));
      info.push((
         "Server Boosts",
         format!(
            "{} (Level {})",
            number("premium_subscription_count").unwrap_or(0),
            number("premium_tier").unwrap_or(0)
         ),
      ));
      if let Some(members) = number("approximate_member_count") {
         let online = number("approximate_presence_count").unwrap_or(0);
         info.push(("Members", format!("{members} ({online} online)")));
      }
   }
   match fetch_json(&format!("/guilds/{guild}/channels")).await {
      Ok(channels) => info.push(("Channels", channels.items().len().to_string())),
      Err(_) => info.push(("Channels", "?".to_owned())),
   }
   if let Some(roles) = json.as_ref().and_then(|json| json.get("roles")) {
      // Leaves out @everyone, as Discord's role count does.
      info.push(("Roles", roles.items().len().saturating_sub(1).to_string()));
   }
   info
}

async fn load(guild: u64) -> Data {
   let mut notes = Vec::new();
   let info = server_fields(guild, &mut notes).await;
   let me = current_user();

   let members = match cached_members(guild).await {
      Ok(members) => members,
      Err(err) => {
         notes.push(format!("Member cache unreadable: {err}"));
         HashSet::new()
      },
   };
   let (friend_ids, blocked_ids, ignored_ids) = match relationships().await {
      Ok(list) => {
         let pick = |wanted: &dyn Fn(&Relationship) -> bool| -> Vec<u64> {
            list.iter()
               .filter(|relationship| wanted(relationship) && members.contains(&relationship.id))
               .map(|relationship| relationship.id)
               .collect()
         };
         (
            pick(&|relationship| relationship.kind == FRIEND),
            pick(&|relationship| relationship.kind == BLOCKED),
            pick(&|relationship| relationship.ignored == Some(true)),
         )
      },
      Err(err) => {
         notes.push(format!("Relationships unavailable: {err}"));
         (Vec::new(), Vec::new(), Vec::new())
      },
   };
   let mutual_ids = match mutual_counts(guild).await {
      Ok(list) => list.into_iter().filter(|(id, _)| Some(*id) != me).collect(),
      Err(err) => {
         notes.push(format!("Mutual members unavailable: {err}"));
         Vec::new()
      },
   };

   let mut wanted: Vec<u64> =
      friend_ids.iter().chain(&blocked_ids).chain(&ignored_ids).copied().collect();
   wanted.extend(mutual_ids.iter().map(|(id, _)| *id));
   wanted.sort_unstable();
   wanted.dedup();
   let people = cached_users(&wanted).await.unwrap_or_else(|err| {
      notes.push(format!("User cache unreadable: {err}"));
      HashMap::new()
   });

   let mut friends: Vec<Person> = friend_ids.iter().map(|id| person_or_id(&people, *id)).collect();
   let mut blocked: Vec<Person> = blocked_ids.iter().map(|id| person_or_id(&people, *id)).collect();
   let mut ignored: Vec<Person> = ignored_ids.iter().map(|id| person_or_id(&people, *id)).collect();
   let mut mutual: Vec<(Person, u64)> =
      mutual_ids.iter().map(|(id, count)| (person_or_id(&people, *id), *count)).collect();
   mutual.sort_by(|a, b| b.1.cmp(&a.1));
   sort_people(&mut friends, |person| person);
   sort_people(&mut blocked, |person| person);
   sort_people(&mut ignored, |person| person);
   sort_people(&mut mutual, |(person, _)| person);

   Data {
      info,
      friends,
      mutual,
      blocked,
      ignored,
      notes,
   }
}

fn node(component: &Component) -> Result<Node, String> {
   Node::create(TAG_STATIC, component).map_err(|err| err.name().to_owned())
}

fn text(value: &str, style: TextStyle) -> Result<Node, String> {
   node(&Component::Text(Text {
      value: value.to_owned(),
      style,
      color: None,
   }))
}

fn stack(gap: Space, align: Align) -> Stack {
   Stack {
      gap,
      align,
      wrap: false,
   }
}

fn tab_labels(data: Option<&Data>) -> [String; 5] {
   let count = |n: usize| data.map_or_else(String::new, |_| format!(" ({n})"));
   [
      TAB_NAMES[0].to_owned(),
      format!("{}{}", TAB_NAMES[1], count(data.map_or(0, |data| data.friends.len()))),
      format!("{}{}", TAB_NAMES[2], count(data.map_or(0, |data| data.mutual.len()))),
      format!("{}{}", TAB_NAMES[3], count(data.map_or(0, |data| data.blocked.len()))),
      format!("{}{}", TAB_NAMES[4], count(data.map_or(0, |data| data.ignored.len()))),
   ]
}

fn tab_select(data: Option<&Data>, tab: usize) -> Select {
   Select {
      entries:  tab_labels(data)
         .into_iter()
         .enumerate()
         .map(|(index, label)| SelectEntry {
            value: index.to_string(),
            label,
         })
         .collect(),
      selected: Some(tab.to_string()),
   }
}

fn tab_button(label: String, active: bool) -> Button {
   Button {
      label,
      icon: None,
      style: if active { ButtonStyle::Primary } else { ButtonStyle::Secondary },
      active,
      disabled: false,
   }
}

fn make_tabs(row: &Node) -> Result<Tabs, String> {
   if let Ok(segmented) = Node::create_segmented(TAG_TABS, &tab_select(None, 0)) {
      row.insert(&segmented, None);
      return Ok(Tabs::Segmented(segmented));
   }
   let mut buttons = Vec::new();
   for (index, label) in tab_labels(None).into_iter().enumerate() {
      let tag = TAG_TAB_BUTTON + u32::try_from(index).unwrap_or(0);
      let button = Node::create(tag, &Component::Button(tab_button(label, index == 0)))
         .map_err(|err| err.name().to_owned())?;
      row.insert(&button, None);
      buttons.push(button);
   }
   Ok(Tabs::Buttons(buttons))
}

fn refresh_tabs(page: &Page) {
   let data = page.data.as_ref();
   let result = match &page.tabs {
      Tabs::Segmented(segmented) => segmented.update_segmented(&tab_select(data, page.tab)),
      Tabs::Buttons(buttons) => {
         let labels = tab_labels(data);
         buttons
            .iter()
            .zip(labels)
            .enumerate()
            .try_for_each(|(index, (button, label))| {
               button.update(&Component::Button(tab_button(label, index == page.tab)))
            })
      },
   };
   if let Err(err) = result {
      write(Level::Warn, &format!("updating tabs: {}", err.name()));
   }
}

fn person_row(person: &Person, extra: Option<String>) -> Result<Node, String> {
   let row = node(&Component::Row(stack(Space::Sm, Align::Center)))?;
   if let Ok(avatar) = node(&Component::Image(Image {
      url:    avatar_url(person),
      width:  AVATAR_SIZE,
      height: AVATAR_SIZE,
   })) {
      row.insert(&avatar, None);
   }
   row.insert(&text(person.display(), TextStyle::Body)?, None);
   if person.global.is_some() {
      row.insert(&text(&format!("@{}", person.username), TextStyle::Muted)?, None);
   }
   if let Some(extra) = extra {
      row.insert(&text(&extra, TextStyle::Muted)?, None);
   }
   Ok(row)
}

fn people_list<'a>(
   body: &Node,
   people: impl ExactSizeIterator<Item = (&'a Person, Option<String>)>,
   empty: &str,
) -> Result<(), String> {
   if people.len() == 0 {
      body.insert(&text(empty, TextStyle::Muted)?, None);
      return Ok(());
   }
   let scroll = node(&Component::Scroll(Scroll {
      max_height: None,
      columns:    1,
   }))?;
   let list = node(&Component::Column(stack(Space::Sm, Align::Stretch)))?;
   for (person, extra) in people {
      list.insert(&person_row(person, extra)?, None);
   }
   scroll.insert(&list, None);
   body.insert(&scroll, None);
   Ok(())
}

fn build_body(data: Option<&Data>, tab: usize) -> Result<Node, String> {
   let body = node(&Component::Column(stack(Space::Md, Align::Stretch)))?;
   let Some(data) = data else {
      body.insert(&text("Loading...", TextStyle::Muted)?, None);
      return Ok(body);
   };
   match tab {
      0 => {
         for (name, value) in &data.info {
            let pair = node(&Component::Column(stack(Space::Xs, Align::Start)))?;
            pair.insert(&text(name, TextStyle::Label)?, None);
            pair.insert(&text(value, TextStyle::Body)?, None);
            body.insert(&pair, None);
         }
         for note in &data.notes {
            body.insert(&text(note, TextStyle::Muted)?, None);
         }
      },
      1 => people_list(
         &body,
         data.friends.iter().map(|person| (person, None)),
         "No friends in this server's cached members.",
      )?,
      2 => people_list(
         &body,
         data.mutual.iter().map(|(person, count)| (person, Some(format!("{count} servers")))),
         "No cached members share another server with you.",
      )?,
      3 => people_list(
         &body,
         data.blocked.iter().map(|person| (person, None)),
         "No blocked users in this server's cached members.",
      )?,
      _ => people_list(
         &body,
         data.ignored.iter().map(|person| (person, None)),
         "No ignored users in this server's cached members.",
      )?,
   }
   Ok(body)
}

fn show_tab(page: &mut Page, tab: usize) {
   page.tab = tab;
   refresh_tabs(page);
   match build_body(page.data.as_ref(), tab) {
      Ok(body) => {
         if let Some(old) = page.body.take() {
            page.frame.remove(&old);
         }
         page.frame.insert(&body, None);
         page.body = Some(body);
      },
      Err(err) => write(Level::Warn, &format!("drawing tab {tab}: {err}")),
   }
}

fn guild_name_from_cache(rows: &Rows) -> Option<(String, Option<String>)> {
   let row = rows.rows.first()?;
   Some((non_empty(cell_text(row.first()))?, non_empty(cell_text(row.get(1)))))
}

async fn open(guild: u64) -> Result<(), String> {
   let cached = sql(
      "SELECT json_extract(CAST(v AS TEXT), '$.properties.name'), json_extract(CAST(v AS TEXT), \
       '$.properties.icon') FROM guilds WHERE k = ? OR k = ?"
         .to_owned(),
      vec![format!("{guild:020}"), guild.to_string()],
   )
   .await
   .ok()
   .as_ref()
   .and_then(guild_name_from_cache);

   let root = Node::create(TAG_ROOT, &Component::Column(stack(Space::Md, Align::Stretch)))
      .map_err(|err| err.name().to_owned())?;
   let header = node(&Component::Row(stack(Space::Md, Align::Center)))?;
   if let Some(hash) = cached.as_ref().and_then(|(_, icon)| icon.as_deref())
      && hash.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
      && let Ok(icon) = node(&Component::Image(Image {
         url:    format!("https://cdn.discordapp.com/icons/{guild}/{hash}.png?size=128"),
         width:  48,
         height: 48,
      }))
   {
      header.insert(&icon, None);
   }
   let name = cached.as_ref().map_or_else(|| format!("Server {guild}"), |(name, _)| name.clone());
   header.insert(&text(&name, TextStyle::Heading)?, None);
   root.insert(&header, None);

   let tab_row = node(&Component::Row(Stack {
      wrap: true,
      ..stack(Space::Sm, Align::Center)
   }))?;
   let tabs = make_tabs(&tab_row)?;
   root.insert(&tab_row, None);

   // A zero-wide picture as tall as the scroll keeps every tab the same height, like the
   // original's fixed-height body, so the page doesn't resize and move between tabs.
   let body_row = node(&Component::Row(stack(Space::None, Align::Start)))?;
   body_row.insert(
      &node(&Component::Image(Image {
         url:    "https://cdn.discordapp.com/embed/avatars/0.png".to_owned(),
         width:  0,
         height: BODY_HEIGHT,
      }))?,
      None,
   );
   let frame = node(&Component::Scroll(Scroll {
      max_height: Some(BODY_HEIGHT),
      columns:    1,
   }))?;
   body_row.insert(&frame, None);
   root.insert(&body_row, None);

   let mounted = open_page("Server Info", &root).map_err(|err| err.name().to_owned())?;
   let generation = GENERATION.get() + 1;
   GENERATION.set(generation);
   PAGE.set(Some(Page {
      _mounted: mounted,
      guild,
      generation,
      _root: root,
      frame,
      tabs,
      body: None,
      tab: 0,
      data: None,
   }));
   PAGE.with_borrow_mut(|page| {
      if let Some(page) = page {
         show_tab(page, 0);
      }
   });

   let data = load(guild).await;
   PAGE.with_borrow_mut(|page| {
      if let Some(page) = page.as_mut().filter(|page| page.generation == generation && page.guild == guild) {
         page.data = Some(data);
         let tab = page.tab;
         show_tab(page, tab);
      }
   });
   Ok(())
}

struct ServerInfo;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [gateway, discord_read],
   description: "Adds Server Info to the server menu: details, friends, mutual members, blocked and ignored users in the server",
   version: "1.0.3",
   author: "Cindercord",
   settings: Options,
)]
impl Plugin for ServerInfo {
   async fn init() -> Result<(), String> {
      let row = MenuAction {
         row:         Choice {
            label:  "Server Info".to_owned(),
            icon:   None,
            danger: false,
         },
         priority:    0,
         conditional: false,
         children:    Vec::new(),
      };
      let action = add_menu_action(TAG_MENU, MenuTarget::Guild, &row)
         .map_err(|err| format!("no menu row on servers: {}", err.name()))?;
      ACTION.set(Some(action));
      Ok(())
   }

   async fn menu_action(tag: u32, _child: Option<u32>, target: MenuTarget, id: u64) {
      if tag != TAG_MENU || target != MenuTarget::Guild {
         return;
      }
      if let Err(err) = open(id).await {
         write(Level::Warn, &format!("opening server info for {id}: {err}"));
         toast(&format!("Server Info failed: {err}"));
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      let tab = match (tag, event) {
         (TAG_ROOT, Event::Dismissed) => {
            PAGE.set(None);
            return;
         },
         (TAG_TABS, Event::Input(value)) => value.parse::<usize>().ok(),
         (tag, Event::Press) if (TAG_TAB_BUTTON..TAG_TAB_BUTTON + 5).contains(&tag) => {
            usize::try_from(tag - TAG_TAB_BUTTON).ok()
         },
         _ => None,
      };
      let Some(tab) = tab.filter(|tab| *tab < TAB_NAMES.len()) else {
         return;
      };
      PAGE.with_borrow_mut(|page| {
         if let Some(page) = page {
            show_tab(page, tab);
         }
      });
   }
}
