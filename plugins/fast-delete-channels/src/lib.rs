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
   discord::RequestError,
   discord_write::{
      Write,
      WriteMethod,
      send,
   },
   host::{
      current_user,
      now,
      running_on,
      sleep,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   stores::{
      Cell,
      sql,
   },
   types::{
      Icon,
      Place,
      Platform,
   },
   ui::{
      Action,
      Choice,
      Decorator,
      Glyph,
      GlyphArt,
      MenuAction,
      MenuTarget,
      Mounted,
      Piece,
      Rendered,
      Shortcut,
      add_menu_action,
      add_shortcut,
      current_place,
      decorate,
   },
};
use sunbird_sdk::Decoration;

const ADMINISTRATOR: u64 = 1 << 3;
const MANAGE_CHANNELS: u64 = 1 << 4;
const MANAGE_THREADS: u64 = 1 << 34;
/// Discord's thread channel types: announcement, public and private threads.
const THREADS: [u64; 3] = [10, 11, 12];
/// How long a press arms the trash where the host cannot report the hotkey's
/// release. On Windows the trash shows for as long as the hotkey is held.
const ARM_MS: u64 = 5_000;
const RED: u32 = 0xffed4245;
const TRASH: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M14.25 1c.41 0 .75.34.75.75V3h5.25c.41 0 .75.34.75.75v.5c0 .41-.34.75-.75.75H3.75A.75.75 0 0 1 3 4.25v-.5c0-.41.34-.75.75-.75H9V1.75c0-.41.34-.75.75-.75h4.5Z"/><path fill-rule="evenodd" clip-rule="evenodd" d="M5.06 7a1 1 0 0 0-1 1.06l.76 12.13a3 3 0 0 0 3 2.81h8.36a3 3 0 0 0 3-2.81l.75-12.13a1 1 0 0 0-1-1.06H5.07ZM11 12a1 1 0 1 0-2 0v6a1 1 0 1 0 2 0v-6Zm3-1a1 1 0 1 1 1 1v6a1 1 0 1 1-2 0v-6a1 1 0 0 1 1-1Z"/></svg>"#;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Delete,
   Key,
   Trash,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "keyBind",
      title = "Key Bind",
      description = "The key to toggle trash when pressed.",
      default = "KeyZ"
   )]
   key_bind:  String,
   #[setting(
      key = "reqCtrl",
      title = "Req Ctrl",
      description = "Require control to be held.",
      default = true
   )]
   req_ctrl:  bool,
   #[setting(
      key = "reqShift",
      title = "Req Shift",
      description = "Require shift to be held.",
      default = true
   )]
   req_shift: bool,
   #[setting(
      key = "reqAlt",
      title = "Req Alt",
      description = "Require alt to be held.",
      default = false
   )]
   req_alt:   bool,
}

struct Overwrite {
   id:    u64,
   allow: u64,
   deny:  u64,
}

struct Channel {
   parent:     Option<u64>,
   thread:     bool,
   overwrites: Option<Vec<Overwrite>>,
}

#[derive(Default)]
struct GuildPerms {
   owner:    u64,
   roles:    HashMap<u64, u64>,
   mine:     Vec<u64>,
   channels: HashMap<u64, Channel>,
}

thread_local! {
   static ACTION: RefCell<Option<Action>> = const { RefCell::new(None) };
   static KEY: RefCell<Option<Mounted>> = const { RefCell::new(None) };
   static DECORATOR: RefCell<Option<Decorator>> = const { RefCell::new(None) };
   static IN_FLIGHT: RefCell<HashSet<u64>> = RefCell::new(HashSet::new());
   static GUILDS: RefCell<HashMap<u64, GuildPerms>> = RefCell::new(HashMap::new());
   static ARMED_UNTIL: StdCell<u64> = const { StdCell::new(0) };
   static ARM_COUNT: StdCell<u64> = const { StdCell::new(0) };
   /// Whether a press on the trash icon reaches the plugin, which then needs
   /// no Delete Now row.
   static PRESSABLE: StdCell<bool> = const { StdCell::new(false) };
}

/// Whether the host sends `dismissed` once the hotkey is let go.
fn reports_release() -> bool {
   running_on() == Platform::Windows
}

fn request_error(err: RequestError) -> &'static str {
   match err {
      RequestError::NoSessionYet => "not signed in yet",
      RequestError::BadPath => "bad request path",
      RequestError::Network => "network error",
   }
}

async fn delete(channel: u64) -> Result<(), String> {
   let request = Write {
      method: WriteMethod::Delete,
      path:   format!("/channels/{channel}"),
      body:   None,
   };
   match send(request).await {
      Ok(response) if (200..300).contains(&response.status) => Ok(()),
      Ok(response) if response.status == 403 => Err("you lack Manage Channels here".to_owned()),
      Ok(response) if response.status == 404 => Err("the channel is already gone".to_owned()),
      Ok(response) => Err(format!("Discord returned HTTP {}", response.status)),
      Err(err) => Err(request_error(err).to_owned()),
   }
}

/// A web key code (`KeyZ`, `Digit1`, `F2`) as the GPUI key name the host takes.
fn gpui_key(code: &str) -> Option<String> {
   if let Some(letter) = code.strip_prefix("Key")
      && letter.len() == 1
      && letter.as_bytes()[0].is_ascii_alphabetic()
   {
      return Some(letter.to_ascii_lowercase());
   }
   if let Some(digit) = code
      .strip_prefix("Digit")
      .or_else(|| code.strip_prefix("Numpad"))
      && digit.len() == 1
      && digit.as_bytes()[0].is_ascii_digit()
   {
      return Some(digit.to_owned());
   }
   if let Some(number) = code.strip_prefix('F')
      && number.parse::<u8>().is_ok_and(|n| (1..=12).contains(&n))
   {
      return Some(code.to_ascii_lowercase());
   }
   let name = match code {
      "Backspace" => "backspace",
      "Tab" => "tab",
      "Enter" => "enter",
      "Escape" => "escape",
      "Space" => "space",
      "PageUp" => "pageup",
      "PageDown" => "pagedown",
      "End" => "end",
      "Home" => "home",
      "ArrowLeft" => "left",
      "ArrowUp" => "up",
      "ArrowRight" => "right",
      "ArrowDown" => "down",
      "Insert" => "insert",
      "Delete" => "delete",
      _ => return None,
   };
   Some(name.to_owned())
}

fn bind_key() {
   KEY.set(None);
   let options = Options::load();
   let key = gpui_key(options.key_bind.trim()).unwrap_or_else(|| {
      write(
         Level::Warn,
         &format!("unknown key code {:?}, using KeyZ", options.key_bind),
      );
      "z".to_owned()
   });
   let shortcut = Shortcut {
      key,
      ctrl: options.req_ctrl,
      shift: options.req_shift,
      alt: options.req_alt,
   };
   match add_shortcut(Hook::Key.into(), &shortcut) {
      Ok(held) => KEY.set(Some(held)),
      Err(err) => write(Level::Warn, &format!("no trash hotkey: {}", err.name())),
   }
}

fn armed() -> bool {
   now() < ARMED_UNTIL.get()
}

fn invalidate() {
   DECORATOR.with_borrow(|decorator| {
      if let Some(decorator) = decorator {
         decorator.invalidate(None);
      }
   });
}

fn bits(value: Option<Value>) -> u64 {
   value
      .and_then(|value| value.unsigned().or_else(|| value.text()?.parse().ok()))
      .unwrap_or(0)
}

fn text_cell(cell: Option<&Cell>) -> Option<String> {
   match cell? {
      Cell::Text(text) => Some(text.clone()),
      Cell::Blob(bytes) => String::from_utf8(bytes.clone()).ok(),
      Cell::Integer(value) => Some(value.to_string()),
      _ => None,
   }
}

async fn row_json(table: &str, key: String) -> Result<Option<Value>, String> {
   let rows = sql(
      format!("SELECT CAST(v AS TEXT) FROM {table} WHERE k = ? LIMIT 1"),
      vec![key],
   )
   .await?;
   Ok(rows
      .rows
      .first()
      .and_then(|row| text_cell(row.first()))
      .and_then(|text| Value::parse(&text)))
}

fn parse_overwrites(json: &Value) -> Option<Vec<Overwrite>> {
   overwrite_list(&json.get("permission_overwrites")?)
}

fn overwrite_list(list: &Value) -> Option<Vec<Overwrite>> {
   (list.kind() == sunbird::plugin::json::Kind::Array).then_some(())?;
   Some(
      list
         .items()
         .iter()
         .filter_map(|overwrite| {
            Some(Overwrite {
               id:    overwrite.get("id")?.unsigned()?,
               allow: bits(overwrite.get("allow")),
               deny:  bits(overwrite.get("deny")),
            })
         })
         .collect(),
   )
}

/// A server as cached. Newer builds keep its roles in a table of their own, so
/// they are put back into it here.
async fn guild_row(guild: u64) -> Result<Option<Value>, String> {
   let key = format!("{guild:020}");
   let found = row_json("guilds", key.clone()).await?;
   let whole = found.as_ref().is_none_or(|guild| {
      guild
         .get("roles")
         .is_some_and(|roles| !roles.items().is_empty() || !roles.entries().is_empty())
   });
   if whole {
      return Ok(found);
   }
   let joined = sql(
      "SELECT json_set(CAST(v AS TEXT), '$.roles', json((SELECT \
       json_group_array(json(json_set(CAST(r.v AS TEXT), '$.id', CAST(CAST(substr(r.k, 22) AS \
       INTEGER) AS TEXT)))) FROM roles r WHERE r.k > ? AND r.k < ?))) AS v FROM guilds WHERE k = \
       ? LIMIT 1"
         .to_owned(),
      vec![format!("{key}:"), format!("{key};"), key],
   )
   .await;
   match joined {
      Ok(rows) => {
         let text = text_cell(rows.rows.first().and_then(|row| row.first()));
         Ok(text.and_then(|text| Value::parse(&text)).or(found))
      },
      // A build without that table keeps the roles on the row.
      Err(err) if err.contains("no such table") => Ok(found),
      Err(err) => Err(err),
   }
}

async fn load_guild(guild: u64, user: u64) -> Result<GuildPerms, String> {
   let mut perms = GuildPerms::default();
   if let Some(json) = guild_row(guild).await? {
      perms.owner = json
         .get("properties")
         .and_then(|properties| properties.get("owner_id"))
         .or_else(|| json.get("owner_id"))
         .and_then(|owner| owner.unsigned())
         .unwrap_or(0);
      perms.roles = json
         .get("roles")
         .map(|roles| roles.items())
         .unwrap_or_default()
         .iter()
         .filter_map(|role| Some((role.get("id")?.unsigned()?, bits(role.get("permissions")))))
         .collect();
   }
   if let Some(member) = row_json("members", format!("{guild:020}:{user:020}")).await? {
      perms.mine = member
         .get("roles")
         .map(|roles| roles.items())
         .unwrap_or_default()
         .iter()
         .filter_map(Value::unsigned)
         .collect();
   }
   let rows = sql(
      "SELECT CAST(v AS TEXT) FROM channels WHERE k > ? AND k < ?".to_owned(),
      vec![format!("{guild:020}:"), format!("{guild:020};")],
   )
   .await?;
   for json in rows
      .rows
      .iter()
      .filter_map(|row| text_cell(row.first()))
      .filter_map(|text| Value::parse(&text))
   {
      let Some(id) = json.get("id").and_then(|id| id.unsigned()) else {
         continue;
      };
      perms.channels.insert(id, Channel {
         parent:     json.get("parent_id").and_then(|parent| parent.unsigned()).filter(|parent| *parent != 0),
         thread:     json.get("type").and_then(|kind| kind.unsigned()).is_some_and(|kind| THREADS.contains(&kind)),
         overwrites: parse_overwrites(&json),
      });
   }
   // The cache may keep overwrites in their own table rather than on the channel row.
   if let Ok(rows) = sql(
      "SELECT k, CAST(v AS TEXT) FROM channel_overwrites WHERE k > ? AND k < ?".to_owned(),
      vec![format!("{guild:020}:"), format!("{guild:020};")],
   )
   .await
   {
      for row in &rows.rows {
         let Some(id) = text_cell(row.first()).and_then(|key| key.rsplit(':').next()?.parse::<u64>().ok()) else {
            continue;
         };
         let Some(list) = text_cell(row.get(1)).and_then(|text| Value::parse(&text)) else {
            continue;
         };
         let list = list.get("permission_overwrites").unwrap_or(list);
         if let Some(channel) = perms.channels.get_mut(&id)
            && channel.overwrites.is_none()
         {
            channel.overwrites = overwrite_list(&list);
         }
      }
   }
   Ok(perms)
}

/// Discord's permission resolution: owner, then base roles, then the channel's
/// overwrites, or its parent's for a thread.
fn can_manage(guild: u64, channel: u64) -> bool {
   let Some(user) = current_user() else {
      return false;
   };
   GUILDS.with_borrow(|guilds| {
      let Some(perms) = guilds.get(&guild) else {
         return false;
      };
      if perms.owner == user {
         return true;
      }
      let mut base = perms.roles.get(&guild).copied().unwrap_or(0);
      for role in &perms.mine {
         base |= perms.roles.get(role).copied().unwrap_or(0);
      }
      if base & ADMINISTRATOR != 0 {
         return true;
      }
      let Some(mut row) = perms.channels.get(&channel) else {
         return false;
      };
      // Discord refuses to delete a thread with Manage Channels alone, which is
      // all the original asks for.
      let needed = if row.thread { MANAGE_THREADS } else { MANAGE_CHANNELS };
      if row.thread
         && let Some(parent) = row.parent.and_then(|parent| perms.channels.get(&parent))
      {
         row = parent;
      }
      let overwrites = row.overwrites.as_deref().unwrap_or(&[]);
      if let Some(everyone) = overwrites.iter().find(|overwrite| overwrite.id == guild) {
         base &= !everyone.deny;
         base |= everyone.allow;
      }
      let (mut allow, mut deny) = (0, 0);
      for overwrite in overwrites
         .iter()
         .filter(|overwrite| perms.mine.contains(&overwrite.id))
      {
         allow |= overwrite.allow;
         deny |= overwrite.deny;
      }
      base &= !deny;
      base |= allow;
      if let Some(member) = overwrites.iter().find(|overwrite| overwrite.id == user) {
         base &= !member.deny;
         base |= member.allow;
      }
      base & needed != 0
   })
}

fn shows_for(channel: u64) -> bool {
   armed() && current_place().guild.is_some_and(|guild| can_manage(guild, channel))
}

async fn arm() {
   let count = ARM_COUNT.get() + 1;
   ARM_COUNT.set(count);
   let held = reports_release();
   ARMED_UNTIL.set(if held { u64::MAX } else { now() + ARM_MS });
   if let (Some(guild), Some(user)) = (current_place().guild, current_user()) {
      match load_guild(guild, user).await {
         Ok(perms) => {
            GUILDS.with_borrow_mut(|guilds| guilds.insert(guild, perms));
         },
         Err(err) => write(Level::Warn, &format!("reading server {guild}: {err}")),
      }
   }
   invalidate();
   if held {
      return;
   }
   sleep(ARM_MS as u32).await;
   if ARM_COUNT.get() == count {
      ARMED_UNTIL.set(0);
      invalidate();
   }
}

fn disarm() {
   ARM_COUNT.set(ARM_COUNT.get() + 1);
   if ARMED_UNTIL.replace(0) != 0 {
      invalidate();
   }
}

async fn delete_channel(id: u64) {
   if !IN_FLIGHT.with_borrow_mut(|pending| pending.insert(id)) {
      return;
   }
   let result = delete(id).await;
   IN_FLIGHT.with_borrow_mut(|pending| pending.remove(&id));
   if let Err(reason) = result {
      write(Level::Warn, &format!("deleting channel {id}: {reason}"));
   }
}

struct FastDeleteChannels;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [discord_write, gateway],
   description: "Adds a trash icon to delete channels",
   version: "1.2.2",
   author: "Cindercord",
   tags: Hook,
)]
impl Plugin for FastDeleteChannels {
   async fn init() -> Result<(), String> {
      match decorate(Hook::Trash.into(), Decoration::ChannelEnd.name(), 0) {
         Ok(decorator) => {
            match decorator.set_pressable(true) {
               Ok(()) => PRESSABLE.set(true),
               Err(err) => {
                  write(
                     Level::Info,
                     &format!("trash icon not clickable here ({}), adding Delete Now", err.name()),
                  );
               },
            }
            DECORATOR.set(Some(decorator));
         },
         Err(err) => write(Level::Info, &format!("no trash icon on channel rows: {}", err.name())),
      }
      bind_key();
      if PRESSABLE.get() {
         return Ok(());
      }
      let row = MenuAction {
         row:         Choice {
            label:  "Delete Now".to_owned(),
            icon:   Some(Icon::Mana("Trash".to_owned())),
            danger: true,
         },
         priority:    0,
         conditional: true,
         children:    Vec::new(),
      };
      let action = add_menu_action(Hook::Delete.into(), MenuTarget::Channel, &row)
         .map_err(|err| format!("no menu row on channels: {}", err.name()))?;
      ACTION.set(Some(action));
      Ok(())
   }

   async fn setting_changed(_key: OptionsKey, _options: Options) {
      bind_key();
   }

   async fn ui_event(tag: Hook, event: Event, place: Place) {
      match (tag, event) {
         (Hook::Key, Event::Press) => arm().await,
         (Hook::Key, Event::Dismissed) => disarm(),
         (Hook::Trash, Event::Press) => {
            if let Some(channel) = place.channel
               && shows_for(channel)
            {
               delete_channel(channel).await;
            }
         },
         _ => {},
      }
   }

   fn render(tag: Hook, id: u64) -> Option<Rendered> {
      if tag != Hook::Trash || !shows_for(id) {
         return None;
      }
      Some(Rendered {
         pieces: vec![Piece {
            text:  String::new(),
            color: Some(RED),
            icons: vec![Glyph {
               art:   GlyphArt::Svg(TRASH.to_owned()),
               color: Some(RED),
               uri:   None,
            }],
         }],
         tint:   None,
      })
   }

   fn menu_action_visible(tag: Hook, target: MenuTarget, id: u64) -> bool {
      tag == Hook::Delete && target == MenuTarget::Channel && shows_for(id)
   }

   async fn menu_action(tag: Hook, _child: Option<u32>, target: MenuTarget, id: u64) {
      if tag != Hook::Delete || target != MenuTarget::Channel {
         return;
      }
      delete_channel(id).await;
   }
}
