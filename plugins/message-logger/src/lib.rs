use std::{
   cell::RefCell,
   collections::{
      HashMap,
      HashSet,
   },
};

mod logs;

use exports::sunbird::plugin::ui_handler;
use sunbird::plugin::{
   discord::{
      Endpoint,
      Method,
      Pattern,
      Request as DiscordRequest,
      Response,
      Route,
   },
   discord_write::intercept_responses,
   entities::{
      Body,
      Message,
      MessageFlags,
   },
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      current_user,
      defer,
      now,
      running_on,
      sleep,
   },
   log::{
      Level,
      write,
   },
   rewrite::{
      enqueue,
      intercept,
      set_raw_json,
   },
   settings::{
      Kind,
      Spec,
      SwitchSpec,
   },
   storage,
   types::{
      Icon,
      Place,
      Platform,
      Snowflake,
   },
   ui::{
      Action,
      Button,
      ButtonStyle,
      Choice,
      Component,
      Decorator,
      MenuTarget,
      MessageAction,
      Mounted,
      Node,
      Piece,
      Rendered,
      add_menu_action,
      add_message_action,
      decorate,
      mount,
      toast,
   },
};
use sunbird_sdk::{
   Api,
   Decoration,
   Event,
   Slot,
};

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "keepDeleted",
      title = "Keep deleted messages",
      description = "Keep deleted messages, in red",
      default = true
   )]
   keep_deleted:         bool,
   #[setting(
      key = "keepEdits",
      title = "Keep edit history",
      description = "Show earlier versions under edited messages",
      default = true
   )]
   keep_edits:           bool,
   #[setting(
      key = "keepAttachments",
      title = "Keep removed attachments",
      description = "Leave attachments an edit took off the message in place",
      default = true
   )]
   keep_attachments:     bool,
   #[setting(
      key = "ignoreBots",
      title = "Ignore bots",
      description = "Skip messages sent by bots",
      default = true
   )]
   ignore_bots:          bool,
   #[setting(
      key = "ignoreSelf",
      title = "Ignore my messages",
      description = "Skip edits and deletes of messages you sent",
      default = false
   )]
   ignore_self:          bool,
   #[setting(
      key = "ignoreUsers",
      title = "Ignored users",
      description = "User IDs separated by commas or spaces",
      default = ""
   )]
   ignore_users:         String,
   #[setting(
      key = "ignoreChannels",
      title = "Ignored channels",
      description = "Channel IDs separated by commas or spaces",
      default = ""
   )]
   ignore_channels:      String,
   #[setting(
      key = "ignoreGuilds",
      title = "Ignored servers",
      description = "Server IDs separated by commas or spaces",
      default = ""
   )]
   ignore_guilds:        String,
   #[setting(
      key = "keepAcrossRestarts",
      title = "Keep history across restarts",
      description = "Save deleted messages and edit history on this device. Turning it off erases \
                     what was saved",
      default = false
   )]
   keep_across_restarts: bool,
   #[setting(
      key = "daysToKeep",
      title = "Days to keep saved history",
      description = "0 keeps it until newer history pushes it out",
      default = 30.0
   )]
   days_to_keep:         f64,
   #[setting(
      key = "showLogsButton",
      title = "Show logs button",
      description = "Show the Open Logs button in the top right of the channel header",
      default = true
   )]
   show_logs_button:     bool,
   #[setting(
      key = "sortNewest",
      title = "Sort newest first",
      description = "Sort logs by newest",
      default = true
   )]
   sort_newest:          bool,
   #[setting(
      key = "messagesToDisplayAtOnceInLogs",
      title = "Logs shown at once",
      description = "Number of messages to display at once in logs, and to load with Load More",
      default = 100.0
   )]
   logs_at_once:         f64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hook {
   History,
   Deleted,
   Create,
   Update,
   Delete,
   Bulk,
   Ready,
   MessagesGet,
   DeleteConfirm,
   Restore,
   LogsRoot,
   LogsStatic,
   LogsDeleted,
   LogsEdited,
   LogsGhost,
   LogsSearch,
   LogsSort,
   LogsMore,
   LogsClearVisible,
   LogsClear,
   ClearMessage,
   ToggleHighlight,
   ClearChannel,
   HeaderLogs,
   LoggerMessage,
   LoggerUser,
   LoggerChannel,
   LoggerGuild,
   /// The menu button of the `n`th row drawn in the logs.
   LogsRow(u32),
}

impl Hook {
   const PLAIN: [Hook; 28] = [
      Hook::History,
      Hook::Deleted,
      Hook::Create,
      Hook::Update,
      Hook::Delete,
      Hook::Bulk,
      Hook::Ready,
      Hook::MessagesGet,
      Hook::DeleteConfirm,
      Hook::Restore,
      Hook::LogsRoot,
      Hook::LogsStatic,
      Hook::LogsDeleted,
      Hook::LogsEdited,
      Hook::LogsGhost,
      Hook::LogsSearch,
      Hook::LogsSort,
      Hook::LogsMore,
      Hook::LogsClearVisible,
      Hook::LogsClear,
      Hook::ClearMessage,
      Hook::ToggleHighlight,
      Hook::ClearChannel,
      Hook::HeaderLogs,
      Hook::LoggerMessage,
      Hook::LoggerUser,
      Hook::LoggerChannel,
      Hook::LoggerGuild,
   ];
   /// Where the logs' row tags start, clear of the plain ones.
   const ROWS: u32 = 0x1000;
}

impl From<Hook> for u32 {
   fn from(tag: Hook) -> Self {
      match tag {
         Hook::LogsRow(n) => Hook::ROWS.saturating_add(n),
         plain => Hook::PLAIN
            .iter()
            .position(|each| *each == plain)
            .and_then(|at| u32::try_from(at).ok())
            .unwrap_or(u32::MAX),
      }
   }
}

impl TryFrom<u32> for Hook {
   type Error = u32;

   fn try_from(tag: u32) -> Result<Self, u32> {
      if tag >= Hook::ROWS && tag != u32::MAX {
         return Ok(Hook::LogsRow(tag - Hook::ROWS));
      }
      usize::try_from(tag)
         .ok()
         .and_then(|at| Hook::PLAIN.get(at).copied())
         .ok_or(tag)
   }
}

const RED: u32 = 0xFFF23F43;
const LIMIT: usize = 8192;
const CHANGES_LIMIT: usize = 50;
const RESTORE_DELAY_MS: u32 = 300;
const SAVED: &str = "history:";
const SAVED_LIMIT: usize = 512;
const SAVED_CHARS: usize = 1_000_000;
const DAY: u64 = 86_400_000;

#[derive(Clone, Debug, sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
struct AttachmentData {
   id:       u64,
   filename: String,
}

#[derive(Clone, Debug, sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
struct Change {
   text:    String,
   removed: bool,
   at:      u64,
}

#[derive(Clone, Debug, Default, sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
struct Entry {
   #[json(default)]
   content:     String,
   #[json(default)]
   attachments: Vec<AttachmentData>,
   #[json(default)]
   changes:     Vec<Change>,
   deleted_at:  Option<u64>,
   channel:     Option<u64>,
   guild:       Option<u64>,
   author:      Option<u64>,
   #[json(default)]
   bot:         bool,
   message:     Option<String>,
}

#[derive(Clone, Debug, sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
struct SavedRow {
   id:          u64,
   content:     String,
   attachments: Vec<AttachmentData>,
   changes:     Vec<Change>,
   deleted_at:  Option<u64>,
   channel:     Option<u64>,
   guild:       Option<u64>,
   author:      Option<u64>,
   #[json(default)]
   bot:         bool,
   message:     Option<String>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::new());
   static HOOKS: RefCell<Vec<Subscription>> = const { RefCell::new(Vec::new()) };
   static INTERCEPTORS: RefCell<Vec<sunbird::plugin::discord::Interceptor>> = const { RefCell::new(Vec::new()) };
   static HISTORY: RefCell<Option<Decorator>> = const { RefCell::new(None) };
   static DELETED: RefCell<Option<Decorator>> = const { RefCell::new(None) };
   static ACTIONS: RefCell<Vec<Action>> = const { RefCell::new(Vec::new()) };
   static PLAIN: RefCell<HashSet<u64>> = RefCell::new(HashSet::new());
   static HEADER: RefCell<Option<(Node, Mounted)>> = const { RefCell::new(None) };
}

struct State {
   seen:    HashMap<u64, Entry>,
   account: Option<u64>,
}

impl State {
   fn slot(&mut self, id: u64) -> &mut Entry {
      if !self.seen.contains_key(&id)
         && self.seen.len() >= LIMIT
         && let Some(oldest) = self.seen.keys().next().copied()
      {
         self.seen.remove(&oldest);
      }
      self.seen.entry(id).or_default()
   }

   fn new() -> State {
      State {
         seen:    HashMap::new(),
         account: None,
      }
   }
}

fn excluded_id(list: &str, id: Option<u64>) -> bool {
   id.is_some_and(|id| {
      let id = id.to_string();
      list.split(|c: char| c == ',' || c.is_ascii_whitespace())
         .any(|value| value == id)
   })
}

fn excluded(
   options: &Options,
   author: Option<u64>,
   channel: Option<u64>,
   guild: Option<u64>,
   bot: bool,
) -> bool {
   (options.ignore_bots && bot)
      || excluded_id(&options.ignore_users, author)
      || excluded_id(&options.ignore_channels, channel)
      || excluded_id(&options.ignore_guilds, guild)
}

/// Whether the ignore settings hide a kept entry, checked each time one is
/// shown, restored or saved so turning a setting on applies to what is already
/// kept. Under `ignoreSelf` an entry with no author stays, since it may be
/// someone else's.
fn excluded_entry(options: &Options, entry: &Entry, account: Option<u64>) -> bool {
   (options.ignore_self && (account.is_none() || entry.author == account))
      || excluded(options, entry.author, entry.channel, entry.guild, entry.bot)
}

fn ignored(options: &Options, message: &Message) -> bool {
   let author = message.author();
   message.flags().contains(MessageFlags::EPHEMERAL)
      || excluded(
         options,
         author.as_ref().and_then(|author| author.id()),
         message.channel(),
         message.guild(),
         author.is_some_and(|author| author.bot()),
      )
}

/// Whether `ignoreSelf` skips `author`'s message. Until the account is known
/// it skips every message rather than guess.
fn own(options: &Options, author: Option<u64>, account: Option<u64>) -> bool {
   options.ignore_self
      && !matches!((author, account), (Some(author), Some(account)) if author != account)
}

const UNUSED_FIELDS: [&str; 14] = [
   "referenced_message",
   "member",
   "mentions",
   "mention_roles",
   "mention_channels",
   "reactions",
   "interaction",
   "interaction_metadata",
   "components",
   "resolved",
   "thread",
   "application",
   "activity",
   "call",
];

const UNUSED_AUTHOR_FIELDS: [&str; 5] = [
   "avatar_decoration_data",
   "collectibles",
   "clan",
   "primary_guild",
   "display_name_styles",
];

/// A copy of the message without what a restore never draws. `message.json()`
/// is the live payload, so the fields come off a parsed copy.
fn slim_json(message: &Message, previous: Option<&str>) -> Option<String> {
   use sunbird::plugin::json::Value;

   let json = message.json();
   let copy = if let Some(copy) = previous.and_then(Value::parse) {
      // Gateway edits are partial. Keep the fields needed to restore the full message.
      for (key, value) in json.entries() {
         copy.set(&key, &value.to_text());
      }
      copy
   } else {
      Value::parse(&json.to_text())?
   };
   copy.get("timestamp")?.text()?;
   let author = copy.get("author")?;
   for key in UNUSED_FIELDS {
      copy.remove(key);
   }
   for key in UNUSED_AUTHOR_FIELDS {
      author.remove(key);
   }
   Some(copy.to_text())
}

fn edited_timestamp(snapshot: &str) -> Option<String> {
   let ts = sunbird::plugin::json::Value::parse(snapshot)?
      .get("edited_timestamp")?
      .text()?;
   if let Some(base) = ts.strip_suffix('Z') {
      Some(format!("{base}+00:00"))
   } else {
      Some(ts)
   }
}

fn remember(message: &Message) -> bool {
   let (Some(id), Some(content), Some(snapshot)) =
      (message.id(), message.content(), slim_json(message, None))
   else {
      return false;
   };
   let user = message.author();
   let author = user.as_ref().and_then(|author| author.id());
   let options = Options::load();
   STATE.with_borrow_mut(|state| {
      if own(&options, author, state.account) {
         return false;
      }
      let entry = state.slot(id);
      if let Some(existing) = entry.message.as_deref()
         && (existing == snapshot || edited_timestamp(existing) > edited_timestamp(&snapshot))
      {
         return false;
      }
      entry.content = content;
      entry.attachments = message
         .attachments()
         .iter()
         .filter_map(|attachment| {
            Some(AttachmentData {
               id:       attachment.id()?,
               filename: attachment.filename().unwrap_or_default(),
            })
         })
         .collect();
      entry.channel = message.channel().or(entry.channel);
      entry.guild = message.guild().or(entry.guild);
      entry.author = author.or(entry.author);
      if let Some(user) = user {
         entry.bot = user.bot();
      }
      entry.message = Some(snapshot);
      has_history(entry)
   })
}

fn last_at(entry: &Entry) -> u64 {
   let mut at = entry.deleted_at.unwrap_or(0);
   for change in &entry.changes {
      at = at.max(change.at);
   }
   at
}

fn has_history(entry: &Entry) -> bool {
   entry.deleted_at.is_some() || !entry.changes.is_empty()
}

fn save() {
   read_account();
   let Some(account) = STATE.with_borrow(|state| state.account) else {
      return;
   };
   let options = Options::load();
   if !options.keep_across_restarts {
      return;
   }
   let oldest_kept = cutoff(&options);
   let mut rows = STATE.with_borrow(|state| {
      let mut rows = state
         .seen
         .iter()
         .filter(|(_, entry)| {
            has_history(entry) && last_at(entry) >= oldest_kept && !excluded_entry(&options, entry, state.account)
         })
         .map(|(id, entry)| {
            SavedRow {
               id:          id.to_owned(),
               content:     entry.content.clone(),
               attachments: entry.attachments.clone(),
               changes:     entry.changes.clone(),
               deleted_at:  entry.deleted_at,
               channel:     entry.channel,
               guild:       entry.guild,
               author:      entry.author,
               bot:         entry.bot,
               message:     entry.message.clone(),
            }
         })
         .collect::<Vec<_>>();
      // Deleted messages need their saved copies to stay visible after restarting.
      rows.sort_by_key(|row| (row.deleted_at.is_some(), last_at_row(row)));
      if rows.len() > SAVED_LIMIT {
         rows = rows.split_off(rows.len() - SAVED_LIMIT);
      }
      rows
   });
   while !rows.is_empty() && rows.to_json().len() > SAVED_CHARS {
      let drop = rows.len().div_ceil(8);
      rows.drain(..drop);
   }
   let key = format!("{SAVED}{account}");
   if rows.is_empty() {
      storage::delete(&key);
      return;
   }
   if let Err(err) = storage::set(&key, &rows.to_json()) {
      write(Level::Warn, &format!("saving history: {err}"));
   }
}

fn last_at_row(row: &SavedRow) -> u64 {
   let mut at = row.deleted_at.unwrap_or(0);
   for change in &row.changes {
      at = at.max(change.at);
   }
   at
}

fn erase() {
   for key in storage::keys() {
      if key.starts_with(SAVED) {
         storage::delete(&key);
      }
   }
}

fn cutoff(options: &Options) -> u64 {
   let days = if options.days_to_keep.is_finite() {
      options.days_to_keep.max(0.0).floor() as u64
   } else {
      30
   };
   if days > 0 {
      now().saturating_sub(days * DAY)
   } else {
      0
   }
}

fn bind(id: Option<u64>) {
   let Some(id) = id else {
      return;
   };
   let state = STATE.with_borrow_mut(|state| {
      if state.account == Some(id) {
         return None;
      }
      if state.account.is_some() {
         state.seen.clear();
      }
      state.account = Some(id);
      Some(())
   });
   if state.is_none() {
      return;
   }
   let options = Options::load();
   if !options.keep_across_restarts {
      return;
   }
   let key = format!("{SAVED}{id}");
   let Some(text) = storage::get(&key) else {
      return;
   };
   let Some(rows) = Vec::<SavedRow>::parse(&text) else {
      return;
   };
   let oldest_kept = cutoff(&options);
   STATE.with_borrow_mut(|state| {
      for row in rows {
         if state.seen.contains_key(&row.id) || last_at_row(&row) < oldest_kept {
            continue;
         }
         if !row.changes.iter().all(|change| change.at > 0) {
            continue;
         }
         let snapshot = row.message.as_deref().and_then(sunbird::plugin::json::Value::parse);
         let bot = row.bot || snapshot.as_ref()
            .and_then(|value| value.get("author")?.get("bot")?.boolean())
            .unwrap_or(false);
         if excluded(&options, row.author, row.channel, row.guild, bot) {
            continue;
         }
         let message = row.message.filter(|_| {
            snapshot.is_some_and(|value| value.get("id").and_then(|id| id.unsigned()) == Some(row.id))
         });
         state.seen.insert(row.id, Entry {
            content: row.content,
            attachments: row.attachments,
            changes: row.changes,
            deleted_at: row.deleted_at,
            channel: row.channel,
            guild: row.guild,
            author: row.author,
            bot,
            message,
         });
      }
   });
}

fn read_account() {
   bind(current_user());
}

fn ensure_account() {
   if STATE.with_borrow(|state| state.account.is_none()) {
      read_account();
   }
}

fn clock(at: u64) -> String {
   let offset = i64::from(sunbird::plugin::host::local_offset(at).unwrap_or(0));
   let secs = u64::try_from(i64::try_from(at / 1000).unwrap_or(i64::MAX / 2) + offset).unwrap_or(0);
   let hour = (secs / 3600) % 24;
   let minute = (secs / 60) % 60;
   format!("{hour:02}:{minute:02}")
}

fn history_text(entry: &Entry) -> String {
   entry
      .changes
      .iter()
      .map(|change| {
         if change.removed {
            format!("Removed {} · {}", change.text, clock(change.at))
         } else {
            format!(
               "{} · edited {}",
               if change.text.is_empty() {
                  "(empty)"
               } else {
                  &change.text
               },
               clock(change.at)
            )
         }
      })
      .collect::<Vec<_>>()
      .join("\n")
}

fn mark_deleted(id: u64, channel: Option<u64>, guild: Option<u64>) -> bool {
   let options = Options::load();
   // Desktop draws the deleted mark on rows Phoenix loaded from its cache,
   // which never passed through this plugin, so it keeps those without an
   // author.
   let desktop = matches!(
      running_on(),
      Platform::Windows | Platform::Linux | Platform::Macos
   );
   let history = STATE.with_borrow_mut(|state| {
      let (author, bot, channel, guild) = match state.seen.get(&id) {
         Some(entry) => {
            (
               entry.author,
               entry.bot,
               channel.or(entry.channel),
               guild.or(entry.guild),
            )
         },
         None if desktop => (None, false, channel, guild),
         None => return None,
      };
      if own(&options, author, state.account) || excluded(&options, author, channel, guild, bot) {
         return None;
      }
      let entry = state.slot(id);
      entry.channel = channel;
      entry.guild = guild;
      entry.deleted_at.get_or_insert_with(now);
      Some(!entry.changes.is_empty())
   });
   let Some(history) = history else {
      return false;
   };
   // Invalidation requests a redraw without queuing a synthetic gateway update.
   DELETED.with_borrow(|decorator| {
      if let Some(decorator) = decorator.as_ref() {
         decorator.invalidate(Some(id));
      }
   });
   if history {
      HISTORY.with_borrow(|decorator| {
         if let Some(decorator) = decorator.as_ref() {
            decorator.invalidate(Some(id));
         }
      });
   }
   true
}

fn redraw(id: u64) {
   HISTORY.with_borrow(|decorator| {
      if let Some(decorator) = decorator.as_ref() {
         decorator.invalidate(Some(id));
      }
   });
   DELETED.with_borrow(|decorator| {
      if let Some(decorator) = decorator.as_ref() {
         decorator.invalidate(Some(id));
      }
   });
}

/// Forgets the history of `ids`. Kept deleted messages leave the chat too, through a delete
/// Discord's handler gets directly.
fn clear_history(ids: &[u64]) {
   let removed = STATE.with_borrow_mut(|state| {
      ids.iter()
         .filter_map(|id| state.seen.remove(id).map(|entry| (*id, entry)))
         .collect::<Vec<_>>()
   });
   for (id, entry) in &removed {
      PLAIN.with_borrow_mut(|plain| plain.remove(id));
      redraw(*id);
      if entry.deleted_at.is_none() {
         continue;
      }
      let Some(channel) = entry.channel else {
         continue;
      };
      let guild = entry
         .guild
         .map_or_else(String::new, |guild| format!(",\"guild_id\":\"{guild}\""));
      let payload = format!("{{\"id\":\"{id}\",\"channel_id\":\"{channel}\"{guild}}}");
      if enqueue(Event::MessageDelete.name(), &payload).is_err() {
         write(Level::Warn, "Could not remove a deleted message");
      }
   }
   if !removed.is_empty() {
      save();
   }
}

fn history_of(id: u64) -> Option<Entry> {
   STATE.with_borrow(|state| state.seen.get(&id).filter(|entry| has_history(entry)).cloned())
}

fn channel_history(channel: u64) -> Vec<u64> {
   STATE.with_borrow(|state| {
      state
         .seen
         .iter()
         .filter(|(_, entry)| entry.channel == Some(channel) && has_history(entry))
         .map(|(id, _)| *id)
         .collect()
   })
}

fn menu_row(label: &str, danger: bool) -> MessageAction {
   MessageAction {
      row:         Choice {
         label: label.to_owned(),
         icon: None,
         danger,
      },
      priority:    0,
      conditional: true,
      children:    Vec::new(),
   }
}

/// The rows of the "Message Logger" submenu on a message. They are fixed when the row is added,
/// so each blacklist row adds the id, or takes it back out when it is already there.
/// Server, user, channel: the original's order.
const MESSAGE_LOGGER_ROWS: [&str; 7] = [
   "Open Logs",
   "Open Logs For Server",
   "Open Logs For User",
   "Open Logs For Channel",
   "Blacklist Server",
   "Blacklist User",
   "Blacklist Channel",
];

/// The original's `LogsIcon`, a receipt.
const LOGS_ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill-rule="evenodd" clip-rule="evenodd" d="M21 21.93V2.07a1 1 0 0 0-1.27-.97l-2.5.7a3 3 0 0 1-1.46.04l-3.12-.7a3 3 0 0 0-1.3 0l-3.12.7a3 3 0 0 1-1.45-.04l-2.51-.7A1 1 0 0 0 3 2.07v19.86a1 1 0 0 0 1.27.97l2.5-.7a3 3 0 0 1 1.46-.04l3.12.7a3 3 0 0 0 1.3 0l3.12-.7a3 3 0 0 1 1.45.04l2.51.7a1 1 0 0 0 1.27-.97ZM7 8a1 1 0 0 1 1-1h8a1 1 0 1 1 0 2H8a1 1 0 0 1-1-1Zm1 3a1 1 0 0 0 0 2h8a1 1 0 1 0 0-2H8Zm-1 5a1 1 0 0 1 1-1h3a1 1 0 0 1 0 2H8a1 1 0 0 1-1-1Zm8-1a1 1 0 0 0 0 2h1a1 1 0 1 0 0-2h-1Z"/></svg>"#;

#[derive(Clone, Copy)]
enum IdKind {
   User,
   Channel,
   Server,
}

impl IdKind {
   fn of(target: MenuTarget) -> IdKind {
      match target {
         MenuTarget::User => IdKind::User,
         MenuTarget::Channel => IdKind::Channel,
         MenuTarget::Guild => IdKind::Server,
      }
   }

   fn name(self) -> &'static str {
      match self {
         IdKind::User => "User",
         IdKind::Channel => "Channel",
         IdKind::Server => "Server",
      }
   }

   /// The ignore list the original's blacklist maps to.
   fn key(self) -> &'static str {
      match self {
         IdKind::User => "ignoreUsers",
         IdKind::Channel => "ignoreChannels",
         IdKind::Server => "ignoreGuilds",
      }
   }

   fn list(self, options: &Options) -> String {
      match self {
         IdKind::User => options.ignore_users.clone(),
         IdKind::Channel => options.ignore_channels.clone(),
         IdKind::Server => options.ignore_guilds.clone(),
      }
   }

   /// The logs search that narrows to `id`, as the original's "Open Logs For".
   fn query(self, id: u64) -> String {
      match self {
         IdKind::User => format!("user:{id}"),
         IdKind::Channel => format!("channel:{id}"),
         IdKind::Server => format!("server:{id}"),
      }
   }
}

fn blacklisted(kind: IdKind, id: u64) -> bool {
   excluded_id(&kind.list(&Options::load()), Some(id))
}

/// Adds `id` to the matching ignore list, or takes it out when it is already there.
fn toggle_blacklist(kind: IdKind, id: u64) {
   use sunbird::plugin::settings::Value as SettingValue;

   let list = kind.list(&Options::load());
   let had = excluded_id(&list, Some(id));
   let wanted = id.to_string();
   let mut ids: Vec<&str> = list
      .split(|c: char| c == ',' || c.is_ascii_whitespace())
      .filter(|value| !value.is_empty() && *value != wanted)
      .collect();
   if !had {
      ids.push(&wanted);
   }
   if !sunbird::plugin::settings::set(kind.key(), &SettingValue::Text(ids.join(", "))) {
      toast("Couldn't change the blacklist");
      return;
   }
   if had {
      toast(&format!("Removed {} From Blacklist", kind.name()));
   } else {
      toast(&format!("Blacklisted {}", kind.name()));
   }
}

/// The submenu rows for a user, channel or server menu, saying what the blacklist row will do.
fn target_rows(target: MenuTarget, listed: bool) -> Vec<String> {
   let kind = IdKind::of(target);
   vec![
      "Open Logs".to_owned(),
      format!("Open Logs For {}", kind.name()),
      if listed {
         format!("Unblacklist {}", kind.name())
      } else {
         format!("Blacklist {}", kind.name())
      },
   ]
}

fn plain_rows(labels: Vec<String>) -> Vec<Choice> {
   labels
      .into_iter()
      .map(|label| Choice {
         label,
         icon: None,
         danger: false,
      })
      .collect()
}

/// The original's "Open Logs" button, top right of the channel header.
fn place_header(show: bool) {
   if !show {
      HEADER.set(None);
      return;
   }
   if HEADER.with_borrow(Option::is_some) {
      return;
   }
   let button = Node::create(
      Hook::HeaderLogs.into(),
      &Component::Button(Button {
         label:    "Open Logs".to_owned(),
         icon:     Some(Icon::Svg(LOGS_ICON.to_owned())),
         style:    ButtonStyle::Icon,
         active:   false,
         disabled: false,
      }),
   );
   let placed = button.map_err(|err| err.name().to_owned()).and_then(|button| {
      mount(Slot::HeaderActions.name(), &button)
         .map(|mounted| (button, mounted))
         .map_err(|err| err.name().to_owned())
   });
   match placed {
      Ok(placed) => HEADER.set(Some(placed)),
      Err(err) => write(Level::Info, &format!("no logs button in the header: {err}")),
   }
}

fn clear_saved() {
   let ids = STATE.with_borrow_mut(|state| {
      let mut ids = Vec::new();
      for (id, entry) in state.seen.iter() {
         if has_history(entry) {
            ids.push(*id);
         }
      }
      for id in &ids {
         state.seen.remove(id);
      }
      ids
   });
   for id in &ids {
      HISTORY.with_borrow(|decorator| {
         if let Some(decorator) = decorator.as_ref() {
            decorator.invalidate(Some(*id));
         }
      });
      DELETED.with_borrow(|decorator| {
         if let Some(decorator) = decorator.as_ref() {
            decorator.invalidate(Some(*id));
         }
      });
   }
   // `storage::delete` reports no disk failure, and `set` does.
   if let Some(account) = STATE.with_borrow(|state| state.account)
      && let Err(err) = storage::set(&format!("{SAVED}{account}"), "[]")
   {
      write(Level::Warn, &format!("clearing history: {err}"));
      toast("Couldn't clear the saved history");
      return;
   }
   toast("Cleared the saved history");
}

fn query_pairs(request: &DiscordRequest) -> Vec<(String, String)> {
   request.query.clone()
}

fn deleted_in(
   channel_id: u64,
   page: &[sunbird::plugin::json::Value],
   query: &[(String, String)],
) -> Vec<sunbird::plugin::json::Value> {
   let options = Options::load();
   if !options.keep_deleted {
      return Vec::new();
   }
   let limit = query
      .iter()
      .find(|(key, _)| key == "limit")
      .and_then(|(_, value)| value.parse::<usize>().ok())
      .unwrap_or(50);
   let full = page.len() >= limit;
   let span = page
      .iter()
      .filter_map(|message| message.get("id").and_then(|id| id.unsigned()))
      .collect::<Vec<_>>();
   let oldest = span.iter().copied().min();
   let newest = span.iter().copied().max();
   let before = query
      .iter()
      .find(|(key, _)| key == "before")
      .map(|(_, value)| value.clone());
   let after = query
      .iter()
      .find(|(key, _)| key == "after")
      .map(|(_, value)| value.clone());
   let around = query
      .iter()
      .find(|(key, _)| key == "around")
      .map(|(_, value)| value.clone());
   let mut low = if full { oldest } else { None };
   let mut high: Option<u64> = None;
   if let Some(after) = after {
      if let Ok(after) = after.parse::<u64>() {
         low = Some(after);
         high = if full { newest } else { None };
      }
   } else if let Some(before) = before {
      if let Ok(before) = before.parse::<u64>() {
         high = Some(before);
      }
   } else if around.is_some() {
      low = oldest;
      high = newest;
   }
   let shown = page
      .iter()
      .filter_map(|message| message.get("id").and_then(|id| id.unsigned()))
      .collect::<HashSet<_>>();
   STATE.with_borrow(|state| {
      state
         .seen
         .iter()
         .filter(|(id, entry)| {
            if entry.deleted_at.is_none() {
               return false;
            }
            if entry.channel != Some(channel_id) || excluded_entry(&options, entry, state.account) {
               return false;
            }
            if shown.contains(id) {
               return false;
            }
            let at = **id;
            (low.is_none() || at > low.unwrap()) && (high.is_none() || at < high.unwrap())
         })
         .filter_map(|(_, entry)| {
            entry
               .message
               .clone()
               .and_then(|text| sunbird::plugin::json::Value::parse(&text))
         })
         .collect()
   })
}

fn newest_first(
   a: &sunbird::plugin::json::Value,
   b: &sunbird::plugin::json::Value,
) -> std::cmp::Ordering {
   let a_id = a.get("id").and_then(|id| id.unsigned()).unwrap_or(0);
   let b_id = b.get("id").and_then(|id| id.unsigned()).unwrap_or(0);
   b_id.cmp(&a_id)
}

struct MessageLogger;

#[sunbird_sdk::plugin(
   grants: [rewrite, discord_write, http, files],
   description: "Keeps deleted messages and edit history",
   version: "0.4.6",
   author: "amaanq",
   tags: Hook,
   settings: Options,
)]
impl Plugin for MessageLogger {
   async fn init() -> Result<(), String> {
      let options = Options::load();
      if !options.keep_across_restarts {
         erase();
      }

      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let hooks = vec![
         intercept(Hook::Create.into(), Event::MessageCreate.name(), all)?,
         intercept(Hook::Update.into(), Event::MessageUpdate.name(), all)?,
         intercept(Hook::Delete.into(), Event::MessageDelete.name(), all)?,
         intercept(Hook::Bulk.into(), Event::MessageDeleteBulk.name(), all)?,
         subscribe(Hook::Ready.into(), Event::Ready.name(), all)?,
      ];
      let history = decorate(Hook::History.into(), Decoration::MessageContent.name(), 1)?;
      let deleted = decorate(Hook::Deleted.into(), Decoration::MessageContent.name(), 1)?;
      HISTORY.set(Some(history));
      DELETED.set(Some(deleted));

      let messages_get = intercept_responses(Hook::MessagesGet.into(), &Route {
         method:   Some(Method::Get),
         endpoint: Api::Messages.into(),
      });
      let delete_confirm = intercept_responses(Hook::DeleteConfirm.into(), &Route {
         method:   Some(Method::Delete),
         endpoint: Endpoint::Path(Pattern {
            prefix: "/channels/".to_owned(),
            suffix: None,
         }),
      });
      INTERCEPTORS.set(vec![messages_get, delete_confirm]);
      HOOKS.set(hooks);

      let mut actions = Vec::new();
      for (tag, label, danger) in [
         (Hook::ToggleHighlight, "Toggle Highlight", false),
         (Hook::ClearMessage, "Clear Message History", true),
      ] {
         match add_message_action(tag.into(), &menu_row(label, danger)) {
            Ok(action) => actions.push(action),
            Err(err) => write(Level::Info, &format!("no message menu row: {}", err.name())),
         }
      }
      match add_menu_action(
         Hook::ClearChannel.into(),
         MenuTarget::Channel,
         &menu_row("Clear Message Log", true),
      ) {
         Ok(action) => actions.push(action),
         Err(err) => write(Level::Info, &format!("no channel menu row: {}", err.name())),
      }
      let logger = |children: &[&str]| MessageAction {
         row:         Choice {
            label:  "Message Logger".to_owned(),
            icon:   None,
            danger: false,
         },
         priority:    0,
         conditional: false,
         children:    children
            .iter()
            .map(|label| Choice {
               label:  (*label).to_owned(),
               icon:   None,
               danger: false,
            })
            .collect(),
      };
      match add_message_action(Hook::LoggerMessage.into(), &logger(&MESSAGE_LOGGER_ROWS)) {
         Ok(action) => actions.push(action),
         Err(err) => write(Level::Info, &format!("no message logger submenu: {}", err.name())),
      }
      for (tag, target) in [
         (Hook::LoggerUser, MenuTarget::User),
         (Hook::LoggerChannel, MenuTarget::Channel),
         (Hook::LoggerGuild, MenuTarget::Guild),
      ] {
         let rows = target_rows(target, false);
         let labels: Vec<&str> = rows.iter().map(String::as_str).collect();
         match add_menu_action(tag.into(), target, &logger(&labels)) {
            Ok(action) => actions.push(action),
            Err(err) => write(Level::Info, &format!("no logger submenu: {}", err.name())),
         }
      }
      ACTIONS.set(actions);
      place_header(options.show_logs_button);

      define_settings();
      read_account();
      Ok(())
   }

   fn rewrite(tag: Hook, payload: &Payload) -> exports::sunbird::plugin::rewrite_handler::Verdict {
      use exports::sunbird::plugin::rewrite_handler::Verdict;
      ensure_account();
      match tag {
         Hook::Create => {
            let Some(message) = payload.message() else {
               return Verdict::Keep;
            };
            if !ignored(&Options::load(), &message) {
               remember(&message);
            }
            Verdict::Keep
         },
         Hook::Update => {
            let Some(message) = payload.message() else {
               return Verdict::Keep;
            };
            let Some(id) = message.id() else {
               return Verdict::Keep;
            };
            let Some(channel) = message.channel() else {
               return Verdict::Keep;
            };
            let Some(content) = message.content() else {
               return Verdict::Keep;
            };
            let options = Options::load();
            if ignored(&options, &message) {
               return Verdict::Keep;
            }
            let author = message.author().and_then(|author| author.id());
            let Some((old, author)) = STATE.with_borrow(|state| {
               let old = state.seen.get(&id);
               let author = author.or_else(|| old.and_then(|entry| entry.author));
               (!own(&options, author, state.account)).then(|| (old.cloned(), author))
            }) else {
               return Verdict::Keep;
            };
            // `own` already passed above.
            if old.as_ref().is_some_and(|entry| {
               excluded(&options, entry.author, entry.channel, entry.guild, entry.bot)
            }) {
               return Verdict::Keep;
            }
            let at = now();
            let mut removed = Vec::new();
            if let Some(old) = &old {
               let kept = message
                  .attachments()
                  .iter()
                  .filter_map(|attachment| attachment.id())
                  .collect::<HashSet<_>>();
               for attachment in &old.attachments {
                  if !kept.contains(&attachment.id) {
                     removed.push(attachment.clone());
                  }
               }
            }
            let mut changes = old
               .as_ref()
               .map(|entry| entry.changes.clone())
               .unwrap_or_default();
            let known = changes.len();
            if let Some(old) = &old
               && old.content != content
            {
               changes.push(Change {
                  text: old.content.clone(),
                  removed: false,
                  at,
               });
            }
            let keep_attachments = Options::load().keep_attachments;
            if !removed.is_empty() && keep_attachments {
               let original = old
                  .as_ref()
                  .and_then(|entry| entry.message.as_deref())
                  .and_then(sunbird::plugin::json::Value::parse)
                  .and_then(|value| value.get("attachments"))
                  .map(|value| value.items())
                  .unwrap_or_default();
               let value = payload.json();
               let mut attachments = value
                  .get("attachments")
                  .map(|value| value.items())
                  .unwrap_or_default();
               attachments.extend(original.into_iter().filter(|attachment| {
                  attachment
                     .get("id")
                     .and_then(|id| id.unsigned())
                     .is_some_and(|id| removed.iter().any(|gone| gone.id == id))
               }));
               value.set("attachments", &attachments.to_json());
               let _ = set_raw_json(payload, &value.to_text());
               changes.push(Change {
                  text: removed
                     .iter()
                     .map(|attachment| attachment.filename.clone())
                     .collect::<Vec<_>>()
                     .join(", "),
                  removed: true,
                  at,
               });
            }
            let changed = changes.len() != known;
            if changes.len() > CHANGES_LIMIT {
               changes.drain(..changes.len() - CHANGES_LIMIT);
            }
            STATE.with_borrow_mut(|state| {
               let entry = state.slot(id);
               entry.content = content;
               entry.attachments = message
                  .attachments()
                  .iter()
                  .filter_map(|attachment| {
                     Some(AttachmentData {
                        id:       attachment.id()?,
                        filename: attachment.filename().unwrap_or_default(),
                     })
                  })
                  .collect();
               entry.channel = Some(channel);
               entry.guild = message.guild().or(entry.guild);
               entry.author = author;
               if let Some(author) = message.author() {
                  entry.bot = author.bot();
               }
               entry.message = slim_json(&message, entry.message.as_deref());
               entry.changes = changes.clone();
            });
            if old.is_some() {
               HISTORY.with_borrow(|decorator| {
                  if let Some(decorator) = decorator.as_ref() {
                     decorator.invalidate(Some(id));
                  }
               });
            }
            if changed {
               save();
            }
            Verdict::Keep
         },
         Hook::Delete => {
            let Some(id) = payload.id() else {
               return Verdict::Keep;
            };
            if !Options::load().keep_deleted {
               return Verdict::Keep;
            }
            if mark_deleted(id, payload.channel(), payload.guild()) {
               save();
               Verdict::Drop
            } else {
               Verdict::Keep
            }
         },
         Hook::Bulk => {
            let bulk = payload.json();
            if !Options::load().keep_deleted {
               return Verdict::Keep;
            }
            let ids = bulk
               .get("ids")
               .map(|ids| ids.items())
               .unwrap_or_default()
               .iter()
               .filter_map(|id| id.unsigned())
               .collect::<Vec<_>>();
            let channel = bulk.get("channel_id").and_then(|id| id.unsigned());
            let guild = bulk.get("guild_id").and_then(|id| id.unsigned());
            let mut remaining = Vec::new();
            let mut marked = 0;
            for id in ids {
               if mark_deleted(id, channel, guild) {
                  marked += 1;
               } else {
                  remaining.push(id);
               }
            }
            if marked > 0 {
               save();
            }
            if remaining.is_empty() {
               return Verdict::Drop;
            }
            if marked > 0 {
               bulk.set("ids", &remaining.to_json());
               let _ = set_raw_json(payload, &bulk.to_text());
            }
            Verdict::Keep
         },
         _ => Verdict::Keep,
      }
   }

   async fn gateway_event(tag: Hook, _payload: &Payload) {
      if tag == Hook::Ready {
         read_account();
      }
   }

   fn render(tag: Hook, id: Snowflake) -> Option<Rendered> {
      bind(current_user());
      let options = Options::load();
      let entry = STATE.with_borrow(|state| {
         state
            .seen
            .get(&id)
            .filter(|entry| !excluded_entry(&options, entry, state.account))
            .cloned()
      })?;
      match tag {
         Hook::History => {
            if !options.keep_edits || entry.changes.is_empty() {
               return None;
            }
            let text = history_text(&entry);
            let plain = PLAIN.with_borrow(|plain| plain.contains(&id));
            Some(Rendered {
               pieces: vec![Piece {
                  text,
                  color: if entry.deleted_at.is_some() && !plain {
                     Some(RED)
                  } else {
                     None
                  },
                  icons: Vec::new(),
               }],
               tint:   None,
            })
         },
         Hook::Deleted => {
            let at = entry.deleted_at?;
            if PLAIN.with_borrow(|plain| plain.contains(&id)) {
               return None;
            }
            Some(Rendered {
               pieces: vec![Piece {
                  text:  format!("Deleted · {}", clock(at)),
                  color: Some(RED),
                  icons: Vec::new(),
               }],
               tint:   Some(RED),
            })
         },
         _ => None,
      }
   }

   async fn discord_rewrite_response(
      tag: Hook,
      request: DiscordRequest,
      status: u16,
      body: &Body,
   ) -> Option<Response> {
      ensure_account();
      match tag {
         Hook::MessagesGet => {
            if !(200..300).contains(&status) {
               return None;
            }
            let text = body.text()?;
            let list = sunbird::plugin::json::Value::parse(&text)?;
            if list.kind() != sunbird::plugin::json::Kind::Array {
               return None;
            }
            let options = Options::load();
            let mut refreshed = false;
            for message in body.messages() {
               if !ignored(&options, &message) {
                  refreshed |= remember(&message);
               }
            }
            if refreshed {
               save();
            }
            let page = list.items();
            if page.iter().any(|item| {
               item.get("id").and_then(|id| id.unsigned()).is_none()
                  || item.get("content").and_then(|content| content.text()).is_none()
            }) {
               return None;
            }
            let channel_id = request.channel.or_else(|| {
               request
                  .path
                  .split('?')
                  .next()
                  .and_then(|path| path.split('/').nth(2))
                  .and_then(|text| text.parse::<u64>().ok())
            })?;
            let kept = deleted_in(channel_id, &page, &query_pairs(&request));
            if kept.is_empty() {
               return None;
            }
            let mut merged = page;
            merged.extend(kept);
            merged.sort_by(newest_first);
            Some(Response {
               status,
               body: merged.to_json(),
            })
         },
         Hook::DeleteConfirm => {
            if !(200..300).contains(&status) || !Options::load().keep_deleted {
               return None;
            }
            let path = request.path.split('?').next().unwrap_or("");
            let parts = path.split('/').collect::<Vec<_>>();
            let channel_id = parts.get(2).and_then(|text| text.parse::<u64>().ok())?;
            let message_id = parts.get(4).and_then(|text| text.parse::<u64>().ok())?;
            if parts.len() != 5 {
               return None;
            }
            let message = STATE.with_borrow(|state| state.seen.get(&message_id).cloned())?;
            if message.channel != Some(channel_id)
               || message.message.is_none()
               || !mark_deleted(message_id, Some(channel_id), message.guild)
            {
               return None;
            }
            save();
            // Phoenix drops the message when it reads this 204, after the
            // handler returns, so the copy goes back once it has.
            defer(Hook::Restore.into(), message_id);
            None
         },
         _ => None,
      }
   }

   async fn deferred(tag: Hook, id: u64) {
      if !matches!(tag, Hook::Restore) {
         return;
      }
      sleep(RESTORE_DELAY_MS).await;
      let options = Options::load();
      if !options.keep_deleted {
         return;
      }
      let Some(restored) = STATE
         .with_borrow(|state| {
            let entry = state.seen.get(&id)?;
            (!excluded_entry(&options, entry, state.account))
               .then(|| entry.message.clone())
               .flatten()
         })
         .and_then(|message| sunbird::plugin::json::Value::parse(&message))
      else {
         return;
      };
      restored.set("nonce", "null");
      if enqueue(Event::MessageCreate.name(), &restored.to_text()).is_err() {
         write(Level::Warn, "Could not restore a deleted message");
      }
   }

   async fn setting_changed(key: OptionsKey, _settings: Options) {
      match key {
         OptionsKey::KeepAcrossRestarts => {
            if Options::load().keep_across_restarts {
               save();
            } else {
               erase();
            }
         },
         OptionsKey::DaysToKeep => save(),
         OptionsKey::ShowLogsButton => place_header(Options::load().show_logs_button),
         OptionsKey::IgnoreSelf
         | OptionsKey::IgnoreBots
         | OptionsKey::IgnoreUsers
         | OptionsKey::IgnoreChannels
         | OptionsKey::IgnoreGuilds => {
            for decorator in [&HISTORY, &DELETED] {
               decorator.with_borrow(|decorator| {
                  if let Some(decorator) = decorator.as_ref() {
                     decorator.invalidate(None);
                  }
               });
            }
         },
         _ => {},
      }
   }

   async fn setting_pressed(key: String) {
      match key.as_str() {
         "clearSaved" => clear_saved(),
         "openLogs" => logs::open(None),
         "exportLogs" => logs::export().await,
         _ => {},
      }
   }

   async fn ui_event(tag: Hook, event: ui_handler::Event, _place: Place) {
      if tag == Hook::HeaderLogs {
         if matches!(event, ui_handler::Event::Press) {
            logs::open(None);
         }
         return;
      }
      logs::event(tag, event).await;
   }

   fn action_visible(tag: Hook, message: &Message) -> bool {
      let Some(entry) = message.id().and_then(history_of) else {
         return false;
      };
      match tag {
         Hook::ToggleHighlight => entry.deleted_at.is_some(),
         Hook::ClearMessage => true,
         _ => false,
      }
   }

   async fn message_action(tag: Hook, child: Option<u32>, message: &Message) {
      let Some(id) = message.id() else {
         return;
      };
      match tag {
         Hook::ToggleHighlight => {
            PLAIN.with_borrow_mut(|plain| {
               if !plain.remove(&id) {
                  plain.insert(id);
               }
            });
            redraw(id);
         },
         Hook::ClearMessage => clear_history(&[id]),
         Hook::LoggerMessage => {
            let author = message.author().and_then(|author| author.id());
            let Some(child) = child.filter(|child| *child > 0) else {
               logs::open(None);
               return;
            };
            let picked = match child % 3 {
               1 => message.guild().map(|id| (IdKind::Server, id)),
               2 => author.map(|id| (IdKind::User, id)),
               _ => message.channel().map(|id| (IdKind::Channel, id)),
            };
            let Some((kind, target)) = picked else {
               toast(match child % 3 {
                  1 => "Not in a server",
                  2 => "Unknown author",
                  _ => "Unknown channel",
               });
               return;
            };
            if child >= 4 {
               toggle_blacklist(kind, target);
            } else {
               logs::open(Some(kind.query(target)));
            }
         },
         _ => {},
      }
   }

   fn menu_action_visible(tag: Hook, _target: MenuTarget, id: u64) -> bool {
      match tag {
         Hook::ClearChannel => !channel_history(id).is_empty(),
         Hook::LoggerUser | Hook::LoggerChannel | Hook::LoggerGuild => true,
         _ => false,
      }
   }

   fn menu_children(tag: Hook, target: MenuTarget, id: u64) -> Vec<Choice> {
      match tag {
         Hook::LoggerUser | Hook::LoggerChannel | Hook::LoggerGuild => {
            plain_rows(target_rows(target, blacklisted(IdKind::of(target), id)))
         },
         _ => Vec::new(),
      }
   }

   async fn menu_action(tag: Hook, child: Option<u32>, target: MenuTarget, id: u64) {
      match tag {
         Hook::ClearChannel => clear_history(&channel_history(id)),
         Hook::LoggerUser | Hook::LoggerChannel | Hook::LoggerGuild => {
            let kind = IdKind::of(target);
            match child {
               Some(1) => logs::open(Some(kind.query(id))),
               Some(2) => toggle_blacklist(kind, id),
               _ => logs::open(None),
            }
         },
         _ => {},
      }
   }
}

fn define_settings() {
   let options = Options::load();
   let _ = options;
   sunbird::plugin::settings::define(&[
      Spec {
         key:         "keepDeleted".to_owned(),
         title:       "Keep deleted messages".to_owned(),
         description: Some("Keep deleted messages, in red".to_owned()),
         kind:        Kind::Switch(SwitchSpec {
            default: true,
            holds:   None,
         }),
      },
      Spec {
         key:         "keepEdits".to_owned(),
         title:       "Keep edit history".to_owned(),
         description: Some("Show earlier versions under edited messages".to_owned()),
         kind:        Kind::Switch(SwitchSpec {
            default: true,
            holds:   None,
         }),
      },
      Spec {
         key:         "keepAttachments".to_owned(),
         title:       "Keep removed attachments".to_owned(),
         description: Some("Leave attachments an edit took off the message in place".to_owned()),
         kind:        Kind::Switch(SwitchSpec {
            default: true,
            holds:   None,
         }),
      },
      Spec {
         key:         "ignoreBots".to_owned(),
         title:       "Ignore bots".to_owned(),
         description: Some("Skip messages sent by bots".to_owned()),
         kind:        Kind::Switch(SwitchSpec {
            default: true,
            holds:   None,
         }),
      },
      Spec {
         key:         "ignoreSelf".to_owned(),
         title:       "Ignore my messages".to_owned(),
         description: Some("Skip edits and deletes of messages you sent".to_owned()),
         kind:        Kind::Switch(SwitchSpec {
            default: false,
            holds:   None,
         }),
      },
      Spec {
         key:         "ignoreUsers".to_owned(),
         title:       "Ignored users".to_owned(),
         description: Some("User IDs separated by commas or spaces".to_owned()),
         kind:        Kind::Text(String::new()),
      },
      Spec {
         key:         "ignoreChannels".to_owned(),
         title:       "Ignored channels".to_owned(),
         description: Some("Channel IDs separated by commas or spaces".to_owned()),
         kind:        Kind::Text(String::new()),
      },
      Spec {
         key:         "ignoreGuilds".to_owned(),
         title:       "Ignored servers".to_owned(),
         description: Some("Server IDs separated by commas or spaces".to_owned()),
         kind:        Kind::Text(String::new()),
      },
      Spec {
         key:         "keepAcrossRestarts".to_owned(),
         title:       "Keep history across restarts".to_owned(),
         description: Some(
            "Save deleted messages and edit history on this device. Turning it off erases what \
             was saved"
               .to_owned(),
         ),
         kind:        Kind::Switch(SwitchSpec {
            default: false,
            holds:   None,
         }),
      },
      Spec {
         key:         "daysToKeep".to_owned(),
         title:       "Days to keep saved history".to_owned(),
         description: Some("0 keeps it until newer history pushes it out".to_owned()),
         kind:        Kind::Number(30.0),
      },
      Spec {
         key:         "showLogsButton".to_owned(),
         title:       "Show logs button".to_owned(),
         description: Some("Show the Open Logs button in the top right of the channel header".to_owned()),
         kind:        Kind::Switch(SwitchSpec {
            default: true,
            holds:   None,
         }),
      },
      Spec {
         key:         "sortNewest".to_owned(),
         title:       "Sort newest first".to_owned(),
         description: Some("Sort logs by newest".to_owned()),
         kind:        Kind::Switch(SwitchSpec {
            default: true,
            holds:   None,
         }),
      },
      Spec {
         key:         "messagesToDisplayAtOnceInLogs".to_owned(),
         title:       "Logs shown at once".to_owned(),
         description: Some(
            "Number of messages to display at once in logs, and to load with Load More".to_owned(),
         ),
         kind:        Kind::Number(100.0),
      },
      Spec {
         key:         "openLogs".to_owned(),
         title:       "Open logs".to_owned(),
         description: Some("Browse and search every deleted and edited message".to_owned()),
         kind:        Kind::Button(None),
      },
      Spec {
         key:         "exportLogs".to_owned(),
         title:       "Export logs".to_owned(),
         description: Some("Save every logged message to a JSON file".to_owned()),
         kind:        Kind::Button(None),
      },
      Spec {
         key:         "clearSaved".to_owned(),
         title:       "Clear saved history".to_owned(),
         description: None,
         kind:        Kind::Button(None),
      },
   ]);
}
