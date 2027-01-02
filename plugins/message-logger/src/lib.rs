/// Plain text for hosts that cannot draw Discord markup themselves.
mod diff;
mod history;
mod import;
mod logs;
mod markup;
mod pictures;
mod rows;

use std::{
   cell::{
      Cell as Flag,
      RefCell,
   },
   collections::{
      HashMap,
      HashSet,
   },
};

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
   discord_write::{
      Write,
      WriteMethod,
      intercept_responses,
      send,
   },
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
      local_offset,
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
   },
   storage,
   stores::{
      Cell,
      sql,
   },
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::{
      Place,
      Platform,
      Snowflake,
   },
   ui::{
      Action,
      Align,
      Button,
      ButtonStyle,
      Choice,
      Component,
      Decorator,
      Dialog,
      DialogSize,
      Icon,
      MenuSide,
      MenuTarget,
      MessageAction,
      MessageFold,
      Mounted,
      Node,
      Piece,
      Rendered,
      SelectEntry,
      Space,
      Stack,
      Toggle,
      UiError,
      add_edited_click,
      add_menu_action,
      add_message_action,
      add_message_button,
      add_message_fold,
      current_place,
      decorate,
      mount,
      open_dialog,
      toast,
   },
};
use sunbird_sdk::{
   Api,
   Decoration,
   DecorationPart,
   DecorationParts,
   DecorationsOp,
   Detail,
   Event,
   MenuRow,
   MenusKind,
   MessageBodyKind,
   MessageBodyOp,
   NoticesOp,
   Run,
   SettingsPagesOp,
   Slot,
   Surface,
   ToastKind,
   toast_args,
};

/// Settings that show grayed out while another makes them do nothing.
const FIELDS: &str = r#"{"fields":{"separatedDiffs":{"off_while":{"key":"showEditDiffs","is":false}},"ignoreSelfEdits":{"off_while":{"key":"ignoreSelf","is":true}},"saveImages":{"off_while":{"key":"keepAcrossRestarts","is":false}}}}"#;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "deleteStyle",
      title = "Delete Style",
      description = "The style of deleted messages",
      default = DeleteStyle::Text
   )]
   delete_style:         DeleteStyle,
   #[setting(
      key = "keepDeleted",
      title = "Log Deletes",
      description = "Whether to log deleted messages",
      default = true
   )]
   keep_deleted:         bool,
   #[setting(
      key = "collapseDeleted",
      title = "Collapse Deleted",
      description = "Whether to collapse deleted messages, similar to blocked messages",
      default = false
   )]
   collapse_deleted:     bool,
   #[setting(
      key = "keepEdits",
      title = "Log Edits",
      description = "Whether to log edited messages",
      default = true
   )]
   keep_edits:           bool,
   #[setting(
      key = "keepAttachments",
      title = "Log Deleted Attachments",
      description = "Whether to log deleted attachments",
      default = true
   )]
   keep_attachments:     bool,
   #[setting(
      key = "inlineEdits",
      title = "Inline Edits",
      description = "Whether to display edit history as part of message content",
      default = true
   )]
   inline_edits:         bool,
   #[setting(
      key = "ignoreBots",
      title = "Ignore Bots",
      description = "Whether to ignore messages by bots",
      default = true
   )]
   ignore_bots:          bool,
   #[setting(
      key = "ignoreSelf",
      title = "Ignore Self",
      description = "Whether to ignore messages by yourself",
      default = false
   )]
   ignore_self:          bool,
   #[setting(
      key = "ignoreSelfEdits",
      title = "Ignore Self Edits",
      description = "Whether to ignore edits by yourself",
      default = false
   )]
   ignore_self_edits:    bool,
   #[setting(
      key = "ignoreUsers",
      title = "Ignore Users",
      description = "Comma-separated list of user IDs to ignore",
      default = "",
      multiline
   )]
   ignore_users:         String,
   #[setting(
      key = "ignoreChannels",
      title = "Ignore Channels",
      description = "Comma-separated list of channel IDs to ignore",
      default = "",
      multiline
   )]
   ignore_channels:      String,
   #[setting(
      key = "ignoreGuilds",
      title = "Ignore Guilds",
      description = "Comma-separated list of guild IDs to ignore",
      default = "",
      multiline
   )]
   ignore_guilds:        String,
   #[setting(
      key = "showEditDiffs",
      title = "Show Edit Diffs",
      description = "Show visual differences between edited message versions",
      default = false
   )]
   show_edit_diffs:      bool,
   #[setting(
      key = "separatedDiffs",
      title = "Separated Diffs",
      description = "Separate addition and removals in diffs for a more readable differential",
      default = false
   )]
   separated_diffs:      bool,
   #[setting(
      key = "blockSilent",
      title = "Block Silent Deletes",
      description = "When someone hides a message by replacing it with a placeholder, keep the \
                     original and mark it silently deleted",
      default = true
   )]
   block_silent:         bool,
   #[setting(
      key = "keepAcrossRestarts",
      title = "Save Messages",
      description = "Whether to save the deleted and edited messages. Turning it off erases what \
                     was saved.",
      default = false
   )]
   keep_across_restarts: bool,
   #[setting(
      key = "saveImages",
      title = "Save Images",
      description = "Save deleted attachments.",
      default = false
   )]
   save_images:          bool,
   #[setting(
      key = "sortNewest",
      title = "Sort Newest",
      description = "Sort logs by newest.",
      default = true
   )]
   sort_newest:          bool,
   #[setting(
      key = "ignoreWebhooks",
      title = "Ignore Webhooks",
      description = "Whether to ignore messages by webhooks",
      default = false
   )]
   ignore_webhooks:      bool,
   #[setting(
      key = "ignoreMutedGuilds",
      title = "Ignore Muted Guilds",
      description = "Messages in muted guilds will not be logged. Whitelisted users/channels in \
                     muted guilds will still be logged.",
      default = false
   )]
   ignore_muted_guilds:  bool,
   #[setting(
      key = "ignoreMutedCategories",
      title = "Ignore Muted Categories",
      description = "Messages in channels belonging to muted categories will not be logged. \
                     Whitelisted users/channels in muted guilds will still be logged.",
      default = false
   )]
   ignore_muted_groups:  bool,
   #[setting(
      key = "ignoreMutedChannels",
      title = "Ignore Muted Channels",
      description = "Messages in muted channels will not be logged. Whitelisted users/channels in \
                     muted guilds will still be logged.",
      default = false
   )]
   ignore_muted:         bool,
   #[setting(
      key = "alwaysLogDirectMessages",
      title = "Always Log Direct Messages",
      description = "Always log DMs",
      default = true
   )]
   always_dms:           bool,
   #[setting(
      key = "alwaysLogCurrentChannel",
      title = "Always Log Current Channel",
      description = "Always log current selected channel. Blacklisted channels/users will still be \
                     ignored.",
      default = true
   )]
   always_current:       bool,
   #[setting(
      key = "hideMessageFromMessageLoggers",
      title = "Hide Message From Message Loggers",
      description = "When enabled, a context menu button will be added to messages to allow you to \
                     delete messages without them being logged by other loggers. Might not be \
                     safe, use at your own risk.",
      default = false
   )]
   hide_from_loggers:    bool,
   #[setting(
      key = "showLogsButton",
      title = "Show Logs Button",
      description = "Toggle to whenever show the toolbox or not",
      default = true
   )]
   show_logs_button:     bool,
   #[setting(
      key = "ShowWhereMessageIsFrom",
      title = "Show Where Message Is From",
      description = "Show message channel/author name and server name",
      default = false
   )]
   show_from:            bool,
   #[setting(
      key = "messagesToDisplayAtOnceInLogs",
      title = "Messages To Display At Once In Logs",
      description = "Number of messages to display at once in logs & number of messages to load \
                     when loading more messages in logs.",
      default = 100.0
   )]
   logs_at_once:         f64,
   #[setting(
      key = "hideMessageFromMessageLoggersDeletedMessage",
      title = "Hide Message From Message Loggers Deleted Message",
      description = "The message content to replace the message with when using the hide message \
                     from message loggers feature.",
      default = "redacted eh"
   )]
   hidden_text:          String,
   #[setting(
      key = "messageLimit",
      title = "Message Limit",
      description = "Maximum number of messages to save. Older messages are deleted when the limit \
                     is reached. 0 means there is no limit",
      default = 0.0
   )]
   message_limit:        f64,
   #[setting(
      key = "daysToKeep",
      title = "Days To Keep",
      description = "Number of days to keep saved messages. 0 keeps them until you clear them",
      default = 30.0
   )]
   days_to_keep:         f64,
   #[setting(
      key = "attachmentSizeLimitInMegabytes",
      title = "Attachment Size Limit In Megabytes",
      description = "Maximum size of an attachment in megabytes to save. Attachments larger than \
                     this size will not be saved.",
      default = 12.0
   )]
   attachment_limit:     f64,
   #[setting(
      key = "attachmentFileExtensions",
      title = "Attachment File Extensions",
      description = "Comma separated list of file extensions to save. Attachments with file \
                     extensions not in this list will not be saved.",
      default = "png,jpg,jpeg,gif,webp,mp4,webm,mp3,ogg,wav"
   )]
   attachment_endings:   String,
   #[setting(
      key = "timeBasedCleanupMinutes",
      title = "Time Based Cleanup Minutes",
      description = "Automatically remove messages from servers that are older than this many \
                     minutes. Set to 0 to disable time-based cleanup.",
      default = 0.0
   )]
   cleanup_minutes:      f64,
   #[setting(
      key = "preserveCurrentChannel",
      title = "Preserve Current Channel",
      description = "When enabled, messages in your currently selected channel are not affected by \
                     time-based cleanup.",
      default = true
   )]
   preserve_current:     bool,
   #[setting(
      key = "whitelistedIds",
      title = "Whitelisted Ids",
      description = "Server, channel, or user IDs to always show in message log.",
      default = ""
   )]
   whitelisted:          String,
   #[setting(
      key = "clearLogsOnRestart",
      title = "Clear Logs On Restart",
      description = "Clear logs when Discord restarts.",
      default = false
   )]
   clear_on_restart:     bool,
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
   Names,
   ClearHistory,
   ToggleHighlight,
   ClearChat,
   Dms,
   Fill,
   DeletedText,
   Edits,
   Row,
   HistoryTabs,
   EditedClick,
   Toolbar,
   Media,
   LogsRoot,
   LogsStatic,
   LogsTabs,
   /// The tabs where they are buttons.
   LogsDeleted,
   LogsEdited,
   LogsGhost,
   LogsImport,
   LogsSearch,
   LogsSort,
   LogsMore,
   LogsLoad,
   LogsPictures,
   KeepPictures,
   Muted,
   LogsClearVisible,
   LogsClear,
   HeaderLogs,
   LoggerMessage,
   LoggerUser,
   LoggerChannel,
   LoggerGuild,
   Persist,
   Prune,
   EnableDiff,
   DisableDiff,
   LoggerRows,
   LoggerPressed,
   /// The nth row of the right-click menu on the nth log drawn.
   LogsRow(u32, u32),
}

impl Hook {
   const PLAIN: [Hook; 50] = [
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
      Hook::Names,
      Hook::ClearHistory,
      Hook::ToggleHighlight,
      Hook::ClearChat,
      Hook::Dms,
      Hook::Fill,
      Hook::DeletedText,
      Hook::Edits,
      Hook::Row,
      Hook::HistoryTabs,
      Hook::EditedClick,
      Hook::Toolbar,
      Hook::Media,
      Hook::LogsRoot,
      Hook::LogsStatic,
      Hook::LogsTabs,
      Hook::LogsDeleted,
      Hook::LogsEdited,
      Hook::LogsGhost,
      Hook::LogsImport,
      Hook::LogsSearch,
      Hook::LogsSort,
      Hook::LogsMore,
      Hook::LogsLoad,
      Hook::LogsPictures,
      Hook::KeepPictures,
      Hook::Muted,
      Hook::LogsClearVisible,
      Hook::LogsClear,
      Hook::HeaderLogs,
      Hook::LoggerMessage,
      Hook::LoggerUser,
      Hook::LoggerChannel,
      Hook::LoggerGuild,
      Hook::Persist,
      Hook::Prune,
      Hook::EnableDiff,
      Hook::DisableDiff,
      Hook::LoggerRows,
      Hook::LoggerPressed,
   ];
   /// Where the logs' row tags start, clear of the plain ones.
   const ROWS: u32 = 0x1000;
   /// Tags set aside for each log's menu.
   const ACTIONS: u32 = 16;
}

impl From<Hook> for u32 {
   fn from(tag: Hook) -> Self {
      match tag {
         Hook::LogsRow(log, action) => {
            Hook::ROWS.saturating_add(log.saturating_mul(Hook::ACTIONS).saturating_add(action))
         },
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
         let at = tag - Hook::ROWS;
         return Ok(Hook::LogsRow(at / Hook::ACTIONS, at % Hook::ACTIONS));
      }
      usize::try_from(tag)
         .ok()
         .and_then(|at| Hook::PLAIN.get(at).copied())
         .ok_or(tag)
   }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, sunbird_sdk::Choice)]
enum DeleteStyle {
   #[default]
   #[choice(value = "text", label = "Red text")]
   Text,
   #[choice(value = "overlay", label = "Red overlay")]
   Overlay,
}

const RED: u32 = 0xFFF23F43;
/// Vencord's overlay, Discord's red-430 at 15%.
const RED_OVERLAY: u32 = 0x26F0_4747;
const YELLOW: u32 = 0xFFF0B232;
const DISCORD_EPOCH: u64 = 1_420_070_400_000;
/// A send nonce is made at send time, so one older than this is an existing
/// message's id being reused to hide the message behind a placeholder. A
/// retry after a network failure is the one legitimate case, and 30 seconds
/// keeps those while catching every target that is not seconds old.
const NONCE_GRACE_MS: u64 = 30_000;
const LIMIT: usize = 8192;
const CHANGES_LIMIT: usize = 50;
const RESTORE_DELAY_MS: u32 = 300;
const SAVED: &str = "history:";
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
   /// Attachments an edit took off that are still shown, by id and by place.
   #[json(default)]
   gone:        Vec<u64>,
   deleted_at:  Option<u64>,
   #[json(default)]
   silent_at:   Option<u64>,
   channel:     Option<u64>,
   guild:       Option<u64>,
   author:      Option<u64>,
   #[json(default)]
   bot:         Option<bool>,
   message:     Option<String>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::new());
   static HOOKS: RefCell<Vec<Subscription>> = const { RefCell::new(Vec::new()) };
   static INTERCEPTORS: RefCell<Vec<sunbird::plugin::discord::Interceptor>> = const { RefCell::new(Vec::new()) };
   static HISTORY: RefCell<Option<Decorator>> = const { RefCell::new(None) };
   static DELETED: RefCell<Option<Decorator>> = const { RefCell::new(None) };
   static DELETED_TEXT: RefCell<Option<Decorator>> = const { RefCell::new(None) };
   /// Earlier versions above the content, where the client draws them.
   static EDITS: RefCell<Option<Decorator>> = const { RefCell::new(None) };
   /// The deleted overlay, where the client draws one.
   static ROW: RefCell<Option<Decorator>> = const { RefCell::new(None) };
   /// Hides Discord's own toolbar buttons over deleted messages, which none of
   /// them work on.
   static TOOLBAR: RefCell<Option<Decorator>> = const { RefCell::new(None) };
   /// Grays the pictures of deleted messages.
   static MEDIA: RefCell<Option<Decorator>> = const { RefCell::new(None) };
   /// Folds deleted messages into one row while the setting is on.
   static FOLD: RefCell<Option<MessageFold>> = const { RefCell::new(None) };
   /// Placeholder messages a silent replace created, which should disappear
   /// normally rather than being kept as deleted.
   static PLACEHOLDERS: RefCell<HashSet<u64>> = RefCell::new(HashSet::new());
   /// Messages the user replaced for other loggers, whose replacement is no
   /// silent delete to undo.
   static HIDDEN: RefCell<HashSet<u64>> = RefCell::new(HashSet::new());
   /// The category or parent channel of each channel in an ignored one.
   static PARENTS: RefCell<HashMap<u64, u64>> = RefCell::new(HashMap::new());
   static MENU: RefCell<Vec<Action>> = const { RefCell::new(Vec::new()) };
   /// Deleted messages shown without their highlight.
   static PLAIN: RefCell<HashSet<u64>> = RefCell::new(HashSet::new());
   /// Messages whose earlier versions show without what changed marked.
   static NO_DIFF: RefCell<HashSet<u64>> = RefCell::new(HashSet::new());
   static LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
   /// Holds the deleted messages the client was told of, and which those were.
   static KEPT: RefCell<Option<(Listener, Vec<u64>)>> = const { RefCell::new(None) };
   /// Each person's DM channel, for the Clear Message Log row on people.
   static DMS: RefCell<HashMap<u64, u64>> = RefCell::new(HashMap::new());
   static HEADER: RefCell<Option<(Node, Mounted)>> = const { RefCell::new(None) };
   static DIALOG: RefCell<Option<HistoryDialog>> = const { RefCell::new(None) };
   /// Clicks on Discord's own "(edited)" mark, which open the edit history.
   static EDITED_CLICK: RefCell<Option<Mounted>> = const { RefCell::new(None) };
   static NAMES: RefCell<Names> = RefCell::new(Names::default());
   static MUTED: RefCell<Muted> = RefCell::new(Muted::default());
   /// Whether the host draws Discord markup under messages, naming mentions
   /// and dating timestamps itself.
   static HOST_MARKUP: Flag<bool> = const { Flag::new(false) };
   /// Earlier versions can be drawn as markdown with their changes colored.
   static VERSIONS: Flag<bool> = const { Flag::new(false) };
}

/// The decoration whose text the host draws as Discord markup. Hosts from
/// before it refuse the name, and then this plugin draws plain text itself.
const MARKUP: &str = "message-content-markup";

/// Names for the mentions in edit history, read from Phoenix's cache once each.
#[derive(Default)]
struct Names {
   users:    HashMap<u64, String>,
   /// Server nicknames by server and user.
   nicks:    HashMap<(u64, u64), String>,
   channels: HashMap<u64, String>,
   roles:    HashMap<u64, String>,
   /// Mentions already looked up, by server (0 outside one), found or not.
   asked:    HashSet<(u64, markup::Mention)>,
}

/// Names kept before they are all dropped, so the maps stay bounded.
const NAMES_LIMIT: usize = 4096;

impl Names {
   fn len(&self) -> usize {
      self.users.len() + self.nicks.len() + self.channels.len() + self.roles.len()
   }
}

/// [`Names`] as seen from one server, where nicknames win like in Discord.
struct InGuild<'a> {
   names: &'a Names,
   guild: Option<u64>,
}

impl markup::Names for InGuild<'_> {
   fn user(&self, id: u64) -> Option<&str> {
      self
         .guild
         .and_then(|guild| self.names.nicks.get(&(guild, id)))
         .or_else(|| self.names.users.get(&id))
         .map(String::as_str)
   }

   fn channel(&self, id: u64) -> Option<&str> {
      self.names.channels.get(&id).map(String::as_str)
   }

   fn role(&self, id: u64) -> Option<&str> {
      self.names.roles.get(&id).map(String::as_str)
   }
}

struct IgnoredMeta {
   author:  Option<u64>,
   bot:     bool,
   webhook: bool,
}

struct State {
   seen:    HashMap<u64, Entry>,
   checked: HashSet<u64>,
   ignored: HashMap<u64, IgnoredMeta>,
   account: Option<u64>,
}

impl State {
   fn slot(&mut self, id: u64) -> &mut Entry {
      if !self.seen.contains_key(&id) && self.seen.len() >= LIMIT {
         self.evict();
      }
      self.seen.entry(id).or_default()
   }

   /// Keeps only author and bot flags for ignored messages so deletes do not
   /// drop `MESSAGE_DELETE` waiting for a store lookup that may miss.
   fn record_ignored(&mut self, message: &Message) {
      let Some(id) = message.id() else {
         return;
      };
      if self.seen.contains_key(&id) {
         return;
      }
      if !self.ignored.contains_key(&id) && self.ignored.len() >= LIMIT {
         let mut ids = self.ignored.keys().copied().collect::<Vec<_>>();
         ids.sort_unstable();
         for old in ids.into_iter().take(LIMIT / 8) {
            self.ignored.remove(&old);
         }
      }
      let user = message.author();
      self.ignored.insert(id, IgnoredMeta {
         author:  user.as_ref().and_then(|author| author.id()),
         bot:     user.is_some_and(|author| author.bot()),
         webhook: by_webhook(&message.json()),
      });
   }

   /// Drops the oldest eighth of the kept messages, those without history
   /// first. Desktop hands this plugin every signed-in account's messages, so
   /// the limit fills once per account faster, and a `HashMap`'s first key
   /// could be any message, one edited a moment ago or one with history.
   fn evict(&mut self) {
      let mut ids = self
         .seen
         .iter()
         .map(|(id, entry)| (has_history(entry), *id))
         .collect::<Vec<_>>();
      ids.sort_unstable();
      for (_, id) in ids.into_iter().take(LIMIT / 8) {
         self.checked.remove(&id);
         self.seen.remove(&id);
      }
   }

   fn new() -> State {
      State {
         seen:    HashMap::new(),
         checked: HashSet::new(),
         ignored: HashMap::new(),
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

fn desktop() -> bool {
   matches!(
      running_on(),
      Platform::Windows | Platform::Linux | Platform::Macos
   )
}

fn excluded(
   options: &Options,
   author: Option<u64>,
   channel: Option<u64>,
   guild: Option<u64>,
   bot: Option<bool>,
) -> bool {
   // The original's order: the person first, then the channel, then the server,
   // and for each the list of what is always logged before the list of what
   // never is.
   let always = &options.whitelisted;
   if excluded_id(always, author) {
      return false;
   }
   if options.always_dms && direct(channel) {
      return false;
   }
   if options.ignore_bots && bot == Some(true) {
      return true;
   }
   if excluded_id(&options.ignore_users, author) {
      return true;
   }
   if excluded_id(always, channel) {
      return false;
   }
   let parent = channel.and_then(|id| PARENTS.with_borrow(|parents| parents.get(&id).copied()));
   if excluded_id(&options.ignore_channels, channel)
      || excluded_id(&options.ignore_channels, parent)
   {
      return true;
   }
   !excluded_id(always, guild) && excluded_id(&options.ignore_guilds, guild)
}

/// Whether `channel` is a DM with one person.
fn direct(channel: Option<u64>) -> bool {
   channel.is_some_and(|channel| DMS.with_borrow(|dms| dms.values().any(|dm| *dm == channel)))
}

/// What the user has muted, for the settings that skip it. A message kept
/// before stays.
#[derive(Default)]
struct Muted {
   /// Each with the time its mute ends, in milliseconds.
   guilds:   HashMap<u64, u64>,
   channels: HashMap<u64, u64>,
   /// The channels in a muted category.
   grouped:  HashMap<u64, u64>,
}

/// Whether a webhook sent `message`.
fn by_webhook(message: &sunbird::plugin::json::Value) -> bool {
   message
      .get("webhook_id")
      .is_some_and(|id| id.unsigned().is_some())
}

/// Whether a mute skips the message, which it never does to one that pings the
/// user.
fn muted(
   options: &Options,
   author: Option<u64>,
   channel: Option<u64>,
   guild: Option<u64>,
   pings: impl FnOnce() -> bool,
) -> bool {
   if !(options.ignore_muted_guilds || options.ignore_muted_groups || options.ignore_muted) {
      return false;
   }
   let kept = [author, channel, guild]
      .into_iter()
      .any(|id| excluded_id(&options.whitelisted, id))
      || (options.always_dms && direct(channel))
      || (options.always_current && channel.is_some() && current_place().channel == channel);
   !kept
      && MUTED.with_borrow(|muted| {
         let at = now();
         let held = |muted: &HashMap<u64, u64>, id: Option<u64>| {
            id.and_then(|id| muted.get(&id)).is_some_and(|end| *end > at)
         };
         (options.ignore_muted_guilds && held(&muted.guilds, guild))
            || (options.ignore_muted_groups && held(&muted.grouped, channel))
            || (options.ignore_muted && held(&muted.channels, channel))
      })
      && !pings()
}

/// Reads which channels are in an ignored category or channel.
async fn learn_parents() {
   let options = Options::load();
   if options.ignore_channels.trim().is_empty() {
      PARENTS.with_borrow_mut(HashMap::clear);
      return;
   }
   let read = read_rows(
      "SELECT substr(k, -20), json_extract(CAST(v AS TEXT), '$.parent_id') || '' FROM channels \
       WHERE json_extract(CAST(v AS TEXT), '$.parent_id') IS NOT NULL"
         .to_owned(),
      Vec::new(),
   )
   .await;
   // After a failure what is known stays. Once the setting changed again, the
   // read for that one counts.
   let Some(read) = read.filter(|_| Options::load().ignore_channels == options.ignore_channels)
   else {
      return;
   };
   let found = read
      .iter()
      .filter_map(|row| {
         let parent = cell_text(row.get(1))?.parse().ok()?;
         excluded_id(&options.ignore_channels, Some(parent))
            .then_some((cell_text(row.first())?.parse().ok()?, parent))
      })
      .collect();
   PARENTS.set(found);
}

/// Reads what is muted, for good or until a time still to come.
async fn learn_muted() {
   const ACTIVE: &str = "json_extract(o.value, '$.muted') = 1 AND coalesce(json_extract(o.value, \
                         '$.mute_config.end_time'), '9') > strftime('%Y-%m-%dT%H:%M:%S', 'now')";
   let options = Options::load();
   if !(options.ignore_muted_guilds || options.ignore_muted_groups || options.ignore_muted) {
      return;
   }
   let account = STATE.with_borrow(|state| state.account);
   // An ID and when its mute ends, which is never for one without a time.
   let ends = |found: Vec<Vec<Cell>>| -> HashMap<u64, u64> {
      found
         .iter()
         .filter_map(|row| {
            let end = cell_text(row.get(1)).and_then(|end| import::time(&end));
            Some((cell_text(row.first())?.parse().ok()?, end.unwrap_or(u64::MAX)))
         })
         .collect()
   };
   let guilds = rows(
      format!(
         "SELECT k, json_extract(CAST(v AS TEXT), '$.mute_config.end_time') FROM \
          user_guild_settings WHERE {}",
         ACTIVE.replace("o.value", "CAST(v AS TEXT)")
      ),
      Vec::new(),
   )
   .await;
   let overrides = |column: &str| {
      format!(
         "SELECT json_extract(o.value, '$.channel_id'){column} FROM user_guild_settings s, \
          json_each(json_extract(CAST(s.v AS TEXT), '$.channel_overrides')) o WHERE {ACTIVE}"
      )
   };
   let channels = ends(
      rows(
         overrides(", json_extract(o.value, '$.mute_config.end_time')"),
         Vec::new(),
      )
      .await,
   );
   let parent = "json_extract(CAST(v AS TEXT), '$.parent_id') || ''";
   let grouped = rows(
      format!(
         "SELECT substr(k, -20), {parent} FROM channels WHERE {parent} IN ({})",
         overrides("")
      ),
      Vec::new(),
   )
   .await
   .iter()
   .filter_map(|row| {
      let group: u64 = cell_text(row.get(1))?.parse().ok()?;
      Some((cell_text(row.first())?.parse().ok()?, *channels.get(&group)?))
   })
   .collect();
   // Another account signed in meanwhile, which reads its own.
   if STATE.with_borrow(|state| state.account) != account {
      return;
   }
   MUTED.set(Muted {
      guilds: ends(guilds),
      channels,
      grouped,
   });
}

/// Whether the ignore settings hide a kept entry, checked each time one is
/// shown, restored or saved so turning a setting on applies to what is already
/// kept. Under `ignoreSelf` an entry with no author stays, since it may be
/// someone else's.
fn excluded_entry(options: &Options, entry: &Entry, account: Option<u64>) -> bool {
   (options.ignore_self && (account.is_none() || entry.author == account))
      || excluded(options, entry.author, entry.channel, entry.guild, entry.bot)
      || webhooks_out(options, entry.author, || {
         entry
            .message
            .as_deref()
            .and_then(sunbird::plugin::json::Value::parse)
            .is_some_and(|message| by_webhook(&message))
      })
}

/// Whether the webhook setting skips a message by `author`, where `webhook`
/// says if one sent it.
fn webhooks_out(options: &Options, author: Option<u64>, webhook: impl FnOnce() -> bool) -> bool {
   options.ignore_webhooks && !excluded_id(&options.whitelisted, author) && webhook()
}

fn ignored(options: &Options, message: &Message) -> bool {
   let author = message.author();
   message.flags().contains(MessageFlags::EPHEMERAL)
      || excluded(
         options,
         author.as_ref().and_then(|author| author.id()),
         message.channel(),
         message.guild(),
         Some(author.as_ref().is_some_and(|author| author.bot())),
      )
      || muted(
         options,
         author.as_ref().and_then(|author| author.id()),
         message.channel(),
         message.guild(),
         || {
            let text = message.content().unwrap_or_default();
            STATE.with_borrow(|state| state.account).is_some_and(|account| {
               logs::mentions(&text, account)
                  || message
                     .json()
                     .get("mention_everyone")
                     .and_then(|all| all.boolean())
                     .unwrap_or(false)
            })
         },
      )
      || webhooks_out(options, author.and_then(|author| author.id()), || {
         by_webhook(&message.json())
      })
}

/// Whether `ignoreSelf` skips `author`'s message. Until the account is known
/// it skips every message rather than guess.
fn own(options: &Options, author: Option<u64>, account: Option<u64>) -> bool {
   options.ignore_self
      && !matches!((author, account), (Some(author), Some(account)) if author != account)
}

/// The cached channel key has a zero guild prefix for DMs.
async fn channel_guild(channel: u64) -> Option<Option<u64>> {
   let rows = sql(
      "SELECT k FROM channels WHERE k LIKE ? LIMIT 1".to_owned(),
      vec![format!("%:{channel:020}")],
   )
   .await
   .inspect_err(|err| write(Level::Warn, &format!("reading channel {channel}: {err:?}")))
   .ok()?;
   let Cell::Text(key) = rows.rows.first()?.first()? else {
      return None;
   };
   let (guild, _) = key.split_once(':')?;
   let guild = guild.parse().ok()?;
   Some((guild != 0).then_some(guild))
}

/// Mentions stay, since Phoenix names mentioned users from them when it draws a
/// restored copy, and so does the replied-to message. `member` goes, since a
/// saved one would put stale roles and nicknames back into Phoenix's member
/// store.
const UNUSED_FIELDS: [&str; 10] = [
   "member",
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

/// A copy of the message without what a restore never draws, here and in the
/// message it replies to. `message.json()` is the live payload, so the fields
/// come off a parsed copy.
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
   copy.get("author")?.get("id")?.unsigned()?;
   let unused = UNUSED_FIELDS
      .iter()
      .chain(&UNUSED_AUTHOR_FIELDS)
      .map(|&key| key.to_owned())
      .collect::<Vec<_>>();
   copy.remove_deep(&unused, None);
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

/// Those of `gone` that are among `attachments`, by id and by place there.
fn still_gone(gone: &[u64], attachments: &[AttachmentData]) -> Vec<u64> {
   (0_u64..)
      .zip(attachments)
      .filter(|(_, attachment)| gone.contains(&attachment.id))
      .flat_map(|(place, attachment)| [attachment.id, place])
      .collect()
}

fn remember(message: &Message, options: &Options) -> bool {
   let (Some(id), Some(content), Some(snapshot)) =
      (message.id(), message.content(), slim_json(message, None))
   else {
      return false;
   };
   let user = message.author();
   let author = user.as_ref().and_then(|author| author.id());
   let mut moved = false;
   let logged = STATE.with_borrow_mut(|state| {
      if own(options, author, state.account) {
         state.record_ignored(message);
         return false;
      }
      state.ignored.remove(&id);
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
      let gone = still_gone(&entry.gone, &entry.attachments);
      moved = entry.gone != gone;
      entry.gone = gone;
      entry.channel = message.channel().or(entry.channel);
      entry.guild = message.guild().or(entry.guild);
      entry.author = author.or(entry.author);
      if let Some(user) = user {
         entry.bot = Some(user.bot());
      }
      entry.message = Some(snapshot);
      has_history(entry)
   });
   if moved {
      media_changed(id);
   }
   logged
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

fn message_nonce(message: &Message) -> Option<u64> {
   message.nonce()?.parse().ok()
}

/// Discord's default SilentDelete replacement: no visible text, only
/// formatting, sent silently.
fn placeholder(message: &Message) -> bool {
   message
      .flags()
      .contains(MessageFlags::SUPPRESS_NOTIFICATIONS)
      && message.attachments().is_empty()
      && message.sticker_items().is_empty()
      && message.content().is_some_and(|content| {
         content
            .chars()
            .all(|c| c.is_whitespace() || matches!(c, '*' | '_' | '~' | '`'))
      })
}

fn snowflake_at(id: u64) -> Option<u64> {
   let at = DISCORD_EPOCH.checked_add(id >> 22)?;
   // A sender's clock can be ahead of this one; a minute of slack still keeps
   // a random number from looking like a timestamp.
   (at <= now().saturating_add(60_000)).then_some(at)
}

/// Whether a nonce is too old to belong to the send carrying it. The known
/// message check below catches recent targets; this catches a target this
/// logger never saw, like one sent before it started.
fn stale_nonce(nonce: u64) -> bool {
   snowflake_at(nonce).is_some_and(|at| now().saturating_sub(at) > NONCE_GRACE_MS)
}

/// The message a send is trying to hide, when this logger still has it. An
/// ordinary send makes a fresh nonce, so one that is an existing message's id
/// by the same author in the same channel is the SilentDelete signal.
fn silent_original(channel: u64, nonce: u64, author: Option<u64>) -> Option<u64> {
   STATE.with_borrow(|state| {
      state
         .seen
         .get(&nonce)
         .filter(|entry| {
            entry.channel == Some(channel)
               && entry.message.is_some()
               && entry.deleted_at.is_none()
               && (entry.author.is_none() || author.is_none() || entry.author == author)
         })
         .map(|_| nonce)
   })
}

/// Marks `id` as hidden by a nonce-reusing send rather than a normal delete,
/// so its row stays with the original content and a distinct label.
fn mark_silent(id: u64, channel: Option<u64>) -> bool {
   let marked = STATE.with_borrow_mut(|state| {
      let Some(entry) = state.seen.get_mut(&id) else {
         return false;
      };
      if channel.is_some() && entry.channel != channel {
         return false;
      }
      if entry.deleted_at.is_some() || entry.message.is_none() {
         return false;
      }
      let at = now();
      entry.silent_at = Some(at);
      entry.deleted_at = Some(at);
      true
   });
   if marked {
      for decorator in [&HISTORY, &DELETED] {
         decorator.with_borrow(|decorator| {
            if let Some(decorator) = decorator.as_ref() {
               decorator.invalidate(Some(id));
            }
         });
      }
      refold();
      history::changed(id);
   }
   marked
}

fn cutoff(options: &Options) -> u64 {
   let days = if options.days_to_keep.is_finite() {
      options.days_to_keep.max(0.0).floor() as u64
   } else {
      30
   };
   if days > 0 {
      now().saturating_sub(days.saturating_mul(DAY))
   } else {
      0
   }
}

fn bind(id: Option<u64>) {
   let Some(id) = id else { return };
   let old = STATE.with_borrow(|state| state.account);
   if old == Some(id) {
      return;
   }
   if old.is_some() {
      history::switch_account();
      STATE.set(State::new());
      PLAIN.with_borrow_mut(HashSet::clear);
      NO_DIFF.with_borrow_mut(HashSet::clear);
      PLACEHOLDERS.with_borrow_mut(HashSet::clear);
      DMS.with_borrow_mut(HashMap::clear);
      MUTED.take();
      NAMES.set(Names::default());
      FOLD.take();
      DIALOG.take();
   }
   STATE.with_borrow_mut(|state| state.account = Some(id));
}

fn read_account() {
   bind(current_user());
}

fn ensure_account() {
   if STATE.with_borrow(|state| state.account.is_none()) {
      read_account();
   }
}

/// `at` moved to the device's local time.
fn local(at: u64) -> u64 {
   at.saturating_add_signed(i64::from(local_offset(at).unwrap_or(0)) * 1000)
}

fn clock(at: u64) -> String {
   let secs = local(at) / 1000;
   let hour = (secs / 3600) % 24;
   let minute = (secs / 60) % 60;
   format!("{hour:02}:{minute:02}")
}

/// One version in the edit history dialog.
struct Version {
   text:    String,
   /// Names attachments an edit took off, which no diff can mark.
   removed: bool,
}

/// The edit history dialog: the column the shown version goes in, that
/// version, and every version there is.
struct HistoryDialog {
   _dialog:  Mounted,
   column:   Node,
   shown:    Node,
   versions: Vec<Version>,
   at:       usize,
   /// Marks what changed between the shown version and the newest.
   diff:     bool,
   /// Marks only what the newest took out, as Separated Diffs has it.
   apart:    bool,
}

impl HistoryDialog {
   /// The version picked, with what the newest changed in it.
   fn runs(&self) -> Option<Vec<Run>> {
      let version = self.versions.get(self.at)?;
      let newest = self.versions.last()?;
      let marks = match (self.diff && !version.removed, self.apart) {
         (false, _) => Marks::Off,
         (true, false) => Marks::Together,
         (true, true) => Marks::Separate,
      };
      Some(marks.runs(&version.text, &newest.text).0)
   }

   fn redraw(&mut self) {
      let Some(runs) = self.runs() else {
         return;
      };
      let Ok(shown) = version_node(&runs) else {
         return;
      };
      self.column.remove(&self.shown);
      self.column.insert(&shown, None);
      self.shown = shown;
   }
}

/// A version of a message in its dialog, which phones draw without its colors.
fn version_node(runs: &[Run]) -> Result<Node, UiError> {
   let tag = Hook::HistoryTabs.into();
   Node::create_version_text(tag, &Run::list(runs)).or_else(|_| {
      let text = runs.iter().map(|run| run.text.as_str()).collect::<String>();
      Node::create_markup(tag, &text)
   })
}

/// Opens Vencord's Message Edit History on message `id`: a tab for each
/// version by when it was sent or edited, the newest picked.
fn show_history(id: u64) {
   let options = Options::load();
   if !options.keep_edits {
      return;
   }
   let Some(entry) = STATE.with_borrow(|state| {
      state
         .seen
         .get(&id)
         .filter(|entry| !excluded_entry(&options, entry, state.account))
         .cloned()
   }) else {
      return;
   };
   let mut since = (id >> 22) + DISCORD_EPOCH;
   let mut versions = Vec::new();
   for change in &entry.changes {
      if change.removed {
         versions.push((change.at, Version {
            text:    format!("Removed {}", escape(&change.text)),
            removed: true,
         }));
      } else {
         versions.push((since, Version {
            text:    change.text.clone(),
            removed: false,
         }));
         since = change.at;
      }
   }
   if versions.is_empty() {
      return;
   }
   versions.push((since, Version {
      text:    entry.content,
      removed: false,
   }));
   let newest = versions.len() - 1;
   let tabs = sunbird::plugin::ui::Select {
      entries:  versions
         .iter()
         .enumerate()
         .map(|(at, (time, _))| {
            SelectEntry {
               value: at.to_string(),
               label: rows::time(*time),
            }
         })
         .collect(),
      selected: Some(newest.to_string()),
   };
   let opened = (|| -> Result<HistoryDialog, UiError> {
      let tag = Hook::HistoryTabs.into();
      let column = Node::create(
         tag,
         &Component::Column(Stack {
            gap:   Space::Lg,
            align: Align::Stretch,
            wrap:  false,
         }),
      )?;
      let diff = Node::create(
         tag,
         &Component::Toggle(Toggle {
            label: "Show Diff".to_owned(),
            on:    options.show_edit_diffs,
         }),
      )?;
      let tabs = Node::create_tabs(tag, &tabs)?;
      let shown = version_node(&[Run::plain(&versions[newest].1.text)])?;
      column.insert(&diff, None);
      column.insert(&tabs, None);
      column.insert(&shown, None);
      // No buttons, so no Close: Vencord's has only the header's.
      let footer = Node::create(
         tag,
         &Component::Row(Stack {
            gap:   Space::None,
            align: Align::End,
            wrap:  false,
         }),
      )?;
      let dialog = open_dialog(
         &Dialog {
            title:    "Message Edit History".to_owned(),
            subtitle: None,
            size:     DialogSize::Large,
         },
         &column,
         Some(&footer),
      )?;
      Ok(HistoryDialog {
         _dialog: dialog,
         column,
         shown,
         versions: versions.into_iter().map(|(_, version)| version).collect(),
         at: newest,
         diff: options.show_edit_diffs,
         apart: options.separated_diffs,
      })
   })();
   match opened {
      Ok(dialog) => DIALOG.set(Some(dialog)),
      Err(err) => write(Level::Warn, &format!("edit history: {err:?}")),
   }
}

/// Shows version `at` in the open edit history.
fn pick_version(at: &str) {
   DIALOG.with_borrow_mut(|dialog| {
      let Some(dialog) = dialog.as_mut() else {
         return;
      };
      // The tabs draw the pick themselves.
      if let Ok(at) = at.parse::<usize>()
         && at < dialog.versions.len()
      {
         dialog.at = at;
         dialog.redraw();
      }
   });
}

/// The edit history's Show Diff switch.
fn show_diff(on: bool) {
   DIALOG.with_borrow_mut(|dialog| {
      if let Some(dialog) = dialog.as_mut() {
         dialog.diff = on;
         dialog.redraw();
      }
   });
}

/// `text` with Discord's markdown and token characters escaped, for names
/// shown as they are.
fn escape(text: &str) -> String {
   let mut out = String::with_capacity(text.len());
   for c in text.chars() {
      if "\\*_~|`<>[]#-:@".contains(c) {
         out.push('\\');
      }
      out.push(c);
   }
   out
}

/// `text` then `note`, on a line of its own after a heading, subtext or code
/// block, which would otherwise draw it in their style.
fn after(text: &str, note: &str) -> String {
   let last = text.lines().last().unwrap_or_default().trim();
   if last.starts_with('#') || last.starts_with("-# ") || last.ends_with("```") {
      format!("{text}\n{note}")
   } else {
      format!("{text} · {note}")
   }
}

/// Says more of the drawing `render` is about to return.
fn detail(detail: &Detail<'_>) {
   let _ = call(
      Surface::Decorations.name(),
      DecorationsOp::Detail.name(),
      &detail.json(),
   );
}

/// How earlier versions mark what the next one changed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Marks {
   Off,
   /// What was removed and added in one text.
   Together,
   /// The first version with what was removed since, then the message with what
   /// was added.
   Separate,
}

impl Marks {
   fn of(options: &Options, id: u64) -> Marks {
      match (diffs(options, id), options.separated_diffs) {
         (false, _) => Marks::Off,
         (true, false) => Marks::Together,
         (true, true) => Marks::Separate,
      }
   }

   /// The changes to show, each with the version it is compared to. Separate
   /// marks take in all edits at once, unless formatting keeps them out.
   fn changes(self, entry: &Entry) -> Vec<(&Change, &str)> {
      let first = entry.changes.iter().position(|change| !change.removed);
      let once = self == Marks::Separate
         && !markup::formatted(&entry.content)
         && first.is_some_and(|first| !markup::formatted(&entry.changes[first].text));
      entry
         .changes
         .iter()
         .enumerate()
         .filter(|(index, change)| !once || change.removed || Some(*index) == first)
         .map(|(index, change)| {
            let next = if once {
               entry.content.as_str()
            } else {
               following(entry, index)
            };
            (change, next)
         })
         .collect()
   }

   fn write(self, old: &str, new: &str) -> Option<String> {
      match self {
         Marks::Off => None,
         Marks::Together => diff::marked(old, new),
         Marks::Separate => diff::separated(old, new),
      }
   }

   /// The version `old` as runs with what `new` changed in it, and `new` with
   /// the same when it goes in the message rather than under `old`. Marks
   /// inside formatting would break it.
   fn runs(self, old: &str, new: &str) -> (Vec<Run>, Vec<Run>) {
      let plain = vec![Run::plain(old)];
      if self == Marks::Off
         || old == new
         || markup::formatted(old)
         || markup::formatted(new)
      {
         return (plain, Vec::new());
      }
      let parts = diff::parts(old, new);
      if self == Marks::Together {
         return (colored(parts), Vec::new());
      }
      let kept = diff::view(&parts, diff::Side::New);
      (
         if kept.is_empty() { plain } else { colored(kept) },
         colored(diff::view(&parts, diff::Side::Old)),
      )
   }
}

/// `parts` in Vencord's colors.
fn colored(parts: Vec<diff::Part>) -> Vec<Run> {
   parts
      .into_iter()
      .map(|(side, text)| {
         Run {
            text,
            color: match side {
               diff::Side::Both => None,
               diff::Side::Old => Some("#f47068"),
               diff::Side::New => Some("#85e89d"),
            },
         }
      })
      .collect()
}

/// The earlier versions of `entry` as runs, and the message's own text when
/// what was added is shown in it.
fn history_runs(entry: &Entry, marks: Marks) -> (Vec<Vec<Run>>, Vec<Run>) {
   let mut current = Vec::new();
   let versions = marks
      .changes(entry)
      .into_iter()
      .map(|(change, next)| {
         if change.removed {
            return vec![Run::plain(&format!("Removed {}", escape(&change.text)))];
         }
         let (mut runs, updated) = marks.runs(&change.text, next);
         if next == entry.content {
            if updated.iter().any(|run| run.color.is_some()) {
               current = updated;
            }
         } else if !updated.is_empty() {
            runs.push(Run::plain("\n"));
            runs.extend(updated);
         }
         runs
      })
      .collect();
   (versions, current)
}

/// Whether message `id`'s earlier versions mark what changed.
fn diffs(options: &Options, id: u64) -> bool {
   options.show_edit_diffs && !NO_DIFF.with_borrow(|off| off.contains(&id))
}

/// The version of the message after its change `at`.
fn following(entry: &Entry, at: usize) -> &str {
   entry
      .changes
      .iter()
      .skip(at + 1)
      .find(|change| !change.removed)
      .map_or(entry.content.as_str(), |change| change.text.as_str())
}

/// The edit history as Discord markup, each version with when it changed in
/// the reader's own time zone.
fn history_markup(entry: &Entry, marks: Marks) -> String {
   marks
      .changes(entry)
      .into_iter()
      .map(|(change, next)| {
         let at = change.at / 1000;
         if change.removed {
            format!("Removed {} · <t:{at}:t>", escape(&change.text))
         } else if change.text.trim().is_empty() {
            format!("(empty) · edited <t:{at}:t>")
         } else {
            // Marks inside formatting would break it.
            let marked = (!markup::formatted(&change.text) && !markup::formatted(next))
               .then(|| marks.write(&change.text, next))
               .flatten();
            after(
               marked.as_deref().unwrap_or(&change.text),
               &format!("edited <t:{at}:t>"),
            )
         }
      })
      .collect::<Vec<_>>()
      .join("\n")
}

/// The earlier version `change` in plain text, with what is different in `next`
/// marked as `marks` says.
fn version_text(
   change: &Change,
   next: &str,
   names: &impl markup::Names,
   at: u64,
   marks: Marks,
) -> String {
   let text = markup::plain(&change.text, names, at);
   if marks == Marks::Off || markup::formatted(&change.text) || markup::formatted(next) {
      return text;
   }
   let next = markup::plain(next, names, at);
   marks.write(&text, &next).unwrap_or(text)
}

fn history_text(entry: &Entry, names: &impl markup::Names, marks: Marks) -> String {
   let at = now();
   marks
      .changes(entry)
      .into_iter()
      .map(|(change, next)| {
         if change.removed {
            format!("Removed {} · {}", change.text, clock(change.at))
         } else {
            let text = version_text(change, next, names, at, marks);
            format!(
               "{} · edited {}",
               if text.trim().is_empty() {
                  "(empty)"
               } else {
                  &text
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
   let marked = STATE.with_borrow_mut(|state| {
      let (author, bot, webhook) = match (state.seen.get(&id), state.ignored.get(&id)) {
         (Some(entry), _) => {
            let webhook = webhooks_out(&options, entry.author, || {
               entry
                  .message
                  .as_deref()
                  .and_then(sunbird::plugin::json::Value::parse)
                  .is_some_and(|message| by_webhook(&message))
            });
            (entry.author, entry.bot, webhook)
         },
         (None, Some(meta)) => {
            let webhook = webhooks_out(&options, meta.author, || meta.webhook);
            (meta.author, Some(meta.bot), webhook)
         },
         (None, None) => (None, None, false),
      };
      let (channel, guild, has_author, copy) = match state.seen.get(&id) {
         Some(entry) => {
            (
               channel.or(entry.channel),
               guild.or(entry.guild),
               entry.author.is_some(),
               entry.message.is_some() && entry.author.is_some(),
            )
         },
         None => {
            (channel, guild, state.ignored.contains_key(&id), false)
         },
      };
      // Without a known author it stays unknown until `fill_deleted` reads
      // the message from Phoenix's store, which settles the other filters.
      let skipped = webhook
         || muted(&options, author, channel, guild, || {
            state
               .seen
               .get(&id)
               .is_some_and(|entry| logs::pings(entry, state.account))
         })
         || if has_author {
         own(&options, author, state.account) || excluded(&options, author, channel, guild, bot)
      } else {
         excluded(&options, None, channel, guild, None)
      };
      state.ignored.remove(&id);
      if skipped {
         return None;
      }
      let entry = state.slot(id);
      entry.channel = channel;
      entry.guild = guild;
      entry.deleted_at.get_or_insert_with(now);
      Some((!entry.changes.is_empty(), copy, channel, guild))
   });
   let Some((history, copy, channel, guild)) = marked else {
      return false;
   };
   learn_dm(channel, guild);
   // Invalidation requests a redraw without queuing a synthetic gateway update.
   for decorator in [&DELETED, &DELETED_TEXT, &ROW, &MEDIA] {
      decorator.with_borrow(|decorator| {
         if let Some(decorator) = decorator.as_ref() {
            decorator.invalidate(Some(id));
         }
      });
   }
   if history {
      history_changed(id);
   }
   history::changed(id);
   if !copy {
      defer(Hook::Fill.into(), id);
   }
   if options.save_images {
      defer(Hook::KeepPictures.into(), id);
   }
   true
}

/// A message as Phoenix keeps it in its store, under `{channel}:{id}` with
/// both zero-padded to 20 digits. Phoenix draws rows it loaded from there
/// without them passing through this plugin.
async fn cached(id: u64, channel: Option<u64>) -> Option<Entry> {
   let (query, key) = match channel {
      Some(channel) => {
         (
            "SELECT CAST(v AS TEXT) FROM messages WHERE k = ? LIMIT 1",
            format!("{channel:020}:{id:020}"),
         )
      },
      None => {
         (
            "SELECT CAST(v AS TEXT) FROM messages WHERE k = (SELECT k FROM messages WHERE k GLOB \
             ? LIMIT 1)",
            format!("*:{id:020}"),
         )
      },
   };
   let rows = sql(query.to_owned(), vec![key])
      .await
      .inspect_err(|err| write(Level::Warn, &format!("reading message {id}: {err:?}")))
      .ok()?;
   rows
      .rows
      .first()
      .and_then(|row| cell_text(row.first()))
      .and_then(|text| entry_from_json(id, &text))
}

/// What [`remember`] keeps of a message, from its JSON.
fn entry_from_json(id: u64, text: &str) -> Option<Entry> {
   let copy = sunbird::plugin::json::Value::parse(text)?;
   if copy.get("id")?.unsigned()? != id {
      return None;
   }
   copy.get("timestamp")?.text()?;
   let author = copy.get("author")?;
   let attachments = copy
      .get("attachments")
      .map(|attachments| attachments.items())
      .unwrap_or_default()
      .iter()
      .filter_map(|attachment| {
         Some(AttachmentData {
            id:       attachment.get("id")?.unsigned()?,
            filename: attachment
               .get("filename")
               .and_then(|name| name.text())
               .unwrap_or_default(),
         })
      })
      .collect();
   let unused = UNUSED_FIELDS
      .iter()
      .chain(&UNUSED_AUTHOR_FIELDS)
      .map(|&key| key.to_owned())
      .collect::<Vec<_>>();
   let entry = Entry {
      content: copy
         .get("content")
         .and_then(|content| content.text())
         .unwrap_or_default(),
      attachments,
      changes: Vec::new(),
      gone: Vec::new(),
      deleted_at: None,
      silent_at: None,
      channel: copy.get("channel_id").and_then(|id| id.unsigned()),
      guild: copy.get("guild_id").and_then(|id| id.unsigned()),
      author: Some(author.get("id")?.unsigned()?),
      bot: Some(
         author
            .get("bot")
            .and_then(|bot| bot.boolean())
            .unwrap_or(false),
      ),
      message: None,
   };
   copy.remove_deep(&unused, None);
   Some(Entry {
      message: Some(copy.to_text()),
      ..entry
   })
}

/// Gives message `id` the copy Phoenix's store holds when this plugin has
/// none. Returns whether it has one now.
async fn fill(id: u64, channel: Option<u64>) -> bool {
   if STATE.with_borrow(|state| {
      state
         .seen
         .get(&id)
         .is_some_and(|entry| entry.message.is_some())
   }) {
      return true;
   }
   let Some(found) = cached(id, channel).await else {
      return false;
   };
   STATE.with_borrow_mut(|state| {
      let entry = state.slot(id);
      if entry.message.is_some() {
         return;
      }
      entry.content = found.content;
      entry.attachments = found.attachments;
      entry.channel = entry.channel.or(found.channel);
      entry.guild = entry.guild.or(found.guild);
      entry.author = found.author;
      entry.bot = found.bot;
      entry.message = found.message;
   });
   true
}

/// Reads a message deleted before this plugin saw it from Phoenix's store,
/// then keeps it or lets the delete through as the ignore settings say.
async fn fill_deleted(id: u64) {
   let Some(channel) = STATE.with_borrow(|state| {
      state
         .seen
         .get(&id)
         .filter(|entry| entry.deleted_at.is_some())
         .map(|entry| entry.channel)
   }) else {
      return;
   };
   let filled = fill(id, channel).await;
   let options = Options::load();
   let kept = STATE.with_borrow(|state| {
      state.seen.get(&id).is_some_and(|entry| {
         entry.deleted_at.is_some() && !excluded_entry(&options, entry, state.account)
      })
   });
   // Desktop still draws the deleted mark on a row it has no copy of, but
   // under `ignoreSelf` that row may be your own. Phones need the copy.
   if !kept || (!filled && (!desktop() || options.ignore_self)) {
      forget(id);
   } else {
      redraw(id);
   }
   history::changed(id);
}

/// Takes back a deleted mark when a delete this client started did not reach
/// the server.
fn unmark_deleted(id: u64) {
   let unmarked = STATE.with_borrow_mut(|state| {
      state.seen.get_mut(&id).is_some_and(|entry| {
         let was = entry.deleted_at.take().is_some();
         if was {
            entry.silent_at = None;
         }
         was
      })
   });
   if !unmarked {
      return;
   }
   redraw(id);
   history::changed(id);
}

/// Asks again for the history drawn on `id`.
fn history_changed(id: u64) {
   for decorator in [&HISTORY, &EDITS] {
      decorator.with_borrow(|decorator| {
         if let Some(decorator) = decorator.as_ref() {
            decorator.invalidate(Some(id));
         }
      });
   }
}

fn media_changed(id: u64) {
   MEDIA.with_borrow(|media| {
      if let Some(media) = media {
         media.invalidate(Some(id));
      }
   });
}

/// Tells the client which messages in the chat are deleted, for other plugins.
fn mark_kept(options: &Options) {
   if KEPT.with_borrow(Option::is_none) {
      return;
   }
   let ids = STATE.with_borrow(|state| {
      let mut ids = state
         .seen
         .iter()
         .filter(|(_, entry)| {
            entry.deleted_at.is_some() && !excluded_entry(options, entry, state.account)
         })
         .map(|(id, _)| *id)
         .collect::<Vec<_>>();
      ids.sort_unstable();
      ids
   });
   KEPT.with_borrow_mut(|kept| {
      let Some((_, told)) = kept.as_mut().filter(|(_, told)| *told != ids) else {
         return;
      };
      let list = ids
         .iter()
         .map(|id| format!("\"{id}\""))
         .collect::<Vec<_>>()
         .join(",");
      let _ = call(
         Surface::MessageBody.name(),
         MessageBodyOp::MarkDeleted.name(),
         &format!(r#"{{"ids":[{list}]}}"#),
      );
      *told = ids;
   });
}

/// Folds the messages shown as deleted, or none while the setting is off.
fn refold() {
   let options = Options::load();
   mark_kept(&options);
   if !options.collapse_deleted {
      FOLD.take();
      return;
   }
   let deleted = STATE.with_borrow(|state| {
      state
         .seen
         .iter()
         .filter(|(_, entry)| {
            entry.deleted_at.is_some() && !excluded_entry(&options, entry, state.account)
         })
         .map(|(id, _)| *id)
         .collect::<Vec<_>>()
   });
   FOLD.with_borrow_mut(|fold| {
      if fold.is_none() {
         *fold = add_message_fold("{count} deleted message", "{count} deleted messages").ok();
      }
      if let Some(fold) = fold {
         fold.update(&deleted);
      }
   });
}

/// Redraws message `id`, or every message.
fn redraw(id: impl Into<Option<u64>>) {
   let id = id.into();
   refold();
   for decorator in [
      &HISTORY,
      &EDITS,
      &DELETED,
      &DELETED_TEXT,
      &ROW,
      &TOOLBAR,
      &MEDIA,
   ] {
      decorator.with_borrow(|decorator| {
         if let Some(decorator) = decorator.as_ref() {
            decorator.invalidate(id);
         }
      });
   }
}

/// Takes a kept copy of a deleted message out of Phoenix's store. The plugin
/// dropped the delete that would have done it, and a queued one reaches no
/// plugin, so it is not kept again.
fn take_down(id: u64, channel: Option<u64>, guild: Option<u64>) -> bool {
   let Some(channel) = channel else {
      return false;
   };
   let guild = guild.map_or_else(String::new, |guild| format!(r#","guild_id":"{guild}""#));
   let delete = format!(r#"{{"id":"{id}","channel_id":"{channel}"{guild}}}"#);
   let queued = enqueue(Event::MessageDelete.name(), &delete).is_ok();
   if !queued {
      write(Level::Warn, "Could not take down a kept message");
   }
   queued
}

/// What [`forget`] found for a message.
enum Forgotten {
   Nothing,
   /// Still on the server, so its text stays for the next edit to be logged
   /// against.
   Live,
   Deleted {
      channel: Option<u64>,
      guild:   Option<u64>,
   },
}

/// Drops message `id`'s deleted mark and edit history from memory and its
/// drawings. The caller saves.
fn forget(id: u64) -> Forgotten {
   let forgotten = STATE.with_borrow_mut(|state| {
      let Some(entry) = state.seen.get_mut(&id).filter(|entry| has_history(entry)) else {
         return Forgotten::Nothing;
      };
      if entry.deleted_at.is_none() {
         entry.changes.clear();
         return Forgotten::Live;
      }
      let (channel, guild) = (entry.channel, entry.guild);
      state.seen.remove(&id);
      state.checked.insert(id);
      Forgotten::Deleted { channel, guild }
   });
   match forgotten {
      Forgotten::Nothing => {},
      Forgotten::Live => redraw(id),
      Forgotten::Deleted { channel, guild } => {
         if take_down(id, channel, guild) {
            refold();
         } else {
            redraw(id);
         }
      },
   }
   forgotten
}

fn remove(id: u64) {
   if !matches!(forget(id), Forgotten::Nothing) {
      history::changed(id);
   }
}

/// Drops the history of `ids`, and kept deleted messages from the chat with it.
fn clear_history(ids: &[u64]) {
   for id in ids {
      forget(*id);
   }
   history::clear_rows(ids);
}

/// The rows of the plain "Message Logger" submenu on a message. They are fixed when
/// the row is added, so each list row adds the id, or takes it back out when it
/// is already there. Server, user, channel: the original's order.
const MESSAGE_LOGGER_ROWS: [&str; 11] = [
   "Open Logs",
   "Open Logs For Server",
   "Open Logs For User",
   "Open Logs For Channel",
   "Blacklist Server",
   "Whitelist Server",
   "Blacklist User",
   "Whitelist User",
   "Blacklist Channel",
   "Whitelist Channel",
   "Remove Message History (Permanent)",
];

/// The original's `HistoryIcon`, a clock turning back.
const HISTORY_ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"><path d="M5.63606 18.3639C9.15077 21.8786 14.8493 21.8786 18.364 18.3639C21.8787 14.8492 21.8787 9.1507 18.364 5.63598C14.8493 2.12126 9.15077 2.12126 5.63606 5.63598C3.87757 7.39447 2.99889 9.6996 3.00002 12.0044L3 13.9999"/><path d="M1 11.9999L3 13.9999L5 11.9999"/><path d="M11 7.99994L11 12.9999L16 12.9999"/></svg>"#;

/// The history icon, which phones draw only by a name of their own.
fn history_icon() -> Icon {
   if desktop() {
      Icon::Svg(HISTORY_ICON.to_owned())
   } else {
      Icon::Mana("Clock".to_owned())
   }
}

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

/// The original's two lists: what is never logged, which here is one for each
/// kind of id, and what always is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Listed {
   Black,
   White,
}

impl Listed {
   const fn name(self) -> &'static str {
      match self {
         Listed::Black => "Blacklist",
         Listed::White => "Whitelist",
      }
   }

   const fn other(self) -> Listed {
      match self {
         Listed::Black => Listed::White,
         Listed::White => Listed::Black,
      }
   }

   fn key(self, kind: IdKind) -> &'static str {
      match self {
         Listed::Black => kind.key(),
         Listed::White => "whitelistedIds",
      }
   }

   fn ids(self, kind: IdKind, options: &Options) -> String {
      match self {
         Listed::Black => kind.list(options),
         Listed::White => options.whitelisted.clone(),
      }
   }

   fn has(self, kind: IdKind, id: u64, options: &Options) -> bool {
      excluded_id(&self.ids(kind, options), Some(id))
   }

   /// Puts `id` on the list or takes it off. Returns whether the setting took
   /// it.
   fn set(self, kind: IdKind, id: u64, on: bool) -> bool {
      use sunbird::plugin::settings::Value as SettingValue;

      let list = self.ids(kind, &Options::load());
      let wanted = id.to_string();
      let mut ids: Vec<&str> = list
         .split(|c: char| c == ',' || c.is_ascii_whitespace())
         .filter(|value| !value.is_empty() && *value != wanted)
         .collect();
      if on {
         ids.push(&wanted);
      }
      sunbird::plugin::settings::set(self.key(kind), &SettingValue::Text(ids.join(", ")))
   }
}

/// Adds `id` to `list`, taking it off the other, or takes it out when it is
/// already there.
fn toggle_listed(list: Listed, kind: IdKind, id: u64) {
   let options = Options::load();
   let had = list.has(kind, id, &options);
   let other = list.other();
   let moved = other.has(kind, id, &options);
   if !had && moved && !other.set(kind, id, false) {
      toast(&format!(
         "Couldn't change the {}",
         other.name().to_lowercase()
      ));
      return;
   }
   if !list.set(kind, id, !had) {
      // Back where it was, rather than on neither list.
      if !had && moved {
         let _ = other.set(kind, id, true);
      }
      toast(&format!(
         "Couldn't change the {}",
         list.name().to_lowercase()
      ));
   }
}

/// The label of the row that puts `id` on `list` or takes it off, saying which.
fn list_label(list: Listed, kind: IdKind, id: Option<u64>, options: &Options) -> String {
   let on = |list: Listed| id.is_some_and(|id| list.has(kind, id, options));
   if on(list.other()) {
      format!("Move {} to {}", kind.name(), list.name())
   } else if on(list) {
      format!("Remove {} From {}", kind.name(), list.name())
   } else {
      format!("{} {}", list.name(), kind.name())
   }
}

/// The submenu rows for a user, channel or server menu.
fn target_rows(target: MenuTarget, id: Option<u64>) -> Vec<String> {
   let kind = IdKind::of(target);
   let options = Options::load();
   vec![
      "Open Logs".to_owned(),
      format!("Open Logs For {}", kind.name()),
      list_label(Listed::Black, kind, id, &options),
      list_label(Listed::White, kind, id, &options),
   ]
}

/// The "Message Logger" row's id on the `menus` surface, and its fixed
/// children's.
const LOGGER_ROW: &str = "message-logger";
/// Discord's rows that act on a message that is still there, the first section
/// of web's menu, which a deleted one goes without.
const FIRST_ROWS: [&str; 12] = [
   "add-reaction",
   "reactions",
   "edit",
   "reply",
   "forward",
   "thread",
   "pin",
   "publish",
   "bookmark",
   "reminder",
   "apps",
   "resend",
];
const OPEN_LOGS: &str = "open-logs";
const REMOVE_MESSAGE: &str = "remove-message";
const HIDE_MESSAGE: &str = "hide-from-message-loggers";

/// What a row of the submenu does to one of the ids the menu is on.
#[derive(Clone, Copy)]
enum LoggerPick {
   Open,
   List(Listed),
}

impl LoggerPick {
   fn row(self, kind: IdKind) -> String {
      match self {
         LoggerPick::Open => format!("open-logs-for-{}", kind.name()),
         LoggerPick::List(list) => format!("{}-{}", list.name(), kind.name()),
      }
   }
}

/// The ids a `menus` surface payload is about, in the original's order: server,
/// user, channel. Empty on threads, which the original leaves out. The host
/// sends the `channel` target for group DMs too, whose rows come from their own
/// target, with the type once anything listens on `gdm`.
fn logger_ids(payload: &sunbird::plugin::json::Value) -> Vec<(IdKind, u64)> {
   let id = |value: Option<sunbird::plugin::json::Value>| {
      value.and_then(|id| id.unsigned()).filter(|&id| id != 0)
   };
   let Some(context) = payload.get("context") else {
      return Vec::new();
   };
   let target = payload.get("target").and_then(|target| target.text());
   let channel = id(context.get("channel_id"));
   match target.as_deref() {
      Some("guild") => {
         id(context.get("guild_id"))
            .map(|server| (IdKind::Server, server))
            .into_iter()
            .collect()
      },
      Some("user") => {
         id(context.get("user_id"))
            .map(|user| (IdKind::User, user))
            .into_iter()
            .collect()
      },
      Some("message") => {
         let message = context.get("message");
         let message = message.as_ref();
         let server = id(message.and_then(|message| message.get("guild_id"))).or_else(|| {
            let place = current_place();
            place.guild.filter(|_| place.channel == channel)
         });
         let author = message.and_then(|message| message.get("author"));
         let author = id(author.and_then(|author| author.get("id")));
         [
            (IdKind::Server, server),
            (IdKind::User, author),
            (IdKind::Channel, channel),
         ]
         .into_iter()
         .filter_map(|(kind, id)| Some((kind, id?)))
         .collect()
      },
      target => {
         let kind = context.get("type").and_then(|kind| kind.unsigned());
         if matches!(kind, Some(10..=12)) || (kind == Some(3) && target != Some("gdm")) {
            return Vec::new();
         }
         channel
            .map(|channel| (IdKind::Channel, channel))
            .into_iter()
            .collect()
      },
   }
}

/// The message a `menus` surface payload is about, when its menu is a
/// message's.
fn logger_message(payload: &sunbird::plugin::json::Value) -> Option<u64> {
   if payload.get("target")?.text()? != "message" {
      return None;
   }
   payload.get("context")?.get("message_id")?.unsigned()
}

/// The "Message Logger" row on the `menus` surface.
fn logger_rows(payload: &sunbird::plugin::json::Value) -> Option<String> {
   let ids = logger_ids(payload);
   if ids.is_empty() {
      return None;
   }
   let options = Options::load();
   let child = |id: &str, label: &str| format!(r#"{{"id":"{id}","label":"{label}"}}"#);
   // Hosts from before menu sliders refuse a submenu with lines in it.
   let lines = call(
      Surface::Decorations.name(),
      DecorationsOp::Supports.name(),
      "null",
   )
   .map(DecorationParts::new)
   .is_ok_and(|parts| parts.has(DecorationPart::MenuSliders));
   let separator = || lines.then(|| r#"{"separator":true}"#.to_owned());
   let mut children = vec![child(OPEN_LOGS, "Open Logs")];
   for &(kind, _) in &ids {
      children.push(child(
         &LoggerPick::Open.row(kind),
         &format!("Open Logs For {}", kind.name()),
      ));
   }
   children.extend(separator());
   for &(kind, id) in &ids {
      for list in [Listed::Black, Listed::White] {
         children.push(child(
            &LoggerPick::List(list).row(kind),
            &list_label(list, kind, Some(id), &options),
         ));
      }
   }
   let remove = logger_message(payload).and_then(|id| {
      STATE.with_borrow(|state| {
         let entry = state.seen.get(&id).filter(|entry| has_history(entry))?;
         Some(if entry.deleted_at.is_some() {
            "Remove Message (Permanent)"
         } else {
            "Remove Message History (Permanent)"
         })
      })
   });
   if let Some(label) = remove {
      children.extend(separator());
      children.push(format!(
         r#"{{"id":"{REMOVE_MESSAGE}","label":"{label}","danger":true}}"#
      ));
   }
   if options.hide_from_loggers && hideable(payload).is_some() {
      children.extend(separator());
      children.push(format!(
         r#"{{"id":"{HIDE_MESSAGE}","label":"Delete Message (Hide From Message Loggers)","danger":true}}"#
      ));
   }
   let deleted = logger_message(payload).is_some_and(|id| {
      STATE.with_borrow(|state| {
         state.seen.get(&id).is_some_and(|entry| {
            entry.deleted_at.is_some() && !excluded_entry(&options, entry, state.account)
         })
      })
   });
   let hide = if deleted {
      format!(r#""hide":["{}"],"#, FIRST_ROWS.join("\",\""))
   } else {
      String::new()
   };
   Some(format!(
      r#"[{{"id":"{LOGGER_ROW}","label":"Message Logger","apart":true,{hide}"children":[{}]}}]"#,
      children.join(",")
   ))
}

/// The channel and id of the message a menu is on, when it is the user's own
/// and still there.
fn hideable(payload: &sunbird::plugin::json::Value) -> Option<(u64, u64)> {
   let id = logger_message(payload)?;
   let context = payload.get("context")?;
   let author = context
      .get("message")?
      .get("author")?
      .get("id")?
      .unsigned()?;
   let own = STATE.with_borrow(|state| {
      state.account == Some(author)
         && state
            .seen
            .get(&id)
            .is_none_or(|entry| entry.deleted_at.is_none())
   });
   own.then_some((context.get("channel_id")?.unsigned()?, id))
}

/// Deletes the user's message `id` and sends the setting's text under its id,
/// which other loggers take for the same message.
async fn hide(channel: u64, id: u64) {
   let text = Options::load().hidden_text;
   HIDDEN.with_borrow_mut(|hidden| hidden.insert(id));
   let deleted = send(Write {
      method: WriteMethod::Delete,
      path:   format!("/channels/{channel}/messages/{id}"),
      body:   None,
   })
   .await;
   if !matches!(&deleted, Ok(response) if (200..300).contains(&response.status)) {
      HIDDEN.with_borrow_mut(|hidden| hidden.remove(&id));
      write(Level::Warn, "could not delete the message to hide");
      return;
   }
   // Discord takes no message without text.
   if text.trim().is_empty() {
      return;
   }
   let sent = send(Write {
      method: WriteMethod::Post,
      path:   format!("/channels/{channel}/messages"),
      body:   Some(format!(
         r#"{{"content":{},"tts":false,"nonce":"{id}"}}"#,
         text.to_json()
      )),
   })
   .await;
   if !matches!(&sent, Ok(response) if (200..300).contains(&response.status)) {
      write(Level::Warn, "could not send the text that hides a message");
   }
}

/// Does what the pressed row of the submenu says.
fn logger_pressed(payload: &sunbird::plugin::json::Value) {
   if payload.get("id").and_then(|id| id.text()).as_deref() != Some(LOGGER_ROW) {
      return;
   }
   let child = payload.get("child").and_then(|child| child.text());
   let child = match child.as_deref() {
      None | Some(OPEN_LOGS) => {
         logs::open(None);
         return;
      },
      Some(REMOVE_MESSAGE) => {
         if let Some(id) = logger_message(payload) {
            remove(id);
         }
         return;
      },
      Some(child) => child,
   };
   for (kind, id) in logger_ids(payload) {
      if child == LoggerPick::Open.row(kind) {
         logs::open(Some(kind.query(id)));
         return;
      }
      for list in [Listed::Black, Listed::White] {
         if child == LoggerPick::List(list).row(kind) {
            toggle_listed(list, kind, id);
            return;
         }
      }
   }
}

/// Has the `menus` surface ask for the submenu on each of `targets`, all or
/// none.
fn listen_logger(targets: &[&str]) -> bool {
   if !desktop() {
      return false;
   }
   let menus = Surface::Menus.name();
   let mut held = Vec::with_capacity(targets.len() * 2);
   for target in targets {
      let options = format!(r#"{{"target":"{target}"}}"#);
      for (tag, kind) in [
         (Hook::LoggerRows, MenusKind::Rows),
         (Hook::LoggerPressed, MenusKind::Pressed),
      ] {
         match listen(tag.into(), menus, kind.name(), &options) {
            Ok(listener) => held.push(listener),
            Err(err) => {
               write(
                  Level::Info,
                  &format!("{target} menu surface: {}; using a plain row", err.name()),
               );
               return false;
            },
         }
      }
   }
   LISTENERS.with_borrow_mut(|listeners| listeners.append(&mut held));
   true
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

/// Adds the submenus of the original's enhanced logger.
fn add_logger_menus(menu: &mut Vec<Option<Action>>) {
   let logger = |children: &[&str]| {
      MessageAction {
         row:         Choice {
            label:  "Message Logger".to_owned(),
            icon:   None,
            danger: false,
         },
         priority:    0,
         conditional: false,
         children:    children
            .iter()
            .map(|label| {
               Choice {
                  label:  (*label).to_owned(),
                  icon:   None,
                  danger: false,
               }
            })
            .collect(),
      }
   };
   if !listen_logger(&["message"]) {
      match add_message_action(Hook::LoggerMessage.into(), &logger(&MESSAGE_LOGGER_ROWS)) {
         Ok(action) => menu.push(Some(action)),
         Err(err) => {
            write(
               Level::Info,
               &format!("no message logger submenu: {}", err.name()),
            )
         },
      }
   }
   let menus: [(Hook, MenuTarget, &[&str]); 3] = [
      (Hook::LoggerUser, MenuTarget::User, &["user"]),
      (Hook::LoggerChannel, MenuTarget::Channel, &[
         "channel", "gdm",
      ]),
      (Hook::LoggerGuild, MenuTarget::Guild, &["guild"]),
   ];
   for (tag, target, surface) in menus {
      if listen_logger(surface) {
         continue;
      }
      let rows = target_rows(target, None);
      let labels: Vec<&str> = rows.iter().map(String::as_str).collect();
      match add_menu_action(tag.into(), target, &logger(&labels)) {
         Ok(action) => menu.push(Some(action)),
         Err(err) => write(Level::Info, &format!("no logger submenu: {}", err.name())),
      }
   }
}

fn clear_saved() {
   let ids = STATE.with_borrow(|state| {
      state
         .seen
         .iter()
         .filter(|(_, entry)| has_history(entry))
         .map(|(id, _)| *id)
         .collect::<Vec<_>>()
   });
   for id in ids {
      forget(id);
   }
   history::clear();
}

/// The original's toasts, plain where the host has only those.
fn say(text: &str, kind: ToastKind) {
   if call(
      Surface::Notices.name(),
      NoticesOp::Toast.name(),
      &toast_args(text, kind),
   )
   .is_err()
   {
      toast(text);
   }
}

fn conditional(label: &str, icon: Option<Icon>, danger: bool) -> MessageAction {
   MessageAction {
      row:         Choice {
         label: label.to_owned(),
         icon,
         danger,
      },
      priority:    0,
      conditional: true,
      children:    Vec::new(),
   }
}

fn add_menu_row(tag: Hook, label: &str, icon: Option<Icon>, danger: bool) -> Option<Action> {
   add_message_action(tag.into(), &conditional(label, icon, danger))
      .inspect_err(|err| {
         write(
            Level::Warn,
            &format!("message menu is unavailable ({err:?})"),
         )
      })
      .ok()
}

fn query_pairs(request: &DiscordRequest) -> Vec<(String, String)> {
   request.query.clone()
}

async fn deleted_in(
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
   history::deleted(channel_id, low, high).await;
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
   grants: [rewrite, discord_write, http, files, database, surfaces],
   description: "Temporarily logs deleted and edited messages.",
   version: "0.6.5-cc.2",
   min_sunbird: "2026.12.24.0100",
   author: "amaanq",
   tags: Hook,
   settings: Options,
)]
impl Plugin for MessageLogger {
   async fn init() -> Result<(), String> {
      let options = Options::load();
      history::init(&options).await?;
      defer(Hook::Prune.into(), 0);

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
         subscribe(Hook::Muted.into(), "USER_GUILD_SETTINGS_UPDATE", all)?,
      ];
      let (history, deleted) = match decorate(Hook::History.into(), MARKUP, 1) {
         Ok(history) => {
            HOST_MARKUP.set(true);
            (history, decorate(Hook::Deleted.into(), MARKUP, 1)?)
         },
         Err(_) => {
            HOST_MARKUP.set(false);
            (
               decorate(Hook::History.into(), Decoration::MessageContent.name(), 1)?,
               decorate(Hook::Deleted.into(), Decoration::MessageContent.name(), 1)?,
            )
         },
      };
      let deleted_text = desktop()
         .then(|| decorate(Hook::DeletedText.into(), "message-text", 1).ok())
         .flatten();
      HISTORY.set(Some(history));
      DELETED.set(Some(deleted));
      DELETED_TEXT.set(deleted_text);
      if desktop() {
         let parts = call(
            Surface::Decorations.name(),
            DecorationsOp::Supports.name(),
            "null",
         )
         .map(DecorationParts::new)
         .unwrap_or_default();
         KEPT.set(
            listen(
               Hook::LoggerPressed.into(),
               Surface::MessageBody.name(),
               MessageBodyKind::Deleted.name(),
               "null",
            )
            .ok()
            .map(|listener| (listener, Vec::new())),
         );
         VERSIONS.set(parts.has(DecorationPart::Versions));
         EDITS.set(decorate(Hook::Edits.into(), Decoration::MessageEdits.name(), 1).ok());
         ROW.set(decorate(Hook::Row.into(), Decoration::MessageRow.name(), 1).ok());
         TOOLBAR.set(decorate(Hook::Toolbar.into(), Decoration::MessageToolbar.name(), 1).ok());
         MEDIA.set(decorate(Hook::Media.into(), Decoration::MessageMedia.name(), 1).ok());
         EDITED_CLICK.set(add_edited_click(Hook::EditedClick.into()).ok());
      }
      // Clear shows only on messages this plugin keeps something for, rather
      // than on every message.
      let mut menu = vec![
         add_menu_row(
            Hook::ToggleHighlight,
            "Toggle Deleted Highlight",
            Some(Icon::Mana("Eye".to_owned())),
            false,
         ),
         add_menu_row(Hook::EnableDiff, "Enable Diff View", None, true),
         add_menu_row(Hook::DisableDiff, "Disable Diff View", None, true),
         add_menu_row(
            Hook::ClearHistory,
            "Clear Message History",
            Some(history_icon()),
            true,
         ),
         add_message_button(
            Hook::ClearHistory.into(),
            &conditional("Clear history", Some(history_icon()), false),
         )
         .ok(),
      ];
      // Chats, not servers, as Vencord has it.
      for target in [MenuTarget::Channel, MenuTarget::User] {
         // Every row of a phone's channel menu has an icon.
         let icon = (!desktop()).then(history_icon);
         let row = conditional("Clear Message Log", icon, true);
         menu.push(
            add_menu_action(Hook::ClearChat.into(), target, &row)
               .ok()
               .inspect(|action| {
                  let _ = action.place(MenuSide::With, MenuRow::MarkRead.name());
               }),
         );
      }
      add_logger_menus(&mut menu);
      place_header(options.show_logs_button);
      MENU.set(menu.into_iter().flatten().collect());
      defer(Hook::Dms.into(), 0);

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

      define_settings();
      read_account();
      Ok(())
   }

   fn rewrite(tag: Hook, payload: &Payload) -> exports::sunbird::plugin::rewrite_handler::Verdict {
      use exports::sunbird::plugin::rewrite_handler::Verdict;
      read_account();
      match tag {
         Hook::Create => {
            let Some(message) = payload.message() else {
               return Verdict::Keep;
            };
            let Some(id) = message.id() else {
               return Verdict::Keep;
            };
            if PLACEHOLDERS.with_borrow_mut(|placeholders| placeholders.remove(&id)) {
               return Verdict::Drop;
            }
            let options = Options::load();
            if options.block_silent
               && let (Some(channel), Some(nonce)) = (message.channel(), message_nonce(&message))
               && nonce != id
               && !HIDDEN.with_borrow(|hidden| hidden.contains(&nonce))
            {
               let author = message.author().and_then(|author| author.id());
               let known = silent_original(channel, nonce, author).is_some();
               if known || (placeholder(&message) && stale_nonce(nonce)) {
                  if known {
                     mark_silent(nonce, Some(channel));
                  }
                  if PLACEHOLDERS.with_borrow(HashSet::len) > 512 {
                     PLACEHOLDERS.with_borrow_mut(HashSet::clear);
                  }
                  PLACEHOLDERS.with_borrow_mut(|placeholders| {
                     placeholders.insert(id);
                  });
                  toast("Detected a silent delete; the original message is kept");
                  return Verdict::Drop;
               }
            }
            if ignored(&options, &message) {
               STATE.with_borrow_mut(|state| state.record_ignored(&message));
            } else {
               remember(&message, &options);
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
               STATE.with_borrow_mut(|state| state.record_ignored(&message));
               return Verdict::Keep;
            }
            let author = message.author().and_then(|author| author.id());
            // An edit can leave out that a webhook sent the message.
            if STATE.with_borrow(|state| {
               let (meta, old) = (state.ignored.get(&id), state.seen.get(&id));
               let author = author
                  .or_else(|| meta?.author)
                  .or_else(|| old?.author);
               webhooks_out(&options, author, || {
                  meta.is_some_and(|meta| meta.webhook)
                     || old
                        .and_then(|entry| entry.message.as_deref())
                        .and_then(sunbird::plugin::json::Value::parse)
                        .is_some_and(|message| by_webhook(&message))
               })
            }) {
               return Verdict::Keep;
            }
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
            let logged = options.keep_edits
               && !(options.ignore_self_edits
                  && author.is_some()
                  && author == STATE.with_borrow(|state| state.account));
            if let Some(old) = &old
               && logged
               && old.content != content
            {
               changes.push(Change {
                  text: old.content.clone(),
                  removed: false,
                  at,
               });
            }
            let keep_attachments = options.keep_attachments && logged;
            let mut gone = Vec::new();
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
               let kept = attachments.len();
               attachments.extend(original.into_iter().filter(|attachment| {
                  attachment
                     .get("id")
                     .and_then(|id| id.unsigned())
                     .is_some_and(|id| removed.iter().any(|gone| gone.id == id))
               }));
               for (place, attachment) in (0_u64..).zip(&attachments).skip(kept) {
                  gone.extend(attachment.get("id").and_then(|id| id.unsigned()));
                  gone.push(place);
               }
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
                  entry.bot = Some(entry.bot.unwrap_or(false) || author.bot());
               }
               entry.message = slim_json(&message, entry.message.as_deref());
               entry.changes = changes;
               entry.gone = gone;
            });
            if old.is_some() {
               history_changed(id);
               media_changed(id);
            }
            if changed {
               learn_dm(Some(channel), message.guild());
               history::changed(id);
            } else if old.is_none() {
               // The preceding version may only exist on disk after a restart.
               history::request(id);
            }
            Verdict::Keep
         },
         Hook::Delete => {
            let Some(id) = payload.id() else {
               return Verdict::Keep;
            };
            if PLACEHOLDERS.with_borrow_mut(|placeholders| placeholders.remove(&id)) {
               return Verdict::Drop;
            }
            if !Options::load().keep_deleted {
               return Verdict::Keep;
            }
            if mark_deleted(id, payload.channel(), payload.guild()) {
               refold();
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
               refold();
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
         learn_dms().await;
         learn_muted().await;
         learn_parents().await;
      }
      if tag == Hook::Muted {
         defer(Hook::Muted.into(), 0);
      }
   }

   fn render(tag: Hook, id: Snowflake) -> Option<Rendered> {
      bind(current_user());
      history::request(id);
      STATE.with_borrow(|state| {
         let entry = state.seen.get(&id)?;
         let edits = matches!(tag, Hook::History | Hook::Edits);
         let gone = matches!(tag, Hook::Media) && !entry.gone.is_empty();
         if (edits && entry.changes.is_empty()) || (!edits && !gone && entry.deleted_at.is_none())
         {
            return None;
         }
         let options = Options::load();
         if (edits && (!options.keep_edits || !options.inline_edits))
            || excluded_entry(&options, entry, state.account)
         {
            return None;
         }
         match tag {
            Hook::History => {
               if EDITS.with_borrow(Option::is_some) {
                  return None;
               }
               let color = entry.deleted_at.is_some().then_some(RED);
               if HOST_MARKUP.get() {
                  return Some(Rendered {
                     pieces: vec![Piece {
                        text: history_markup(entry, Marks::of(&options, id)),
                        color,
                        icons: Vec::new(),
                     }],
                     tint:   None,
                  });
               }
               let guild = entry.guild;
               let (text, missing) = NAMES.with_borrow_mut(|names| {
                  // Asked per server, so a user named elsewhere still gets this
                  // server's nickname.
                  let mut missing = false;
                  for mention in history_mentions(entry) {
                     missing |= names.asked.insert((guild.unwrap_or(0), mention));
                  }
                  (
                     history_text(entry, &InGuild { names, guild }, Marks::of(&options, id)),
                     missing,
                  )
               });
               if missing {
                  defer(Hook::Names.into(), id);
               }
               Some(Rendered {
                  pieces: vec![Piece {
                     text,
                     color,
                     icons: Vec::new(),
                  }],
                  tint:   None,
               })
            },
            Hook::Deleted | Hook::DeletedText | Hook::Row | Hook::Media
               if PLAIN.with_borrow(|plain| plain.contains(&id)) =>
            {
               None
            },
            Hook::Deleted => {
               let at = entry.deleted_at?;
               let (label, at, color) = match entry.silent_at {
                  Some(silent) => ("Silently deleted", silent, YELLOW),
                  // Desktop shows a delete by its style alone, as Vencord does.
                  None if DELETED_TEXT.with_borrow(Option::is_some) => return None,
                  None => ("Deleted", at, RED),
               };
               Some(Rendered {
                  pieces: vec![Piece {
                     text:  if HOST_MARKUP.get() {
                        format!("{label} · <t:{}:t>", at / 1000)
                     } else {
                        format!("{label} · {}", clock(at))
                     },
                     color: Some(color),
                     icons: Vec::new(),
                  }],
                  tint:   DELETED_TEXT.with_borrow(Option::is_none).then_some(RED),
               })
            },
            Hook::DeletedText => {
               entry.deleted_at?;
               let overlay =
                  options.delete_style == DeleteStyle::Overlay && ROW.with_borrow(Option::is_some);
               (!overlay).then(|| {
                  Rendered {
                     pieces: Vec::new(),
                     tint:   Some(RED),
                  }
               })
            },
            Hook::Row => {
               entry.deleted_at?;
               (options.delete_style == DeleteStyle::Overlay).then(|| {
                  Rendered {
                     pieces: Vec::new(),
                     tint:   Some(RED_OVERLAY),
                  }
               })
            },
            Hook::Media if entry.deleted_at.is_none() => {
               detail(&Detail {
                  only: &entry.gone,
                  ..Detail::default()
               });
               Some(Rendered {
                  pieces: Vec::new(),
                  tint:   None,
               })
            },
            Hook::Toolbar | Hook::Media => {
               entry.deleted_at.map(|_| {
                  Rendered {
                     pieces: Vec::new(),
                     tint:   None,
                  }
               })
            },
            Hook::Edits => {
               let guild = entry.guild;
               let (pieces, missing) = NAMES.with_borrow_mut(|names| {
                  let mut missing = false;
                  for mention in history_mentions(entry) {
                     missing |= names.asked.insert((guild.unwrap_or(0), mention));
                  }
                  let names = InGuild { names, guild };
                  let at = now();
                  let marks = Marks::of(&options, id);
                  let pieces = marks
                     .changes(entry)
                     .into_iter()
                     .map(|(change, next)| {
                        Piece {
                           text:  if change.removed {
                              format!("Removed {}", change.text)
                           } else {
                              version_text(change, next, &names, at, marks)
                           },
                           color: None,
                           icons: Vec::new(),
                        }
                     })
                     .collect::<Vec<_>>();
                  (pieces, missing)
               });
               if missing {
                  defer(Hook::Names.into(), id);
               }
               if VERSIONS.get() {
                  let (versions, current) = history_runs(entry, Marks::of(&options, id));
                  detail(&Detail {
                     versions: &versions,
                     current: &current,
                     ..Detail::default()
                  });
               }
               Some(Rendered { pieces, tint: None })
            },
            _ => None,
         }
      })
   }

   async fn discord_rewrite_response(
      tag: Hook,
      request: DiscordRequest,
      status: u16,
      body: &Body,
   ) -> Option<Response> {
      read_account();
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
            for message in body.messages() {
               if message
                  .id()
                  .is_some_and(|id| PLACEHOLDERS.with_borrow(|set| set.contains(&id)))
               {
                  continue;
               }
               if ignored(&options, &message) {
                  STATE.with_borrow_mut(|state| state.record_ignored(&message));
               } else if remember(&message, &options) && let Some(id) = message.id() {
                  history::changed(id);
               }
            }
            let page = list.items();
            if page.iter().any(|item| {
               item.get("id").and_then(|id| id.unsigned()).is_none()
                  || item.get("content").and_then(|content| content.text()).is_none()
            }) {
               return None;
            }
            let mut hidden = false;
            let page = page
               .into_iter()
               .filter(|item| {
                  let placeholder = item
                     .get("id")
                     .and_then(|id| id.unsigned())
                     .is_some_and(|id| PLACEHOLDERS.with_borrow(|set| set.contains(&id)));
                  hidden |= placeholder;
                  !placeholder
               })
               .collect::<Vec<_>>();
            let channel_id = request.channel.or_else(|| {
               request
                  .path
                  .split('?')
                  .next()
                  .and_then(|path| path.split('/').nth(2))
                  .and_then(|text| text.parse::<u64>().ok())
            })?;
            let kept = deleted_in(channel_id, &page, &query_pairs(&request)).await;
            if kept.is_empty() && !hidden {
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
            let options = Options::load();
            if !options.keep_deleted {
               return None;
            }
            let path = request.path.split('?').next().unwrap_or("");
            let parts = path.split('/').collect::<Vec<_>>();
            let channel_id = parts.get(2).and_then(|text| text.parse::<u64>().ok())?;
            let message_id = parts.get(4).and_then(|text| text.parse::<u64>().ok())?;
            if parts.len() != 5 || parts.get(3) != Some(&"messages") {
               return None;
            }
            if !(200..300).contains(&status) {
               // The optimistic delete hook kept the row. A refused delete
               // did not happen, so take the mark back unless the server says
               // the message is gone.
               if status != 404 {
                  unmark_deleted(message_id);
               }
               return None;
            }
            // A host that asks the `MESSAGE_DELETE` hooks before Phoenix
            // reads this answer already marked the message, and keeps its row
            // in place, so putting it back would move it to the bottom.
            let kept = STATE.with_borrow(|state| {
               state
                  .seen
                  .get(&message_id)
                  .is_some_and(|entry| entry.deleted_at.is_some())
            });
            // Phoenix has not read this answer yet, so its store still holds
            // a message it drew from there.
            if !fill(message_id, Some(channel_id)).await {
               if kept {
                  fill_deleted(message_id).await;
               }
               return None;
            }
            let message = STATE.with_borrow(|state| state.seen.get(&message_id).cloned())?;
            if message.channel != Some(channel_id) {
               return None;
            }
            let guild = if message.guild.is_none() && !options.ignore_guilds.trim().is_empty() {
               let account = STATE.with_borrow(|state| state.account);
               let guild = channel_guild(channel_id).await?;
               read_account();
               if !STATE.with_borrow(|state| state.account == account) {
                  return None;
               }
               guild
            } else {
               message.guild
            };
            if !Options::load().keep_deleted || !mark_deleted(message_id, Some(channel_id), guild) {
               // The host kept a row the settings now say goes.
               if kept {
                  remove(message_id);
               }
               return None;
            }
            refold();
            if kept {
               return None;
            }
            // Phoenix drops the message when it reads this 204, after the
            // handler returns, so the copy goes back once it has.
            defer(Hook::Restore.into(), message_id);
            None
         },
         _ => None,
      }
   }

   async fn deferred(tag: Hook, id: u64) {
      if tag == Hook::Persist {
         history::flush().await;
         return;
      }
      if tag == Hook::LogsLoad {
         logs::load().await;
         return;
      }
      if tag == Hook::LogsPictures {
         logs::load_pictures().await;
         return;
      }
      if tag == Hook::Muted {
         // Phoenix stores the change it was just told about.
         sleep(1000).await;
         learn_muted().await;
         return;
      }
      if tag == Hook::KeepPictures {
         let copy = |id: u64| {
            STATE.with_borrow(|state| state.seen.get(&id).and_then(|entry| entry.message.clone()))
         };
         let mut message = copy(id);
         if message.is_none() {
            // `Fill` reads it from Phoenix's store meanwhile.
            sleep(1000).await;
            message = copy(id);
         }
         if let Some(message) = message {
            pictures::keep(id, &message).await;
         }
         return;
      }
      if tag == Hook::Prune {
         sleep(3_600_000).await;
         history::prune();
         learn_muted().await;
         learn_parents().await;
         defer(Hook::Prune.into(), 0);
         return;
      }
      if tag == Hook::Dms {
         learn_dms().await;
         // Turned on in a running client, there is no `READY` to learn it on.
         learn_muted().await;
         learn_parents().await;
         return;
      }
      if tag == Hook::Names {
         resolve_names(id).await;
         return;
      }
      if tag == Hook::Fill {
         fill_deleted(id).await;
         return;
      }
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
            let entry = state.seen.get(&id).filter(|entry| entry.deleted_at.is_some())?;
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

   async fn setting_changed(key: OptionsKey, settings: Options) {
      match key {
         OptionsKey::KeepAcrossRestarts => history::enabled(settings.keep_across_restarts),
         // The cleanup minutes wait for the next save, as in the original, since
         // half a typed number would clear more than meant.
         OptionsKey::DaysToKeep | OptionsKey::MessageLimit => history::prune(),
         OptionsKey::IgnoreMutedGuilds
         | OptionsKey::IgnoreMutedGroups
         | OptionsKey::IgnoreMuted => learn_muted().await,
         OptionsKey::CollapseDeleted => refold(),
         OptionsKey::IgnoreChannels => {
            learn_parents().await;
            redraw(None);
         },
         OptionsKey::ShowEditDiffs => {
            if !settings.show_edit_diffs && settings.separated_diffs {
               let off = sunbird::plugin::settings::Value::Switch(false);
               sunbird::plugin::settings::set("separatedDiffs", &off);
            }
            redraw(None);
         },
         OptionsKey::ShowLogsButton => place_header(Options::load().show_logs_button),
         OptionsKey::DeleteStyle
         | OptionsKey::KeepEdits
         | OptionsKey::InlineEdits
         | OptionsKey::SeparatedDiffs
         | OptionsKey::IgnoreSelf
         | OptionsKey::IgnoreBots
         | OptionsKey::IgnoreUsers
         | OptionsKey::IgnoreGuilds
         | OptionsKey::Whitelisted
         | OptionsKey::AlwaysDms => redraw(None),
         _ => {},
      }
   }

   async fn setting_pressed(key: String) {
      match key.as_str() {
         "clearSaved" => {
            if logs::confirm("Are you sure you want to clear all logs?".to_owned()).await {
               clear_saved();
               say("Cleared Logs", ToastKind::Success);
            }
         },
         "openLogs" => logs::open(None),
         "exportLogs" => logs::export().await,
         "importLogs" => logs::import().await,
         _ => {},
      }
   }

   fn action_visible(tag: Hook, message: &Message) -> bool {
      let Some(id) = message.id() else {
         return false;
      };
      let shown: fn(&Entry) -> bool = match tag {
         Hook::ToggleHighlight => |entry| entry.deleted_at.is_some(),
         Hook::ClearHistory | Hook::EnableDiff | Hook::DisableDiff => has_history,
         _ => return false,
      };
      read_account();
      let options = Options::load();
      let diff_row = match tag {
         Hook::EnableDiff => Some(false),
         Hook::DisableDiff => Some(true),
         _ => None,
      };
      if diff_row.is_some_and(|on| !options.show_edit_diffs || diffs(&options, id) != on) {
         return false;
      }
      STATE.with_borrow(|state| {
         state
            .seen
            .get(&id)
            .is_some_and(|entry| shown(entry) && !excluded_entry(&options, entry, state.account))
      })
   }

   async fn message_action(tag: Hook, child: Option<u32>, message: &Message) {
      let Some(id) = message.id() else {
         return;
      };
      match tag {
         Hook::ClearHistory => remove(id),
         Hook::ToggleHighlight => {
            PLAIN.with_borrow_mut(|plain| {
               if !plain.remove(&id) {
                  plain.insert(id);
               }
            });
            redraw(id);
         },
         Hook::EnableDiff | Hook::DisableDiff => {
            NO_DIFF.with_borrow_mut(|off| {
               if tag == Hook::EnableDiff {
                  off.remove(&id);
               } else {
                  off.insert(id);
               }
            });
            history_changed(id);
         },
         Hook::LoggerMessage => {
            let author = message.author().and_then(|author| author.id());
            let Some(child) = child.filter(|child| *child > 0) else {
               logs::open(None);
               return;
            };
            // The logs of each kind of id, then each kind's two lists, then the message's own row.
            let (place, list) = match child {
               1..=3 => (child - 1, None),
               4..=9 => {
                  let list = if child % 2 == 0 { Listed::Black } else { Listed::White };
                  ((child - 4) / 2, Some(list))
               },
               _ => {
                  if logged_message(id) {
                     remove(id);
                  } else {
                     toast("Nothing logged for this message");
                  }
                  return;
               },
            };
            let picked = match place {
               0 => message.guild().map(|id| (IdKind::Server, id)),
               1 => author.map(|id| (IdKind::User, id)),
               _ => message.channel().map(|id| (IdKind::Channel, id)),
            };
            let Some((kind, target)) = picked else {
               toast(match place {
                  0 => "Not in a server",
                  1 => "Unknown author",
                  _ => "Unknown channel",
               });
               return;
            };
            match list {
               Some(list) => toggle_listed(list, kind, target),
               None => logs::open(Some(kind.query(target))),
            }
         },
         _ => {},
      }
   }

   async fn edited_clicked(_tag: Hook, message: u64) {
      read_account();
      history::load_one(message).await;
      show_history(message);
   }

   async fn ui_event(tag: Hook, event: exports::sunbird::plugin::ui_handler::Event, _place: Place) {
      use exports::sunbird::plugin::ui_handler::Event as UiEvent;
      match (tag, event) {
         (Hook::HistoryTabs, UiEvent::Input(at)) => pick_version(&at),
         (Hook::HistoryTabs, UiEvent::Toggled(on)) => show_diff(on),
         (Hook::HistoryTabs, UiEvent::Dismissed) => DIALOG.set(None),
         (Hook::HeaderLogs, UiEvent::Press) => logs::open(None),
         (tag, event) => {
            logs::event(tag, event).await;
         },
      }
   }

   fn surface_filter(tag: Hook, _area: String, _kind: String, payload: String) -> Option<String> {
      if tag != Hook::LoggerRows {
         return None;
      }
      read_account();
      logger_rows(&sunbird::plugin::json::Value::parse(&payload)?)
   }

   async fn surface_event(tag: Hook, _area: String, _kind: String, payload: String) {
      if tag != Hook::LoggerPressed {
         return;
      }
      if let Some(pressed) = sunbird::plugin::json::Value::parse(&payload) {
         let is = |key: &str, id: &str| {
            pressed.get(key).and_then(|value| value.text()).as_deref() == Some(id)
         };
         if is("id", LOGGER_ROW) && is("child", HIDE_MESSAGE) {
            if let Some((channel, id)) = hideable(&pressed) {
               hide(channel, id).await;
            }
            return;
         }
         logger_pressed(&pressed);
      }
   }

   fn menu_action_visible(tag: Hook, target: MenuTarget, id: u64) -> bool {
      match tag {
         Hook::ClearChat => !logged_in(chat_of(target, id)).is_empty(),
         Hook::LoggerUser | Hook::LoggerChannel | Hook::LoggerGuild => true,
         _ => false,
      }
   }

   fn menu_children(tag: Hook, target: MenuTarget, id: u64) -> Vec<Choice> {
      match tag {
         Hook::LoggerUser | Hook::LoggerChannel | Hook::LoggerGuild => {
            plain_rows(target_rows(target, Some(id)))
         },
         _ => Vec::new(),
      }
   }

   async fn menu_action(tag: Hook, child: Option<u32>, target: MenuTarget, id: u64) {
      match tag {
         Hook::ClearChat => {
            if let Some(channel) = chat_of(target, id) {
               for id in logged_in(Some(channel)) {
                  forget(id);
               }
               history::clear_chat(channel);
            }
         },
         Hook::LoggerUser | Hook::LoggerChannel | Hook::LoggerGuild => {
            let kind = IdKind::of(target);
            match child {
               Some(1) => logs::open(Some(kind.query(id))),
               Some(2) => toggle_listed(Listed::Black, kind, id),
               Some(3) => toggle_listed(Listed::White, kind, id),
               _ => logs::open(None),
            }
         },
         _ => {},
      }
   }
}

fn logged_message(id: u64) -> bool {
   STATE.with_borrow(|state| state.seen.get(&id).is_some_and(has_history))
}

/// The chat a channel or person menu is on: the channel, or the person's DM.
fn chat_of(target: MenuTarget, id: u64) -> Option<u64> {
   match target {
      MenuTarget::Channel => Some(id),
      MenuTarget::User => DMS.with_borrow(|dms| dms.get(&id).copied()),
      MenuTarget::Guild => None,
   }
}

/// The messages with history kept in `chat`.
fn logged_in(chat: Option<u64>) -> Vec<u64> {
   let Some(chat) = chat else {
      return Vec::new();
   };
   let options = Options::load();
   STATE.with_borrow(|state| {
      state
         .seen
         .iter()
         .filter(|(_, entry)| {
            entry.channel == Some(chat)
               && has_history(entry)
               && !excluded_entry(&options, entry, state.account)
         })
         .map(|(id, _)| *id)
         .collect()
   })
}

/// Reads each person's DM channel from Discord's cache.
/// Reads whose DM `channel` is when it was opened after the last read.
fn learn_dm(channel: Option<u64>, guild: Option<u64>) {
   if guild.is_none()
      && channel.is_some_and(|channel| DMS.with_borrow(|dms| dms.values().all(|dm| *dm != channel)))
   {
      defer(Hook::Dms.into(), 0);
   }
}

async fn learn_dms() {
   const DMS_SQL: &str = "SELECT json_extract(CAST(v AS TEXT), '$.id'), json_extract(CAST(v AS \
                          TEXT), '$.recipient_ids') FROM channels WHERE json_extract(CAST(v AS \
                          TEXT), '$.type') = 1";
   let found = rows(DMS_SQL.to_owned(), Vec::new())
      .await
      .iter()
      .filter_map(|row| {
         let channel = cell_text(row.first())?.parse().ok()?;
         // `["123"]` or `[123]`, one person in a DM.
         let recipients = cell_text(row.get(1))?;
         let user = recipients
            .split(|c: char| !c.is_ascii_digit())
            .find(|part| !part.is_empty())?
            .parse()
            .ok()?;
         Some((user, channel))
      })
      .collect::<HashMap<u64, u64>>();
   DMS.set(found);
}

fn history_mentions(entry: &Entry) -> HashSet<markup::Mention> {
   // The newest text too, which the last edit is compared with.
   entry
      .changes
      .iter()
      .filter(|change| !change.removed)
      .map(|change| change.text.as_str())
      .chain([entry.content.as_str()])
      .flat_map(markup::mentions)
      .collect()
}

fn cell_text(cell: Option<&Cell>) -> Option<String> {
   match cell? {
      Cell::Text(text) => Some(text.clone()),
      Cell::Blob(bytes) => String::from_utf8(bytes.clone()).ok(),
      _ => None,
   }
   .filter(|text| !text.is_empty())
}

async fn rows(query: String, args: Vec<String>) -> Vec<Vec<Cell>> {
   read_rows(query, args).await.unwrap_or_default()
}

/// The rows `query` finds, `None` when it fails.
async fn read_rows(query: String, args: Vec<String>) -> Option<Vec<Vec<Cell>>> {
   sql(query, args)
      .await
      .inspect_err(|err| write(Level::Warn, &format!("reading names: {err:?}")))
      .ok()
      .map(|rows| rows.rows)
}

/// The users a saved copy of the message carries: its author and whom it
/// mentions.
fn names_in(snapshot: &sunbird::plugin::json::Value, found: &mut Names) {
   let mut users = snapshot
      .get("mentions")
      .map(|mentions| mentions.items())
      .unwrap_or_default();
   users.extend(snapshot.get("author"));
   for user in users {
      let Some(id) = user.get("id").and_then(|id| id.unsigned()) else {
         continue;
      };
      let name = |key: &str| {
         user
            .get(key)
            .and_then(|value| value.text())
            .filter(|text| !text.is_empty())
      };
      if let Some(name) = name("global_name").or_else(|| name("username")) {
         found.users.insert(id, name);
      }
   }
}

/// Channels Phoenix keeps no row for, like threads, asked of Discord at most
/// this many per message.
const CHANNEL_REQUESTS: usize = 3;

/// Looks up the names the edit history of message `id` mentions in Phoenix's
/// cache, then draws it again.
async fn resolve_names(id: u64) {
   let Some((guild, channel, mentions, snapshot)) = STATE.with_borrow(|state| {
      let entry = state.seen.get(&id)?;
      Some((
         entry.guild,
         entry.channel,
         history_mentions(entry),
         entry.message.clone(),
      ))
   }) else {
      return;
   };
   // Messages from a channel's history carry no server id.
   let guild = match (guild, channel) {
      (Some(guild), _) => Some(guild),
      (None, Some(channel)) => {
         let guild = channel_guild(channel).await.flatten();
         STATE.with_borrow_mut(|state| {
            if let Some(entry) = state.seen.get_mut(&id) {
               entry.guild = entry.guild.or(guild);
            }
         });
         guild
      },
      (None, None) => None,
   };
   let mut found = Names::default();
   if let Some(snapshot) = snapshot
      .as_deref()
      .and_then(sunbird::plugin::json::Value::parse)
   {
      names_in(&snapshot, &mut found);
   }
   let users = mentions
      .iter()
      .filter_map(|mention| {
         match mention {
            markup::Mention::User(user) => Some(*user),
            _ => None,
         }
      })
      .collect::<Vec<_>>();
   if !users.is_empty() {
      let marks = vec!["?"; users.len()].join(",");
      let query = format!(
         "SELECT k, json_extract(CAST(v AS TEXT), '$.global_name'), json_extract(CAST(v AS TEXT), \
          '$.username') FROM users WHERE k IN ({marks})"
      );
      for row in rows(
         query,
         users.iter().map(|user| format!("{user:020}")).collect(),
      )
      .await
      {
         if let Some(user) = cell_text(row.first()).and_then(|key| key.parse::<u64>().ok())
            && let Some(name) = cell_text(row.get(1)).or_else(|| cell_text(row.get(2)))
         {
            found.users.insert(user, name);
         }
      }
      if let Some(guild) = guild {
         let query = format!(
            "SELECT k, json_extract(CAST(v AS TEXT), '$.nick') FROM members WHERE k IN ({marks})"
         );
         let keys = users
            .iter()
            .map(|user| format!("{guild:020}:{user:020}"))
            .collect();
         for row in rows(query, keys).await {
            if let Some(user) =
               cell_text(row.first()).and_then(|key| key.split_once(':')?.1.parse::<u64>().ok())
               && let Some(nick) = cell_text(row.get(1))
            {
               found.nicks.insert((guild, user), nick);
            }
         }
      }
   }
   if let Some(guild) = guild
      && mentions
         .iter()
         .any(|mention| matches!(mention, markup::Mention::Role(_)))
   {
      let query = "SELECT json_extract(CAST(v AS TEXT), '$.roles') FROM guilds WHERE k = ? LIMIT 1";
      let roles = rows(query.to_owned(), vec![format!("{guild:020}")])
         .await
         .first()
         .and_then(|row| cell_text(row.first()))
         .and_then(|text| sunbird::plugin::json::Value::parse(&text));
      // Phoenix keeps a server's roles as a list or by id.
      let roles = roles.map_or_else(Vec::new, |roles| {
         match roles.kind() {
            sunbird::plugin::json::Kind::Object => {
               roles.entries().into_iter().map(|(_, role)| role).collect()
            },
            _ => roles.items(),
         }
      });
      for role in roles {
         if let Some(role_id) = role.get("id").and_then(|id| id.unsigned())
            && let Some(name) = role.get("name").and_then(|name| name.text())
         {
            found.roles.insert(role_id, name);
         }
      }
   }
   let mut requests = 0;
   for mention in &mentions {
      let markup::Mention::Channel(channel) = *mention else {
         continue;
      };
      let query =
         "SELECT json_extract(CAST(v AS TEXT), '$.name') FROM channels WHERE k LIKE ? LIMIT 1";
      let cached = rows(query.to_owned(), vec![format!("%:{channel:020}")])
         .await
         .first()
         .and_then(|row| cell_text(row.first()));
      let name = match cached {
         Some(name) => Some(name),
         None if requests < CHANNEL_REQUESTS => {
            requests += 1;
            sunbird::plugin::discord::get(format!("/channels/{channel}"))
               .await
               .ok()
               .filter(|response| response.status == 200)
               .and_then(|response| sunbird::plugin::json::Value::parse(&response.body))
               .and_then(|value| value.get("name")?.text())
               .filter(|name| !name.is_empty())
         },
         None => None,
      };
      if let Some(name) = name {
         found.channels.insert(channel, name);
      }
   }
   NAMES.with_borrow_mut(|names| {
      if names.len() + found.len() > NAMES_LIMIT {
         *names = Names::default();
      }
      names.users.extend(found.users);
      names.nicks.extend(found.nicks);
      names.channels.extend(found.channels);
      names.roles.extend(found.roles);
   });
   history_changed(id);
}

fn define_settings() {
   let mut specs = Options::specs().to_vec();
   if !desktop() {
      // Only the desktop's message menu has the row.
      specs.retain(|spec| !spec.key.starts_with("hideMessageFromMessageLoggers"));
   }
   for (key, title, description) in [
      ("importLogs", "Import Logs", "Import Logs From File"),
      ("exportLogs", "Export Logs", "Export Logs From IndexedDB"),
      ("openLogs", "Open Logs", "Open Logs"),
      ("clearSaved", "Clear Logs", "Clear Logs"),
   ] {
      specs.push(Spec {
         key:         key.to_owned(),
         title:       title.to_owned(),
         description: Some(description.to_owned()),
         kind:        Kind::Button(None),
      });
   }
   sunbird::plugin::settings::define(&specs);
   let _ = call(
      Surface::SettingsPages.name(),
      SettingsPagesOp::StyleFields.name(),
      FIELDS,
   );
}
