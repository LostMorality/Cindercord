//! The avatars of who reacted, drawn after the count in each reaction.
//!
//! The host says which reactions Discord draws. Each is looked up once, the
//! newest asked for first and a quarter of a second apart, and then follows
//! the reactions that come and go.

use std::{
   cell::{
      Cell as Flag,
      RefCell,
   },
   collections::{
      HashMap,
      VecDeque,
   },
};

use sunbird::plugin::{
   discord::get,
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      current_user,
      defer,
      sleep,
   },
   json::{
      Kind,
      Value,
   },
   log::{
      Level,
      write,
   },
   plugins,
   stores::{
      Cell,
      find_message,
      sql,
   },
   surfaces::{
      Listener,
      call,
      listen,
   },
};
use sunbird_sdk::{
   Event,
   PluginStoreKind,
   PluginStoreOp,
   ReactionsKind,
   ReactionsOp,
   Surface,
};

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "clickableAvatars",
      title = "Clickable Avatars",
      description = "While this is enabled, clicking a reacting user's avatar will open their \
                     profile instead of adding the reaction",
      default = true
   )]
   clickable:      bool,
   #[setting(
      key = "marks:reactionLimit",
      title = "",
      description = "1,2,3,4,5,6,7,8,9,10"
   )]
   _limit_marks:   (),
   #[setting(
      key = "reactionLimit",
      title = "Reaction Limit",
      description = "Only show for messages with at most this many reactions",
      default = 8.0,
      min = 1.0,
      max = 10.0,
      step = 1.0
   )]
   reaction_limit: f64,
   #[setting(
      key = "reactorLimit",
      title = "Reactor Limit",
      description = "Only show for reactions with at most this many users who reacted (0 to \
                     always show)",
      default = 0.0
   )]
   reactor_limit:  f64,
   #[setting(
      key = "disableReadOnlyChannels",
      title = "Disable Read Only Channels",
      description = "Disable showing for messages sent in channels that you cannot send messages, \
                     such as announcement channels",
      default = false
   )]
   skip_read_only: bool,
}

/// Messages kept, past which all are looked up again.
const MOST: usize = 1024;
/// Between two lookups, in milliseconds.
const PAUSE: u32 = 250;
const NO_BLOCKED: &str = "no-blocked-messages";
const EVENTS: [&str; 5] = [
   "MESSAGE_REACTION_ADD",
   "MESSAGE_REACTION_ADD_MANY",
   "MESSAGE_REACTION_REMOVE",
   "MESSAGE_REACTION_REMOVE_ALL",
   "MESSAGE_REACTION_REMOVE_EMOJI",
];

const DRAWN: u32 = 0;
const NEXT: u32 = 1;
const PEOPLE: u32 = 2;
const PLUGINS: u32 = 3;

/// An emoji as reactions name it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Emoji {
   id:   Option<u64>,
   name: String,
}

impl Emoji {
   fn read(json: &Value) -> Option<Self> {
      let name = json.get("name").and_then(|name| name.text());
      let id = json.get("id").and_then(|id| number(&id));
      (id.is_some() || name.is_some()).then(|| {
         Self {
            id,
            name: name.unwrap_or_default(),
         }
      })
   }

   /// Whether both are one emoji: a custom one may have been renamed.
   fn is(&self, other: &Self) -> bool {
      match (self.id, other.id) {
         (None, None) => self.name == other.name,
         (one, other) => one == other,
      }
   }

   /// Whether the reaction the host calls `key` is this emoji's.
   fn drawn_as(&self, key: &str) -> bool {
      let (key, _) = parted(key);
      self.id.map_or_else(
         || {
            let name = plain(&self.name);
            let key = plain(key);
            key == name || key.ends_with(&format!(":{name}"))
         },
         |id| {
            let id = id.to_string();
            key == id
               || key
                  .split(|letter: char| !letter.is_ascii_digit())
                  .any(|part| part == id)
         },
      )
   }

   /// As Discord's API takes it.
   fn path(&self) -> String {
      let named = self
         .id
         .map_or_else(|| self.name.clone(), |id| format!("{}:{id}", self.name));
      url_encode(&named)
   }
}

struct Reaction {
   key:   String,
   emoji: Emoji,
   /// Whether it was looked up, or is about to be.
   asked: bool,
   users: Vec<u64>,
   /// What was taken back since the lookup under way began, whose answer may
   /// still have it. None without one.
   taken: Option<Taken>,
}

#[derive(Default)]
struct Taken {
   all:   bool,
   users: Vec<u64>,
}

struct Shown {
   channel:   u64,
   guild:     Option<u64>,
   /// How many reactions the message has, drawn or not.
   count:     usize,
   read_only: bool,
   reactions: Vec<Reaction>,
}

/// Who the client hides messages of.
#[derive(Default)]
struct Hidden {
   on:      bool,
   blocked: Vec<u64>,
   ignored: Vec<u64>,
}

struct Job {
   message: u64,
   key:     String,
   /// Normal, then super ones.
   kinds:   Vec<u8>,
}

#[derive(Default)]
struct State {
   /// The reactions drawn, and the plugins switched on and off.
   listeners: Vec<Listener>,
   hooks:     Vec<Subscription>,
   shown:     HashMap<u64, Shown>,
   jobs:      VecDeque<Job>,
   /// The avatar of each user, as each server shows them.
   avatars:   HashMap<(Option<u64>, u64), String>,
   hidden:    Hidden,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
   /// Whether a lookup is under way or waiting for its turn.
   static BUSY: Flag<bool> = const { Flag::new(false) };
}

fn url_encode(value: &str) -> String {
   let mut out = String::with_capacity(value.len());
   for byte in value.as_bytes() {
      match *byte {
         b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b':' => {
            out.push(*byte as char);
         },
         _ => out.push_str(&format!("%{byte:02X}")),
      }
   }
   out
}

fn quoted(text: &str) -> String {
   let mut out = String::from('"');
   for letter in text.chars() {
      match letter {
         '"' | '\\' => {
            out.push('\\');
            out.push(letter);
         },
         letter if u32::from(letter) < 0x20 => {
            out.push_str(&format!("\\u{:04x}", u32::from(letter)));
         },
         letter => out.push(letter),
      }
   }
   out.push('"');
   out
}

/// An id or a set of flags, which Discord writes as text or a number.
fn number(value: &Value) -> Option<u64> {
   value.unsigned().or_else(|| value.text()?.parse().ok())
}

fn field(json: &Value, key: &str) -> Option<u64> {
   json.get(key).and_then(|value| number(&value))
}

fn filled(json: &Value, key: &str) -> Option<String> {
   json
      .get(key)
      .and_then(|value| value.text())
      .filter(|text| !text.is_empty())
}

fn items(json: &Value, key: &str) -> Vec<Value> {
   json.get(key).map(|list| list.items()).unwrap_or_default()
}

fn parsed(cell: Option<&Cell>) -> Option<Value> {
   match cell? {
      Cell::Text(text) => Value::parse(text),
      Cell::Blob(bytes) => Value::parse(std::str::from_utf8(bytes).ok()?),
      _ => None,
   }
}

/// What the cache holds under `key`.
async fn cached(table: &str, key: String) -> Option<Value> {
   let rows = sql(
      format!("SELECT CAST(v AS TEXT) FROM {table} WHERE k = ? LIMIT 1"),
      vec![key],
   )
   .await
   .ok()?;
   parsed(rows.rows.first()?.first())
}

/// Permissions of `roles` in a channel with these overwrites, as Discord
/// resolves them.
fn permissions(
   guild: u64,
   user: u64,
   mine: &[u64],
   roles: &[(u64, u64)],
   overwrites: &[(u64, u64, u64)],
) -> u64 {
   const ADMINISTRATOR: u64 = 1 << 3;
   let mut bits = roles
      .iter()
      .filter(|(id, _)| *id == guild || mine.contains(id))
      .fold(0, |bits, (_, own)| bits | own);
   if bits & ADMINISTRATOR != 0 {
      return u64::MAX;
   }
   let mut apply = |wanted: &dyn Fn(u64) -> bool| {
      let (mut allow, mut deny) = (0, 0);
      for (_, allows, denies) in overwrites.iter().filter(|(id, ..)| wanted(*id)) {
         allow |= allows;
         deny |= denies;
      }
      bits = bits & !deny | allow;
   };
   apply(&|id| id == guild);
   apply(&|id| id != guild && mine.contains(&id));
   apply(&|id| id == user);
   bits
}

/// Whether you cannot write in `channel`, as far as the cache knows.
async fn read_only(guild: u64, channel: u64) -> bool {
   const SEND_MESSAGES: u64 = 1 << 11;
   const THREADS: [u64; 3] = [10, 11, 12];
   let Some(user) = current_user() else {
      return false;
   };
   let Some(server) = cached("guilds", format!("{guild:020}")).await else {
      return false;
   };
   let owner = server
      .get("properties")
      .and_then(|properties| field(&properties, "owner_id"))
      .or_else(|| field(&server, "owner_id"));
   if owner == Some(user) {
      return false;
   }
   let Some(member) = cached("members", format!("{guild:020}:{user:020}")).await else {
      return false;
   };
   let Some(mut row) = cached("channels", format!("{guild:020}:{channel:020}")).await else {
      return false;
   };
   let mut place = channel;
   if field(&row, "type").is_some_and(|kind| THREADS.contains(&kind))
      && let Some(parent) = field(&row, "parent_id")
      && let Some(above) = cached("channels", format!("{guild:020}:{parent:020}")).await
   {
      (row, place) = (above, parent);
   }
   let mut list = row.get("permission_overwrites");
   if list.is_none() {
      list = cached("channel_overwrites", format!("{guild:020}:{place:020}"))
         .await
         .map(|row| row.get("permission_overwrites").unwrap_or(row));
   }
   let overwrites = list
      .filter(|list| list.kind() == Kind::Array)
      .map(|list| list.items())
      .unwrap_or_default()
      .iter()
      .filter_map(|one| {
         Some((
            field(one, "id")?,
            field(one, "allow").unwrap_or(0),
            field(one, "deny").unwrap_or(0),
         ))
      })
      .collect::<Vec<_>>();
   let roles = items(&server, "roles")
      .iter()
      .filter_map(|role| Some((field(role, "id")?, field(role, "permissions").unwrap_or(0))))
      .collect::<Vec<_>>();
   if roles.is_empty() {
      return false;
   }
   let mine = items(&member, "roles")
      .iter()
      .filter_map(number)
      .collect::<Vec<_>>();
   permissions(guild, user, &mine, &roles, &overwrites) & SEND_MESSAGES == 0
}

fn picture(folder: &str, hash: &str) -> String {
   format!("https://cdn.discordapp.com/{folder}/{hash}.webp?size=64")
}

/// The avatar of `user`, in `guild` when its `member` has one of its own.
fn avatar(guild: Option<u64>, user: &Value, member: Option<&Value>) -> Option<(u64, String)> {
   let id = field(user, "id")?;
   let own = guild
      .zip(member.and_then(|member| filled(member, "avatar")))
      .map(|(guild, hash)| picture(&format!("guilds/{guild}/users/{id}/avatars"), &hash));
   let avatar = own
      .or_else(|| filled(user, "avatar").map(|hash| picture(&format!("avatars/{id}"), &hash)))
      .unwrap_or_else(|| {
         format!(
            "https://cdn.discordapp.com/embed/avatars/{}.png",
            (id >> 22) % 6
         )
      });
   Some((id, avatar))
}

/// Finds the avatars of `users` the client has cached, as `guild` shows them.
/// `fresh` holds the users Discord just sent.
async fn learn(guild: Option<u64>, users: &[u64], fresh: &[Value]) {
   let unknown = STATE.with_borrow(|state| {
      users
         .iter()
         .copied()
         .filter(|user| !state.avatars.contains_key(&(guild, *user)))
         .collect::<Vec<_>>()
   });
   if unknown.is_empty() {
      return;
   }
   let server = guild.unwrap_or(0);
   let mut found = Vec::new();
   for part in unknown.chunks(100) {
      // The members are looked up apart from the users, as either may be
      // missing.
      let marks = vec!["?"; part.len()].join(",");
      let members = sql(
         format!("SELECT CAST(v AS TEXT) FROM members WHERE k IN ({marks})"),
         part
            .iter()
            .map(|user| format!("{server:020}:{user:020}"))
            .collect(),
      );
      let cached = sql(
         format!("SELECT CAST(v AS TEXT) FROM users WHERE k IN ({marks})"),
         part.iter().map(|user| format!("{user:020}")).collect(),
      );
      let read = |rows: Result<sunbird::plugin::stores::Rows, String>| {
         rows
            .map(|rows| {
               rows
                  .rows
                  .iter()
                  .filter_map(|row| parsed(row.first()))
                  .collect::<Vec<_>>()
            })
            .unwrap_or_default()
      };
      let members = read(members.await);
      let cached = read(cached.await);
      for wanted in part {
         let is = |json: &&Value| field(json, "id") == Some(*wanted);
         let member = members.iter().find(|member| {
            field(member, "user_id")
               .or_else(|| field(&member.get("user")?, "id"))
               .is_some_and(|id| id == *wanted)
         });
         if let Some(user) = fresh.iter().find(is).or_else(|| cached.iter().find(is)) {
            found.extend(avatar(guild, user, member));
         }
      }
   }
   STATE.with_borrow_mut(|state| {
      if state.avatars.len() > 8 * MOST {
         state.avatars.clear();
      }
      for (user, avatar) in found {
         state.avatars.insert((guild, user), avatar);
      }
   });
}

/// Sends the host who to draw in the reactions of `message`.
fn show(message: u64) {
   let options = Options::load();
   let args = STATE.with_borrow(|state| {
      let shown = state.shown.get(&message)?;
      let off =
         options.skip_read_only && shown.read_only || shown.count as f64 > options.reaction_limit;
      let reactions = shown
         .reactions
         .iter()
         .map(|reaction| {
            let users = if off {
               Vec::new()
            } else {
               seen(&reaction.users, &state.hidden)
            };
            let over = options.reactor_limit > 0.0 && users.len() as f64 > options.reactor_limit;
            let users = users
               .iter()
               .filter(|_| !over)
               .map(|user| {
                  let avatar = state
                     .avatars
                     .get(&(shown.guild, *user))
                     .cloned()
                     .unwrap_or_else(|| {
                        format!(
                           "https://cdn.discordapp.com/embed/avatars/{}.png",
                           (user >> 22) % 6
                        )
                     });
                  format!("{{\"id\":\"{user}\",\"avatar\":{}}}", quoted(&avatar))
               })
               .collect::<Vec<_>>()
               .join(",");
            format!("{{\"key\":{},\"users\":[{users}]}}", quoted(&reaction.key))
         })
         .collect::<Vec<_>>()
         .join(",");
      Some(format!(
         "{{\"message\":\"{message}\",\"clickable\":{},\"reactions\":[{reactions}]}}",
         options.clickable
      ))
   });
   if let Some(args) = args {
      send(ReactionsOp::Set, &args);
   }
}

/// `users` without those whose messages the client hides.
fn seen(users: &[u64], hidden: &Hidden) -> Vec<u64> {
   users
      .iter()
      .copied()
      .filter(|user| {
         !(hidden.on && (hidden.blocked.contains(user) || hidden.ignored.contains(user)))
      })
      .collect()
}

fn send(op: ReactionsOp, args: &str) {
   if let Err(err) = call(Surface::Reactions.name(), op.name(), args) {
      write(
         Level::Warn,
         &format!("{} reactions: {}", op.name(), err.name()),
      );
   }
}

/// Forgets every reaction, and has the host ask for those on screen again.
fn restart() {
   STATE.with_borrow_mut(|state| {
      state.shown.clear();
      state.jobs.clear();
      state.avatars.clear();
   });
   send(ReactionsOp::Forget, "{}");
}

/// Reads who is blocked and ignored, when the No Blocked Messages plugin
/// hides them.
async fn learn_hidden() {
   let store = |op: PluginStoreOp, args: &str| {
      call(Surface::PluginStore.name(), op.name(), args)
         .ok()
         .and_then(|answer| Value::parse(&answer))
   };
   let on = plugins::all()
      .iter()
      .any(|plugin| plugin.name == NO_BLOCKED && plugin.enabled);
   let mut hidden = Hidden {
      on,
      ..Hidden::default()
   };
   if on {
      let ignored = store(
         PluginStoreOp::GetSettings,
         &format!("{{\"plugin\":\"{NO_BLOCKED}\"}}"),
      )
      .and_then(|settings| settings.get("applyToIgnored")?.boolean())
      .unwrap_or(true);
      let rows = sql(
         "SELECT CAST(v AS TEXT) FROM relationships".to_owned(),
         Vec::new(),
      )
      .await;
      for person in rows
         .iter()
         .flat_map(|rows| &rows.rows)
         .filter_map(|row| parsed(row.first()))
      {
         let user = field(&person, "id")
            .or_else(|| field(&person, "user_id"))
            .or_else(|| field(&person.get("user")?, "id"));
         let Some(user) = user else {
            continue;
         };
         if field(&person, "type") == Some(2) {
            hidden.blocked.push(user);
         }
         if ignored && person.get("user_ignored").and_then(|on| on.boolean()) == Some(true) {
            hidden.ignored.push(user);
         }
      }
   }
   STATE.with_borrow_mut(|state| state.hidden = hidden);
}

/// The emoji in a reaction's `key`, and the letter after it that says which
/// kind it is: `n` for a normal one.
fn parted(key: &str) -> (&str, Option<&str>) {
   match key.rsplit_once('-') {
      Some((emoji, kind))
         if !emoji.is_empty()
            && !kind.is_empty()
            && kind.bytes().all(|letter| letter.is_ascii_lowercase()) =>
      {
         (emoji, Some(kind))
      },
      _ => (key, None),
   }
}

/// `emoji` without the mark that asks for its coloured look, which Discord
/// writes in one place and leaves out in another.
fn plain(emoji: &str) -> String {
   emoji.replace('\u{FE0F}', "")
}

/// The reaction of `message` drawn as `key`, how many it has, and which
/// kinds of it there are.
fn find(message: &Value, key: &str) -> Option<(Emoji, usize, Vec<u8>)> {
   let list = items(message, "reactions");
   let (emoji, reaction) = list.iter().find_map(|reaction| {
      let emoji = Emoji::read(&reaction.get("emoji")?)?;
      emoji.drawn_as(key).then_some((emoji, reaction))
   })?;
   let count = |kind: &str| {
      reaction
         .get("count_details")
         .and_then(|details| field(&details, kind))
         .unwrap_or(0)
   };
   match parted(key).1 {
      Some("n") => return Some((emoji, list.len(), vec![0])),
      Some(_) => return Some((emoji, list.len(), vec![1])),
      None => {},
   }
   let supers = count("burst").max(field(reaction, "burst_count").unwrap_or(0));
   let mut kinds = Vec::new();
   if supers == 0 || count("normal") > 0 {
      kinds.push(0);
   }
   if supers > 0 {
      kinds.push(1);
   }
   Some((emoji, list.len(), kinds))
}

/// Looks up who reacted, for a reaction Discord draws the first time.
async fn drawn(message: u64, key: String) {
   let Some(found) = find_message(message).await else {
      return;
   };
   let (Some(channel), Some((emoji, count, kinds))) = (found.channel(), find(&found.json(), &key))
   else {
      write(Level::Debug, &format!("no reaction {key} on {message}"));
      return;
   };
   let known = STATE.with_borrow(|state| state.shown.contains_key(&message));
   if !known {
      let guild = match found.guild() {
         Some(guild) => Some(guild),
         None => server_of(channel).await,
      };
      let read_only = match guild {
         Some(guild) => read_only(guild, channel).await,
         None => false,
      };
      if STATE.with_borrow(|state| state.shown.len() >= MOST) {
         // The host then asks for this one again, with the rest on screen.
         restart();
         return;
      }
      STATE.with_borrow_mut(|state| {
         state.shown.entry(message).or_insert(Shown {
            channel,
            guild,
            count,
            read_only,
            reactions: Vec::new(),
         });
      });
   }
   STATE.with_borrow_mut(|state| {
      let Some(shown) = state.shown.get_mut(&message) else {
         return;
      };
      shown.count = count;
      if !shown.reactions.iter().any(|one| one.key == key) {
         shown.reactions.push(Reaction {
            key: key.clone(),
            emoji,
            asked: false,
            users: Vec::new(),
            taken: None,
         });
      }
   });
   ask(message, &key, kinds);
   show(message);
}

/// The server `channel` is in, which a message may leave out.
async fn server_of(channel: u64) -> Option<u64> {
   let rows = sql(
      "SELECT k FROM channels WHERE k LIKE ? LIMIT 1".to_owned(),
      vec![format!("%:{channel:020}")],
   )
   .await
   .ok()?;
   let key = match rows.rows.first()?.first()? {
      Cell::Text(key) => key.clone(),
      Cell::Blob(bytes) => String::from_utf8(bytes.clone()).ok()?,
      _ => return None,
   };
   key.split(':')
      .next()?
      .parse()
      .ok()
      .filter(|guild| *guild != 0)
}

/// Queues the lookup of one reaction ahead of the others, unless the options
/// leave its message out.
fn ask(message: u64, key: &str, kinds: Vec<u8>) {
   let options = Options::load();
   let queued = STATE.with_borrow_mut(|state| {
      let Some(shown) = state.shown.get_mut(&message) else {
         return false;
      };
      if options.skip_read_only && shown.read_only || shown.count as f64 > options.reaction_limit {
         return false;
      }
      let Some(reaction) = shown.reactions.iter_mut().find(|one| one.key == key) else {
         return false;
      };
      if std::mem::replace(&mut reaction.asked, true) {
         return false;
      }
      state.jobs.push_front(Job {
         message,
         key: key.to_owned(),
         kinds,
      });
      true
   });
   if queued && !BUSY.replace(true) {
      defer(NEXT, 0);
   }
}

/// Runs the next lookup and leaves the one after for later.
async fn next() {
   let Some(job) = STATE.with_borrow_mut(|state| state.jobs.pop_front()) else {
      BUSY.set(false);
      return;
   };
   let (message, key) = (job.message, job.key.clone());
   let wait = look_up(job).await;
   STATE.with_borrow_mut(|state| {
      if let Some(shown) = state.shown.get_mut(&message)
         && let Some(reaction) = shown.reactions.iter_mut().find(|one| one.key == key)
      {
         reaction.taken = None;
      }
   });
   sleep(wait).await;
   defer(NEXT, 0);
}

/// Looks up one reaction, and says how long to wait before the next.
async fn look_up(job: Job) -> u32 {
   let place = STATE.with_borrow_mut(|state| {
      let shown = state.shown.get_mut(&job.message)?;
      let reaction = shown.reactions.iter_mut().find(|one| one.key == job.key)?;
      reaction.taken = Some(Taken::default());
      Some((shown.channel, shown.guild, reaction.emoji.clone()))
   });
   let Some((channel, guild, emoji)) = place else {
      return 0;
   };
   let mut users = Vec::new();
   for kind in &job.kinds {
      let path = format!(
         "/channels/{channel}/messages/{}/reactions/{}?limit=100&type={kind}",
         job.message,
         emoji.path()
      );
      let response = match get(path).await {
         Ok(response) => response,
         Err(err) => {
            write(
               Level::Warn,
               &format!("who reacted on {}: {err}", job.message),
            );
            return PAUSE;
         },
      };
      if response.status == 429 {
         let wait = Value::parse(&response.body)
            .and_then(|body| body.get("retry_after")?.number())
            .unwrap_or(1.0)
            .clamp(0.25, 60.0);
         STATE.with_borrow_mut(|state| state.jobs.push_front(job));
         return (wait * 1000.0) as u32 + PAUSE;
      }
      if response.status != 200 {
         write(
            Level::Warn,
            &format!("who reacted on {}: HTTP {}", job.message, response.status),
         );
         return PAUSE;
      }
      users.extend(
         Value::parse(&response.body)
            .map(|list| list.items())
            .unwrap_or_default(),
      );
   }
   let mut ids = Vec::new();
   for id in users.iter().filter_map(|user| field(user, "id")) {
      if !ids.contains(&id) {
         ids.push(id);
      }
   }
   learn(guild, &ids, &users).await;
   STATE.with_borrow_mut(|state| {
      if let Some(shown) = state.shown.get_mut(&job.message)
         && let Some(reaction) = shown.reactions.iter_mut().find(|one| one.key == job.key)
      {
         // Someone may have reacted, or taken it back, while Discord answered.
         let taken = reaction.taken.take().unwrap_or_default();
         ids.retain(|id| !taken.all && !taken.users.contains(id));
         for user in std::mem::take(&mut reaction.users) {
            if !ids.contains(&user) {
               ids.push(user);
            }
         }
         reaction.users = ids;
      }
   });
   show(job.message);
   PAUSE
}

/// Changes the reactions of a message as a gateway event says.
async fn follow(event: &str, json: &Value) {
   let Some(message) = field(json, "message_id") else {
      return;
   };
   let Some(guild) = STATE.with_borrow(|state| state.shown.get(&message).map(|shown| shown.guild))
   else {
      return;
   };
   if event == "MESSAGE_REACTION_REMOVE_ALL" {
      STATE.with_borrow_mut(|state| state.shown.remove(&message));
      send(
         ReactionsOp::Forget,
         &format!("{{\"message\":\"{message}\"}}"),
      );
      return;
   }
   let changes = if event == "MESSAGE_REACTION_ADD_MANY" {
      items(json, "reactions")
         .iter()
         .filter_map(|one| {
            let users = items(one, "users").iter().filter_map(number).collect();
            Some((Emoji::read(&one.get("emoji")?)?, users))
         })
         .collect::<Vec<(Emoji, Vec<u64>)>>()
   } else {
      json
         .get("emoji")
         .and_then(|emoji| Emoji::read(&emoji))
         .map(|emoji| (emoji, field(json, "user_id").into_iter().collect()))
         .into_iter()
         .collect()
   };
   let adds = event.starts_with("MESSAGE_REACTION_ADD");
   if adds {
      let sent = json
         .get("member")
         .and_then(|member| member.get("user"))
         .into_iter()
         .collect::<Vec<_>>();
      let users = changes
         .iter()
         .flat_map(|(_, users)| users.iter().copied())
         .collect::<Vec<_>>();
      learn(guild, &users, &sent).await;
   }
   STATE.with_borrow_mut(|state| {
      let Some(shown) = state.shown.get_mut(&message) else {
         return;
      };
      for (emoji, users) in &changes {
         apply(shown, event, emoji, users);
      }
   });
   show(message);
}

fn apply(shown: &mut Shown, event: &str, emoji: &Emoji, users: &[u64]) {
   let Some(at) = shown.reactions.iter().position(|one| one.emoji.is(emoji)) else {
      return;
   };
   let Reaction {
      users: held, taken, ..
   } = &mut shown.reactions[at];
   if event == "MESSAGE_REACTION_REMOVE_EMOJI" {
      held.clear();
      if let Some(taken) = taken {
         taken.all = true;
      }
      return;
   }
   for user in users {
      if event == "MESSAGE_REACTION_REMOVE" {
         held.retain(|one| one != user);
         if let Some(taken) = taken
            && !taken.users.contains(user)
         {
            taken.users.push(*user);
         }
      } else {
         if let Some(taken) = taken {
            taken.users.retain(|one| one != user);
         }
         if !held.contains(user) {
            held.push(*user);
         }
      }
   }
}

struct WhoReacted;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [gateway, discord_read, surfaces, plugins],
   description: "Renders the avatars of users who reacted to a message",
   min_sunbird: "2026.12.24.0100",
   version: "0.2.2",
   author: "Cindercord",
)]
impl Plugin for WhoReacted {
   async fn init() -> Result<(), String> {
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let mut hooks = vec![subscribe(0, Event::Ready.name(), all)?];
      for event in EVENTS {
         match subscribe(0, event, all) {
            Ok(hook) => hooks.push(hook),
            Err(err) => write(Level::Warn, &format!("{event} is not tracked: {err:?}")),
         }
      }
      for event in [
         "RELATIONSHIP_ADD",
         "RELATIONSHIP_UPDATE",
         "RELATIONSHIP_REMOVE",
      ] {
         match subscribe(0, event, all) {
            Ok(hook) => hooks.push(hook),
            Err(err) => write(Level::Info, &format!("{event} is not tracked: {err:?}")),
         }
      }
      let listener = listen(
         DRAWN,
         Surface::Reactions.name(),
         ReactionsKind::Drawn.name(),
         "null",
      )
      .map_err(|err| {
         format!(
            "this Discord build's reactions are not known: {}",
            err.name()
         )
      })?;
      let mut listeners = vec![listener];
      match listen(
         PLUGINS,
         Surface::PluginStore.name(),
         PluginStoreKind::PluginToggled.name(),
         "null",
      ) {
         Ok(listener) => listeners.push(listener),
         Err(err) => {
            write(
               Level::Info,
               &format!("plugins are not followed: {}", err.name()),
            )
         },
      }
      STATE.with_borrow_mut(|state| {
         state.hooks = hooks;
         state.listeners = listeners;
      });
      defer(PEOPLE, 0);
      Ok(())
   }

   async fn deferred(tag: u32, _id: u64) {
      if tag == PEOPLE {
         learn_hidden().await;
         let shown = STATE.with_borrow(|state| state.shown.keys().copied().collect::<Vec<_>>());
         shown.into_iter().for_each(show);
      } else {
         next().await;
      }
   }

   async fn setting_changed(_key: OptionsKey, _options: Options) {
      restart();
   }

   async fn gateway_event(_tag: u32, payload: &Payload) {
      let event = payload.event();
      if event == Event::Ready.name() {
         restart();
         defer(PEOPLE, 0);
      } else if event.starts_with("RELATIONSHIP") {
         defer(PEOPLE, 0);
      } else {
         follow(&event, &payload.json()).await;
      }
   }

   async fn surface_event(tag: u32, _area: String, _kind: String, payload: String) {
      let Some(json) = Value::parse(&payload) else {
         return;
      };
      if tag == PLUGINS {
         if filled(&json, "plugin").as_deref() == Some(NO_BLOCKED) {
            defer(PEOPLE, 0);
         }
         return;
      }
      if let (Some(message), Some(key)) = (field(&json, "message"), filled(&json, "key")) {
         drawn(message, key).await;
      }
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   fn emoji(id: Option<u64>, name: &str) -> Emoji {
      Emoji {
         id,
         name: name.to_owned(),
      }
   }

   #[test]
   fn a_custom_emoji_is_known_by_its_id() {
      let custom = emoji(Some(1470), "blob");
      assert!(custom.drawn_as("1470"));
      assert!(custom.drawn_as("blob:1470"));
      assert!(!custom.drawn_as("14700"));
      assert!(!custom.drawn_as("blob"));
      assert!(custom.is(&emoji(Some(1470), "renamed")));
      assert!(!custom.is(&emoji(None, "blob")));
      assert!(emoji(None, "\u{1F44D}").drawn_as("\u{1F44D}"));
      assert!(custom.drawn_as("1470-n"));
      assert!(emoji(None, "\u{2744}\u{FE0F}").drawn_as("\u{2744}-n"));
      assert!(!emoji(None, "\u{1F44D}").drawn_as("\u{1F44E}-n"));
      assert_eq!(custom.path(), "blob:1470");
      assert_eq!(emoji(None, "\u{1F44D}").path(), "%F0%9F%91%8D");
   }

   #[test]
   fn the_letter_after_the_emoji_is_its_kind() {
      assert_eq!(parted("1470-n"), ("1470", Some("n")));
      assert_eq!(parted("1470"), ("1470", None));
      assert_eq!(parted("\u{1F44D}-b"), ("\u{1F44D}", Some("b")));
      assert_eq!(parted("-n"), ("-n", None));
   }

   #[test]
   fn overwrites_apply_everyone_then_roles_then_you() {
      let send = 1 << 11;
      let roles = [(1, send), (2, 0), (3, 8)];
      assert_eq!(permissions(1, 9, &[2], &roles, &[]), send);
      assert_eq!(permissions(1, 9, &[2], &roles, &[(1, 0, send)]), 0);
      assert_eq!(
         permissions(1, 9, &[2], &roles, &[(1, 0, send), (2, send, 0)]),
         send
      );
      assert_eq!(
         permissions(1, 9, &[2], &roles, &[(2, send, 0), (9, 0, send)]),
         0
      );
      assert_eq!(permissions(1, 9, &[3], &roles, &[(1, 0, send)]), u64::MAX);
   }

   #[test]
   fn hidden_users_are_left_out_only_while_the_plugin_is_on() {
      let mut hidden = Hidden {
         on:      true,
         blocked: vec![2],
         ignored: vec![3],
      };
      assert_eq!(seen(&[1, 2, 3], &hidden), [1]);
      hidden.on = false;
      assert_eq!(seen(&[1, 2, 3], &hidden), [1, 2, 3]);
   }

   #[test]
   fn quotes_and_controls_are_escaped() {
      assert_eq!(quoted("a\"\\\n"), "\"a\\\"\\\\\\u000a\"");
   }
}
