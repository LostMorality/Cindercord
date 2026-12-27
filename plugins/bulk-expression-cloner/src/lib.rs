mod window;

use std::{
   cell::RefCell,
   collections::{
      HashSet,
      VecDeque,
   },
   rc::Rc,
};

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   discord::{
      RequestError,
      get,
   },
   discord_write::{
      StickerUpload,
      Write,
      WriteMethod,
      create_guild_sticker,
      send,
   },
   entities::{
      Message,
      StickerFormat,
   },
   host::{
      current_user,
      now,
      sleep,
   },
   http::{
      FetchError,
      Method as HttpMethod,
      Request as HttpRequest,
      fetch,
   },
   json::{
      Kind,
      Value as Json,
   },
   log::{
      Level,
      write,
   },
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::Place,
   ui::{
      Action,
      Choice,
      MenuAction,
      MenuSide,
      MenuTarget,
      MessageAction,
      add_menu_action,
      add_message_action,
      toast,
   },
};
use sunbird_sdk::{
   MenuRow,
   MenusKind,
   NoticesOp,
   Surface,
   ToastKind,
   toast_args,
};

const TAG_GUILD_MENU: u32 = 1;
const TAG_MESSAGE: u32 = 2;
const TAG_SURFACE_ROWS: u32 = 3;
const TAG_SURFACE_PRESSED: u32 = 4;
const TAG_MESSAGE_ROWS: u32 = 5;
const TAG_MESSAGE_PRESSED: u32 = 6;

const CHILD_PICK: u32 = 0;
const CHILD_ALL: u32 = 1;
const CHILD_PROGRESS: u32 = 2;

/// The message row's child that opens the picker with nothing ticked.
const CHILD_PICK_MORE: u32 = 1;

/// The message menu row's id, and its children's, on the `menus` surface.
const MESSAGE_ROW: &str = "bulk";
const CHILD_ID_CLONE: &str = "clone";
const CHILD_ID_STICKER: &str = "sticker";
const CHILD_ID_MORE: &str = "more";

/// The server menu row's id, and its children's, on the `menus` surface.
const GUILD_ROW: &str = "clone";
const CHILD_ID_PICK: &str = "pick";
const CHILD_ID_ALL: &str = "all";
const CHILD_ID_PROGRESS: &str = "progress";
const CHILD_ID_CANCEL: &str = "cancel";

const MAX_EMOJI_BYTES: usize = 256 * 1024;
const MAX_STICKER_BYTES: usize = 512 * 1024;
/// Static, animated and sticker slots of a new server.
const NEW_GUILD_SLOTS: [u32; 3] = [50, 50, 5];
const SLOT_KINDS: [&str; 3] = ["static", "animated", "sticker"];
const MAX_LOG_ENTRIES: usize = 500;
const MAX_RETRIES: u32 = 20;
const DEFAULT_SERVER_NAME: &str = "Expression Vault";

const ERR_MAX_EMOJIS: i64 = 30008;
const ERR_MAX_ANIMATED_EMOJIS: i64 = 30018;
const ERR_MAX_STICKERS: i64 = 30039;
const ERR_MISSING_ACCESS: i64 = 50001;
const ERR_MISSING_PERMISSIONS: i64 = 50013;

const STICKERS: &str = "https://media.discordapp.net/stickers/";
const EMOJI_LINK: &str = "https://cdn.discordapp.com/emojis/";

const PERM_ADMINISTRATOR: u64 = 1 << 3;
const PERM_CREATE_GUILD_EXPRESSIONS: u64 = 1 << 43;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum GlassMode {
   #[choice(value = "auto", label = "Auto (detect from your theme)")]
   Auto,
   #[choice(value = "on", label = "Always translucent")]
   On,
   #[choice(value = "off", label = "Always solid")]
   Off,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "uploadDelay",
      title = "Upload Delay",
      description = "Delay between uploads in milliseconds. Rate limits are handled automatically \
                     either way; a small delay just hits them less often.",
      default = 1500.0
   )]
   upload_delay:            f64,
   #[setting(
      key = "skipDuplicates",
      title = "Skip Duplicates",
      description = "Skip emojis/stickers whose name already exists in the destination",
      default = true
   )]
   skip_duplicates:         bool,
   #[setting(
      key = "createOverflowServers",
      title = "Create Overflow Servers",
      description = "When the destination runs out of slots, create new servers and keep going",
      default = true
   )]
   create_overflow_servers: bool,
   #[setting(
      key = "maxOverflowServers",
      title = "Max Overflow Servers",
      description = "Maximum number of extra servers a single clone may create",
      default = 5.0
   )]
   max_overflow_servers:    f64,
   #[setting(
      key = "glassMode",
      title = "Glass Mode",
      description = "Translucent cloner window for glass/transparent themes",
      default = GlassMode::Auto
   )]
   glass_mode:              GlassMode,
   #[setting(
      key = "newServerName",
      title = "New Server Name",
      description = "Default name for servers created by the cloner",
      default = "Expression Vault"
   )]
   new_server_name:         String,
}

/// What a sticker's picture is, `None` for an emoji.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sticker {
   Png,
   Lottie,
   Gif,
}

impl Sticker {
   const fn extension(self) -> &'static str {
      match self {
         Self::Png => "png",
         Self::Lottie => "json",
         Self::Gif => "gif",
      }
   }
}

/// What only stickers have.
struct About {
   description: String,
   /// The emoji it stands for.
   tags:        String,
}

#[derive(Clone)]
struct Item {
   id:       u64,
   name:     String,
   animated: bool,
   sticker:  Option<Sticker>,
   about:    Option<Rc<About>>,
   /// The server it is from, unknown for one only seen in a message.
   guild:    Option<u64>,
}

impl Item {
   const fn emoji(id: u64, name: String, animated: bool, guild: Option<u64>) -> Self {
      Self {
         id,
         name,
         animated,
         sticker: None,
         about: None,
         guild,
      }
   }

   /// Which of [`SLOT_KINDS`] it takes up.
   const fn slot(&self) -> usize {
      if self.sticker.is_some() {
         2
      } else if self.animated {
         1
      } else {
         0
      }
   }

   fn upload_name(&self) -> String {
      if self.sticker.is_some() {
         sanitize_sticker_name(&self.name)
      } else {
         sanitize_emoji_name(&self.name)
      }
   }
}

/// Where a clone starts to put its items.
enum Target {
   New(String),
   Existing(u64),
}

struct Destination {
   id:            u64,
   name:          String,
   /// Free slots, in the order of [`SLOT_KINDS`].
   free:          [u32; 3],
   emoji_names:   HashSet<String>,
   sticker_names: HashSet<String>,
   icon:          Option<String>,
}

impl Destination {
   const fn names(&mut self, sticker: bool) -> &mut HashSet<String> {
      if sticker {
         &mut self.sticker_names
      } else {
         &mut self.emoji_names
      }
   }

   fn has_name(&self, sticker: bool, name: &str) -> bool {
      if sticker {
         self.sticker_names.contains(name)
      } else {
         self.emoji_names.contains(name)
      }
   }
}

#[derive(Clone, PartialEq, Eq)]
enum Status {
   Running,
   Done,
   Cancelled,
   Failed(String),
}

struct LogEntry {
   outcome: Outcome,
   message: String,
   item:    Option<Item>,
}

/// A server a job fills.
struct Filled {
   id:      u64,
   name:    String,
   icon:    Option<String>,
   created: bool,
}

struct Job {
   status:        Status,
   total:         usize,
   processed:     usize,
   succeeded:     usize,
   skipped:       usize,
   failed:        usize,
   current:       Option<Item>,
   waiting_until: Option<u64>,
   filled:        Vec<Filled>,
   log:           VecDeque<LogEntry>,
   /// How many lines were ever logged, those `log` let go of included.
   logged:        usize,
   started_at:    u64,
   finished_at:   Option<u64>,
   cancel:        bool,
   /// The account that started it, which every request belongs to.
   account:       Option<u64>,
}

impl Job {
   fn new(total: usize) -> Self {
      Self {
         status: Status::Running,
         total,
         processed: 0,
         succeeded: 0,
         skipped: 0,
         failed: 0,
         current: None,
         waiting_until: None,
         filled: Vec::new(),
         log: VecDeque::new(),
         logged: 0,
         started_at: now(),
         finished_at: None,
         cancel: false,
         account: current_user(),
      }
   }

   fn running(&self) -> bool {
      self.status == Status::Running
   }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Outcome {
   Info,
   Success,
   Skipped,
   Failed,
}

struct JobPlan {
   items:        Vec<Item>,
   target:       Target,
   /// What servers made once the destination is full are named.
   base_name:    String,
   skip:         bool,
   overflow:     bool,
   max_overflow: u32,
   delay_ms:     u32,
}

thread_local! {
   static JOB: RefCell<Option<Job>> = const { RefCell::new(None) };
   static ACTIONS: RefCell<Vec<Action>> = const { RefCell::new(Vec::new()) };
   static LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
}

struct ApiError {
   status:      Option<u16>,
   code:        Option<i64>,
   retry_after: Option<f64>,
   message:     String,
   captcha:     bool,
}

impl ApiError {
   fn plain(message: impl Into<String>) -> Self {
      Self {
         status:      None,
         code:        None,
         retry_after: None,
         message:     message.into(),
         captcha:     false,
      }
   }

   fn cancelled() -> Self {
      Self::plain("Cancelled")
   }
}

fn first_field_error(errors: &Json, path: &mut Vec<String>) -> Option<String> {
   if errors.kind() != Kind::Object {
      return None;
   }
   let own = errors
      .get("_errors")
      .and_then(|list| list.items().into_iter().next())
      .and_then(|first| first.get("message"))
      .and_then(|message| message.text());
   if let Some(own) = own {
      return Some(if path.is_empty() {
         own
      } else {
         format!("{}: {own}", path.join("."))
      });
   }
   for (key, value) in errors.entries() {
      if key == "_errors" {
         continue;
      }
      path.push(key);
      let found = first_field_error(&value, path);
      path.pop();
      if found.is_some() {
         return found;
      }
   }
   None
}

fn parse_error(status: u16, body: &str) -> ApiError {
   let json = Json::parse(body).filter(|json| json.kind() == Kind::Object);
   let field = |key: &str| json.as_ref().and_then(|json| json.get(key));
   let captcha = field("captcha_key").is_some() || field("captcha_sitekey").is_some();
   let message = if captcha {
      "Discord asked for a captcha. Do this step manually in the client, then retry".to_owned()
   } else {
      field("errors")
         .and_then(|errors| first_field_error(&errors, &mut Vec::new()))
         .or_else(|| field("message").and_then(|message| message.text()))
         .unwrap_or_else(|| format!("HTTP {status}"))
   };
   ApiError {
      status: Some(status),
      code: field("code").and_then(|code| code.integer()),
      retry_after: field("retry_after").and_then(|after| after.number()),
      message,
      captcha,
   }
}

fn request_error_text(err: &RequestError) -> &'static str {
   match err {
      RequestError::NoSessionYet => "Discord isn't signed in yet",
      RequestError::BadPath => "Bad request path",
      RequestError::Network => "Couldn't reach Discord",
   }
}

/// Why a sticker didn't go out, where the host names a [`RequestError`].
fn refused_sticker(why: String) -> String {
   [
      ("NoSessionYet", RequestError::NoSessionYet),
      ("BadPath", RequestError::BadPath),
      ("Network", RequestError::Network),
   ]
   .into_iter()
   .find(|(name, _)| why.ends_with(name))
   .map_or(why, |(_, err)| request_error_text(&err).to_owned())
}

fn job_cancelled() -> bool {
   JOB.with_borrow(|job| job.as_ref().is_some_and(|job| job.cancel))
}

/// Cancels the job when another account came to the front since it started,
/// which the client can know before `account_switched` runs.
fn leave_other_account() {
   let switched = JOB.with_borrow(|job| {
      job.as_ref()
         .and_then(|job| job.account)
         .is_some_and(|account| current_user().is_some_and(|front| front != account))
   });
   if switched {
      cancel_job();
   }
}

fn waiting() -> bool {
   JOB.with_borrow(|job| job.as_ref().is_some_and(|job| job.waiting_until.is_some()))
}

/// Waits `ms`, waking early when `cancellable` and the job is cancelled. False
/// when cancelled.
async fn pause(ms: u64, cancellable: bool) -> bool {
   let until = now().saturating_add(ms);
   let mut shown = None;
   loop {
      if cancellable && job_cancelled() {
         return false;
      }
      let left = until.saturating_sub(now());
      if left == 0 {
         return true;
      }
      // The window counts a rate limit down.
      let second = left.div_ceil(1000);
      if shown.replace(second) != Some(second) && waiting() {
         window::job_changed();
      }
      sleep(u32::try_from(left.min(250)).unwrap_or(250)).await;
   }
}

#[derive(Clone, Copy)]
enum Call<'a> {
   Get(&'a str),
   /// JSON to a path.
   Post(&'a str, &'a str),
   /// A sticker to a server.
   Sticker(u64, &'a StickerUpload),
}

/// One Discord API call, retried through rate limits. A 2xx body comes back
/// parsed.
async fn api(request: Call<'_>, cancellable: bool) -> Result<Json, ApiError> {
   for attempt in 0.. {
      if cancellable {
         leave_other_account();
         if job_cancelled() {
            return Err(ApiError::cancelled());
         }
      }
      let unsent = |err| ApiError::plain(request_error_text(&err));
      let result = match request {
         Call::Get(path) => get(path.to_owned()).await.map_err(unsent),
         Call::Post(path, body) => {
            send(Write {
               method: WriteMethod::Post,
               path:   path.to_owned(),
               body:   Some(body.to_owned()),
            })
            .await
            .map_err(unsent)
         },
         Call::Sticker(guild, sticker) => {
            create_guild_sticker(guild, sticker.clone())
               .await
               .map_err(|err| ApiError::plain(refused_sticker(err)))
         },
      };
      let response = result?;
      if (200..300).contains(&response.status) {
         return Ok(Json::parse(&response.body).unwrap_or_else(|| {
            Json::parse("null").unwrap_or_else(|| unreachable!("null parses"))
         }));
      }
      let error = parse_error(response.status, &response.body);
      if response.status != 429 || attempt >= MAX_RETRIES {
         return Err(error);
      }
      let wait_ms = (error.retry_after.unwrap_or(5.0).max(0.0) * 1000.0).ceil() as u64 + 250;
      // Only the job's own calls can be cancelled, and only they hold it up.
      if cancellable {
         set_waiting(Some(now().saturating_add(wait_ms)));
      }
      let finished = pause(wait_ms, cancellable).await;
      if cancellable {
         set_waiting(None);
      }
      if !finished {
         return Err(ApiError::cancelled());
      }
   }
   Err(ApiError::plain("Too many retries"))
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64(bytes: &[u8]) -> String {
   let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
   for chunk in bytes.chunks(3) {
      let b = [
         chunk[0],
         *chunk.get(1).unwrap_or(&0),
         *chunk.get(2).unwrap_or(&0),
      ];
      let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
      out.push(char::from(BASE64[(n >> 18) as usize & 63]));
      out.push(char::from(BASE64[(n >> 12) as usize & 63]));
      out.push(if chunk.len() > 1 {
         char::from(BASE64[(n >> 6) as usize & 63])
      } else {
         '='
      });
      out.push(if chunk.len() > 2 {
         char::from(BASE64[n as usize & 63])
      } else {
         '='
      });
   }
   out
}

fn json_string(text: &str) -> String {
   let mut out = String::with_capacity(text.len() + 2);
   out.push('"');
   for ch in text.chars() {
      match ch {
         '"' => out.push_str("\\\""),
         '\\' => out.push_str("\\\\"),
         '\n' => out.push_str("\\n"),
         '\r' => out.push_str("\\r"),
         '\t' => out.push_str("\\t"),
         ch if u32::from(ch) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(ch))),
         ch => out.push(ch),
      }
   }
   out.push('"');
   out
}

fn source_url(item: &Item, size: u32) -> String {
   if let Some(sticker) = item.sticker {
      return format!(
         "{STICKERS}{}.{}?size={size}&lossless=true&animated=true",
         item.id,
         sticker.extension()
      );
   }
   format!(
      "https://cdn.discordapp.com/emojis/{}.webp?size={size}&lossless=true&animated={}",
      item.id, item.animated
   )
}

fn picture_kind(bytes: &[u8]) -> &'static str {
   if bytes.starts_with(b"\x89PNG") {
      "image/png"
   } else if bytes.starts_with(b"GIF8") {
      "image/gif"
   } else {
      "image/webp"
   }
}

/// The item's picture, at the largest CDN size under Discord's upload limit.
async fn download(item: &Item) -> Result<Vec<u8>, String> {
   let most = if item.sticker.is_some() {
      MAX_STICKER_BYTES
   } else {
      MAX_EMOJI_BYTES
   };
   let mut size = 4096;
   while size >= 16 {
      if job_cancelled() {
         return Err("Cancelled".to_owned());
      }
      let response = fetch(HttpRequest {
         method:  HttpMethod::Get,
         url:     source_url(item, size),
         headers: vec![],
         body:    None,
      })
      .await;
      match response {
         Ok(response) if response.status == 200 => {
            if response.body.len() <= most {
               return Ok(response.body);
            }
         },
         Ok(response) => return Err(format!("Download failed (HTTP {})", response.status)),
         Err(FetchError::TooLarge) => {},
         Err(err) => return Err(format!("Download failed: {}", String::from(err))),
      }
      size /= 2;
   }
   Err(format!(
      "Too large to fit in {} KB at any size",
      most / 1024
   ))
}

/// What an item is uploaded as.
enum Payload {
   /// The JSON that makes an emoji.
   Emoji(String),
   Sticker(StickerUpload),
}

impl Payload {
   fn new(item: &Item, name: &str, bytes: Vec<u8>) -> Self {
      let Some(kind) = item.sticker else {
         let image = format!("data:{};base64,{}", picture_kind(&bytes), base64(&bytes));
         return Self::Emoji(format!(
            "{{\"name\":{},\"image\":{},\"roles\":[]}}",
            json_string(name),
            json_string(&image)
         ));
      };
      let (description, tags) = item
         .about
         .as_deref()
         .map_or(("", ""), |about| (&about.description, &about.tags));
      Self::Sticker(StickerUpload {
         name: name.to_owned(),
         description: sanitize_sticker_description(description),
         tags: sanitize_sticker_tags(tags, name),
         format: match kind {
            Sticker::Png => StickerFormat::Png,
            Sticker::Lottie => StickerFormat::Lottie,
            Sticker::Gif => StickerFormat::Gif,
         },
         bytes,
      })
   }

   async fn send(&self, guild: u64) -> Result<Json, ApiError> {
      match self {
         Self::Emoji(body) => api(Call::Post(&format!("/guilds/{guild}/emojis"), body), true).await,
         Self::Sticker(sticker) => api(Call::Sticker(guild, sticker), true).await,
      }
   }
}

fn sanitize_emoji_name(raw: &str) -> String {
   let base = raw.split('~').next().unwrap_or(raw);
   let mut name = base
      .chars()
      .map(|ch| {
         if ch.is_ascii_alphanumeric() || ch == '_' {
            ch
         } else {
            '_'
         }
      })
      .take(32)
      .collect::<String>();
   if !name.chars().any(|ch| ch.is_ascii_alphanumeric()) {
      name = "emoji".to_owned();
   }
   while name.len() < 2 {
      name.push('_');
   }
   name
}

/// The first `most` characters without the space around them.
fn cut(raw: &str, most: usize) -> String {
   raw.trim().chars().take(most).collect()
}

fn sanitize_sticker_name(raw: &str) -> String {
   let mut name = cut(raw, 30);
   while name.chars().count() < 2 {
      name.push('_');
   }
   name
}

/// Discord takes no description of one character.
fn sanitize_sticker_description(raw: &str) -> String {
   let text = cut(raw, 100);
   if text.chars().count() < 2 {
      String::new()
   } else {
      text
   }
}

fn sanitize_sticker_tags(raw: &str, name: &str) -> String {
   match cut(raw, 200) {
      empty if empty.is_empty() => name.to_owned(),
      tags => tags,
   }
}

fn sanitize_server_name(raw: &str) -> String {
   raw.trim().chars().take(100).collect()
}

fn emoji_item(value: &Json, guild: Option<u64>) -> Option<Item> {
   let id = value
      .get("id")
      .and_then(|id| id.unsigned())
      .filter(|&id| id != 0)?;
   let name = value
      .get("name")
      .and_then(|name| name.text())
      .unwrap_or_else(|| "emoji".to_owned());
   let animated = value
      .get("animated")
      .and_then(|flag| flag.boolean())
      .unwrap_or(false);
   Some(Item::emoji(id, name, animated, guild))
}

fn sticker_item(value: &Json, guild: Option<u64>) -> Option<Item> {
   let format = value.get("format_type").and_then(|format| format.integer());
   let words = |key: &str| {
      value
         .get(key)
         .and_then(|words| words.text())
         .unwrap_or_default()
   };
   Some(Item {
      id: value
         .get("id")
         .and_then(|id| id.unsigned())
         .filter(|&id| id != 0)?,
      name: value.get("name")?.text()?,
      animated: false,
      sticker: Some(match format {
         Some(3) => Sticker::Lottie,
         Some(4) => Sticker::Gif,
         _ => Sticker::Png,
      }),
      about: Some(Rc::new(About {
         description: words("description"),
         tags:        words("tags"),
      })),
      guild: guild.or_else(|| value.get("guild_id")?.unsigned()),
   })
}

/// Custom emojis in message text, `<:name:id>`, `<a:name:id>` and links to an
/// emoji's picture, once each.
fn emojis_in(content: &str) -> Vec<Item> {
   let mut items = Vec::new();
   let mut seen = HashSet::new();
   let mut rest = content;
   while let Some(start) = rest.find('<') {
      rest = &rest[start + 1..];
      let Some(end) = rest.find('>') else {
         break;
      };
      let inner = &rest[..end];
      let (animated, body) = match inner.strip_prefix("a:") {
         Some(body) => (true, body),
         None => {
            match inner.strip_prefix(':') {
               Some(body) => (false, body),
               None => continue,
            }
         },
      };
      let Some((name, id)) = body.rsplit_once(':') else {
         continue;
      };
      let name_ok = !name.is_empty()
         && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '~');
      let Ok(id) = id.parse::<u64>() else {
         continue;
      };
      if name_ok && id != 0 && seen.insert(id) {
         items.push(Item::emoji(id, name.to_owned(), animated, None));
      }
      rest = &rest[end + 1..];
   }
   for link in content.split(EMOJI_LINK).skip(1) {
      let link = link
         .split(|ch: char| ch.is_whitespace() || matches!(ch, '>' | ')' | '<'))
         .next()
         .unwrap_or_default();
      let digits = link
         .find(|ch: char| !ch.is_ascii_digit())
         .unwrap_or(link.len());
      let (id, tail) = link.split_at(digits);
      let Some(id) = id.parse::<u64>().ok().filter(|&id| id != 0) else {
         continue;
      };
      if !tail.starts_with('.') || !seen.insert(id) {
         continue;
      }
      let (ext, query) = tail.split_once('?').unwrap_or((tail, ""));
      let param = |key: &str| {
         query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(name, _)| *name == key)
            .map(|(_, value)| value)
      };
      let name = param("name")
         .filter(|name| !name.is_empty())
         .unwrap_or("cloned_emoji");
      let animated = ext == ".gif" || param("animated") == Some("true");
      items.push(Item::emoji(id, name.to_owned(), animated, None));
   }
   items
}

/// `2/3 cloned (1 failed)`.
fn summary(job: &Job) -> String {
   let tail = [
      (job.failed > 0).then(|| format!("{} failed", job.failed)),
      (job.skipped > 0).then(|| format!("{} skipped", job.skipped)),
   ]
   .into_iter()
   .flatten()
   .collect::<Vec<_>>()
   .join(", ");
   if tail.is_empty() {
      format!("{}/{} cloned", job.succeeded, job.total)
   } else {
      format!("{}/{} cloned ({tail})", job.succeeded, job.total)
   }
}

fn show_toast(text: &str, kind: ToastKind) {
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

fn log(outcome: Outcome, message: &str, item: Option<&Item>) {
   JOB.with_borrow_mut(|job| {
      let Some(job) = job.as_mut() else {
         return;
      };
      match outcome {
         Outcome::Success => job.succeeded += 1,
         Outcome::Skipped => job.skipped += 1,
         Outcome::Failed => job.failed += 1,
         Outcome::Info => {},
      }
      if job.log.len() >= MAX_LOG_ENTRIES {
         job.log.pop_front();
      }
      job.logged += 1;
      job.log.push_back(LogEntry {
         outcome,
         message: message.to_owned(),
         item: item.cloned(),
      });
   });
   window::job_changed();
}

fn set_waiting(until: Option<u64>) {
   JOB.with_borrow_mut(|job| {
      if let Some(job) = job.as_mut() {
         job.waiting_until = until;
      }
   });
   window::job_changed();
}

/// How many emojis of each kind a server holds. Discord counts bought and
/// boosted slots in `additional`, which not every answer has, so the boost
/// tier counts too.
fn emoji_slots(tier: i64, more_emoji: bool, additional: u32) -> u32 {
   let by_tier = match tier {
      1 => 100,
      2 => 150,
      3 => 250,
      _ => 50,
   };
   by_tier
      .max(if more_emoji { 200 } else { 50 })
      .max(50 + additional)
}

fn has_feature(features: Option<&Json>, name: &str) -> bool {
   features.is_some_and(|features| {
      features
         .items()
         .iter()
         .any(|feature| feature.text().as_deref() == Some(name))
   })
}

fn additional_emoji(premium: Option<&Json>) -> u32 {
   premium
      .and_then(|premium| premium.get("additional_emoji_slots")?.unsigned())
      .and_then(|slots| u32::try_from(slots).ok())
      .unwrap_or(0)
}

fn slots_for(guild: &Json) -> u32 {
   emoji_slots(
      guild
         .get("premium_tier")
         .and_then(|tier| tier.integer())
         .unwrap_or(0),
      has_feature(guild.get("features").as_ref(), "MORE_EMOJI"),
      additional_emoji(guild.get("premium_features").as_ref()),
   )
}

/// How many stickers a server holds.
fn sticker_slots(tier: i64, more_stickers: bool) -> u32 {
   match tier {
      3 if more_stickers => 120,
      1 => 15,
      2 => 30,
      3 => 60,
      _ => 5,
   }
}

async fn existing_destination(guild_id: u64, stickers: bool) -> Result<Destination, ApiError> {
   let guild = api(Call::Get(&format!("/guilds/{guild_id}")), true).await?;
   let max = slots_for(&guild);
   let emojis = match guild.get("emojis") {
      Some(list) if list.kind() == Kind::Array => list,
      _ => api(Call::Get(&format!("/guilds/{guild_id}/emojis")), true).await?,
   };
   let (mut still, mut animated) = (0u32, 0u32);
   let mut emoji_names = HashSet::new();
   for emoji in emojis.items() {
      if let Some(name) = emoji.get("name").and_then(|name| name.text()) {
         emoji_names.insert(name.to_lowercase());
      }
      if emoji.get("managed").and_then(|flag| flag.boolean()) == Some(true) {
         continue;
      }
      if emoji.get("animated").and_then(|flag| flag.boolean()) == Some(true) {
         animated += 1;
      } else {
         still += 1;
      }
   }
   let kept = match guild.get("stickers") {
      Some(list) if list.kind() == Kind::Array => list.items(),
      _ if stickers => {
         api(Call::Get(&format!("/guilds/{guild_id}/stickers")), true)
            .await?
            .items()
      },
      _ => Vec::new(),
   };
   let tier = guild
      .get("premium_tier")
      .and_then(|tier| tier.integer())
      .unwrap_or(0);
   let most = sticker_slots(tier, has_feature(guild.get("features").as_ref(), "MORE_STICKERS"));
   Ok(Destination {
      id: guild_id,
      name: guild
         .get("name")
         .and_then(|name| name.text())
         .unwrap_or_else(|| guild_id.to_string()),
      free: [
         max.saturating_sub(still),
         max.saturating_sub(animated),
         most.saturating_sub(u32::try_from(kept.len()).unwrap_or(u32::MAX)),
      ],
      emoji_names,
      sticker_names: kept
         .iter()
         .filter_map(|sticker| Some(sticker.get("name")?.text()?.to_lowercase()))
         .collect(),
      icon: guild.get("icon").and_then(|icon| icon.text()),
   })
}

async fn create_destination(name: &str) -> Result<Destination, ApiError> {
   let clean = match sanitize_server_name(name) {
      empty if empty.is_empty() => DEFAULT_SERVER_NAME.to_owned(),
      clean => clean,
   };
   log(
      Outcome::Info,
      &format!("Creating server \"{clean}\"\u{2026}"),
      None,
   );
   let body = format!(
      "{{\"name\":{},\"icon\":null,\"channels\":[],\"system_channel_id\":null}}",
      json_string(&clean)
   );
   let guild = api(Call::Post("/guilds", &body), true)
      .await
      .map_err(|err| {
         if job_cancelled() || err.status.is_some_and(|status| status < 500) {
            return err;
         }
         // It can exist even though the answer got lost, so asking again could
         // make a second one.
         write(
            Level::Warn,
            &format!(
               "no clear answer about the new server: {:?} {}",
               err.status, err.message
            ),
         );
         ApiError {
            message: "Discord didn't confirm the new server. Check your server list before trying \
                      again"
               .to_owned(),
            ..err
         }
      })?;
   let id = guild
      .get("id")
      .and_then(|id| id.unsigned())
      .ok_or_else(|| ApiError::plain("Discord didn't return the new server"))?;
   let created = guild
      .get("name")
      .and_then(|name| name.text())
      .unwrap_or(clean);
   log(
      Outcome::Info,
      &format!("Created server \"{created}\""),
      None,
   );
   JOB.with_borrow_mut(|job| {
      if let Some(job) = job.as_mut() {
         job.filled.push(Filled {
            id,
            name: created.clone(),
            icon: None,
            created: true,
         });
      }
   });
   Ok(Destination {
      id,
      name: created,
      free: NEW_GUILD_SLOTS,
      emoji_names: HashSet::new(),
      sticker_names: HashSet::new(),
      icon: None,
   })
}

fn overflow_name(base: &str, index: u32) -> String {
   let base = match sanitize_server_name(base) {
      empty if empty.is_empty() => DEFAULT_SERVER_NAME.to_owned(),
      base => base,
   };
   if index <= 1 {
      base
   } else {
      format!("{base} {index}")
   }
}

struct Runner {
   plan:         JobPlan,
   destinations: Vec<Destination>,
   /// How many extra servers were made.
   created:      u32,
   /// Whether making an extra server failed for good.
   no_more:      bool,
}

impl Runner {
   /// `Err` only once the job is cancelled.
   async fn destination_for(&mut self, slot: usize) -> Result<Option<usize>, ApiError> {
      if let Some(index) = self
         .destinations
         .iter()
         .position(|dest| dest.free[slot] > 0)
      {
         return Ok(Some(index));
      }
      if !self.plan.overflow || self.no_more || self.created >= self.plan.max_overflow {
         return Ok(None);
      }
      let first_was_created = matches!(self.plan.target, Target::New(_));
      let index = self.created + 1 + u32::from(first_was_created);
      let name = overflow_name(&self.plan.base_name, index);
      match create_destination(&name).await {
         Ok(dest) => {
            self.created += 1;
            self.destinations.push(dest);
            Ok(Some(self.destinations.len() - 1))
         },
         Err(err) if job_cancelled() => Err(err),
         Err(err) => {
            // Later items may still fit in the servers there already are.
            self.no_more = true;
            write(
               Level::Warn,
               &format!("no extra server: {:?} {}", err.status, err.message),
            );
            let line = format!("No more extra servers: {}", err.message);
            log(Outcome::Info, &line, None);
            Ok(None)
         },
      }
   }

   /// Whether an upload was sent, so the others don't wait for the upload
   /// delay. `Err` only for errors that end the whole job.
   async fn clone_one(&mut self, item: &Item) -> Result<bool, ApiError> {
      let name = item.upload_name();
      let lower = name.to_lowercase();
      let sticker = item.sticker.is_some();
      let slot = item.slot();
      let kind = SLOT_KINDS[slot];
      if self.plan.skip
         && let Some(dest) = self
            .destinations
            .iter()
            .find(|dest| dest.has_name(sticker, &lower))
      {
         log(
            Outcome::Skipped,
            &format!("\"{name}\" already exists in {}", dest.name),
            Some(item),
         );
         return Ok(false);
      }

      let payload = match download(item).await {
         Ok(bytes) => Payload::new(item, &name, bytes),
         Err(_) if job_cancelled() => return Err(ApiError::cancelled()),
         Err(err) => {
            log(Outcome::Failed, &err, Some(item));
            return Ok(false);
         },
      };

      let mut sent = false;
      loop {
         let Some(index) = self.destination_for(slot).await? else {
            log(
               Outcome::Skipped,
               &format!("No free {kind} slots left"),
               Some(item),
            );
            return Ok(sent);
         };
         sent = true;
         let dest_id = self.destinations[index].id;
         match payload.send(dest_id).await {
            Ok(_) => {
               let dest = &mut self.destinations[index];
               dest.free[slot] = dest.free[slot].saturating_sub(1);
               dest.names(sticker).insert(lower);
               log(
                  Outcome::Success,
                  &format!("Cloned to {}", dest.name),
                  Some(item),
               );
               return Ok(true);
            },
            Err(err) if job_cancelled() || err.captcha => return Err(err),
            Err(err) => {
               let dest = &mut self.destinations[index];
               match err.code {
                  Some(ERR_MAX_EMOJIS | ERR_MAX_ANIMATED_EMOJIS | ERR_MAX_STICKERS) => {
                     dest.free[slot] = 0;
                     let line = format!("{} is out of {kind} slots", dest.name);
                     log(Outcome::Info, &line, None);
                  },
                  Some(ERR_MISSING_ACCESS | ERR_MISSING_PERMISSIONS) => {
                     return Err(ApiError {
                        message: format!("You can't add expressions to {} anymore", dest.name),
                        ..err
                     });
                  },
                  _ => {
                     write(
                        Level::Warn,
                        &format!("upload failed: {:?} {}", err.status, err.message),
                     );
                     log(Outcome::Failed, &err.message, Some(item));
                     return Ok(true);
                  },
               }
            },
         }
      }
   }

   async fn run(mut self) -> Status {
      let first = match &self.plan.target {
         Target::New(name) => create_destination(name).await,
         Target::Existing(guild_id) => {
            let stickers = self.plan.items.iter().any(|item| item.sticker.is_some());
            existing_destination(*guild_id, stickers).await.inspect(|dest| {
               JOB.with_borrow_mut(|job| {
                  if let Some(job) = job.as_mut() {
                     job.filled.push(Filled {
                        id:      dest.id,
                        name:    dest.name.clone(),
                        icon:    dest.icon.clone(),
                        created: false,
                     });
                  }
               });
            })
         },
      };
      match first {
         Ok(dest) => self.destinations.push(dest),
         Err(err) => return self.stopped(err),
      }

      let items = std::mem::take(&mut self.plan.items);
      let count = items.len();
      for (index, item) in items.iter().enumerate() {
         if job_cancelled() {
            return Status::Cancelled;
         }
         JOB.with_borrow_mut(|job| {
            if let Some(job) = job.as_mut() {
               job.current = Some(item.clone());
            }
         });
         window::job_changed();
         let sent = match self.clone_one(item).await {
            Ok(sent) => sent,
            Err(err) => return self.stopped(err),
         };
         JOB.with_borrow_mut(|job| {
            if let Some(job) = job.as_mut() {
               job.processed += 1;
            }
         });
         window::job_changed();
         if sent
            && self.plan.delay_ms > 0
            && index + 1 < count
            && !pause(u64::from(self.plan.delay_ms), true).await
         {
            return Status::Cancelled;
         }
      }
      if job_cancelled() {
         Status::Cancelled
      } else {
         Status::Done
      }
   }

   fn stopped(&self, err: ApiError) -> Status {
      if job_cancelled() {
         return Status::Cancelled;
      }
      log(Outcome::Failed, &err.message, None);
      Status::Failed(err.message)
   }
}

fn finish(status: Status) {
   let done = JOB.with_borrow_mut(|job| {
      let job = job.as_mut()?;
      job.status = status.clone();
      job.current = None;
      job.waiting_until = None;
      job.finished_at = Some(now());
      Some((summary(job), job.failed))
   });
   window::job_changed();
   let Some((summary, failed)) = done else {
      return;
   };
   match status {
      Status::Failed(reason) => {
         show_toast(
            &format!("Expression clone stopped: {reason}"),
            ToastKind::Critical,
         )
      },
      Status::Cancelled => {
         show_toast(
            &format!("Expression clone cancelled: {summary}"),
            ToastKind::Message,
         )
      },
      Status::Done | Status::Running => {
         show_toast(
            &format!("Expression clone finished: {summary}"),
            if failed > 0 {
               ToastKind::Critical
            } else {
               ToastKind::Success
            },
         )
      },
   }
}

fn job_running() -> bool {
   JOB.with_borrow(|job| job.as_ref().is_some_and(Job::running))
}

async fn start_job(plan: JobPlan) {
   JOB.set(Some(Job::new(plan.items.len())));
   window::show_progress();
   let runner = Runner {
      plan,
      destinations: Vec::new(),
      created: 0,
      no_more: false,
   };
   let status = runner.run().await;
   finish(status);
}

fn cancel_job() {
   JOB.with_borrow_mut(|job| {
      if let Some(job) = job.as_mut()
         && job.running()
      {
         job.cancel = true;
      }
   });
}

/// The server menu's row with the original's children: the progress entry
/// only once a clone has run, the cancel entry only while one runs.
fn guild_rows() -> String {
   let running = job_running();
   let ran = JOB.with_borrow(Option::is_some);
   let mut children = vec![
      format!(r#"{{"id":"{CHILD_ID_PICK}","label":"Pick Emojis & Stickers…"}}"#),
      format!(r#"{{"id":"{CHILD_ID_ALL}","label":"Clone Everything…"}}"#),
   ];
   if ran {
      let label = if running {
         "View Clone Progress"
      } else {
         "View Last Clone"
      };
      children.push(format!(
         r#"{{"id":"{CHILD_ID_PROGRESS}","label":"{label}"}}"#
      ));
   }
   if running {
      children.push(format!(
         r#"{{"id":"{CHILD_ID_CANCEL}","label":"Cancel Running Clone","danger":true}}"#
      ));
   }
   format!(
      r#"[{{"id":"{GUILD_ROW}","label":"Clone Expressions","group":["privacy"],"order":1,"children":[{}]}}]"#,
      children.join(",")
   )
}

/// The emojis and the stickers of the message a menu is on. A sticker that is
/// no picture can't be uploaded and is left out.
fn menu_items(payload: &str) -> [Vec<Item>; 2] {
   let message = Json::parse(payload)
      .and_then(|payload| payload.get("context")?.get("message"))
      .filter(|message| message.kind() == Kind::Object);
   let Some(message) = message else {
      return [Vec::new(), Vec::new()];
   };
   let emojis = message
      .get("content")
      .and_then(|content| content.text())
      .map_or_else(Vec::new, |content| emojis_in(&content));
   let stickers = message.get("sticker_items").map_or_else(Vec::new, |list| {
      list
         .items()
         .iter()
         .filter_map(|sticker| sticker_item(sticker, None))
         .filter(|sticker| sticker.sticker != Some(Sticker::Lottie))
         .collect()
   });
   [emojis, stickers]
}

/// The message menu's row, on messages with an emoji or sticker to clone.
fn message_rows(payload: &str) -> String {
   let [emojis, stickers] = menu_items(payload);
   let Some(first) = emojis.first().or_else(|| stickers.first()) else {
      return "[]".to_owned();
   };
   let clones = [
      (CHILD_ID_CLONE, "Emoji", !emojis.is_empty()),
      (CHILD_ID_STICKER, "Sticker", !stickers.is_empty()),
   ]
   .into_iter()
   .filter(|&(.., there)| there)
   .map(|(id, noun, _)| format!(r#"{{"id":"{id}","label":"Clone {noun}…"}},"#))
   .collect::<String>();
   let more = window::source_name(first.id).map_or_else(
      || "Pick more expressions…".to_owned(),
      |server| format!("Pick more from {server}…"),
   );
   format!(
      r#"[{{"id":"{MESSAGE_ROW}","label":"Bulk Clone","group":["copy-link"],"children":[{clones}{{"id":"{CHILD_ID_MORE}","label":{}}}]}}]"#,
      json_string(&more)
   )
}

/// Opens the window on what a message has.
async fn message_pressed(items: Vec<Item>, pick: bool) {
   if let Err(err) = window::open(window::Start::Message { items, pick }).await {
      write(Level::Warn, &format!("open picker failed: {err}"));
      toast(&format!("Couldn't open the cloner: {err}"));
   }
}

/// Opens what a server menu entry asks for.
async fn guild_pressed(guild: u64, child: Option<&str>) -> Result<(), String> {
   match child {
      Some(CHILD_ID_PROGRESS) => {
         if JOB.with_borrow(Option::is_none) {
            toast("No clone has run yet");
            return Ok(());
         }
         window::open(window::Start::Progress).await
      },
      Some(CHILD_ID_CANCEL) => {
         cancel_job();
         Ok(())
      },
      None | Some(CHILD_ID_PICK) => window::open(window::Start::Pick(guild)).await,
      Some(CHILD_ID_ALL) => window::open(window::Start::Everything(guild)).await,
      Some(_) => Ok(()),
   }
}

/// Listens for the rows and presses of the menu on `target`, `guild`,
/// `guild-header` or `message`.
fn listen_menu(target: &str, rows: u32, pressed: u32) -> Result<[Listener; 2], String> {
   let only = format!(r#"{{"target":"{target}"}}"#);
   let on = |tag: u32, kind: MenusKind| {
      listen(tag, Surface::Menus.name(), kind.name(), &only).map_err(|err| err.name().to_owned())
   };
   Ok([on(rows, MenusKind::Rows)?, on(pressed, MenusKind::Pressed)?])
}

fn choice(label: &str) -> Choice {
   Choice {
      label:  label.to_owned(),
      icon:   None,
      danger: false,
   }
}

/// The server menu row for builds without the `menus` surface: fixed
/// children, since that menu cannot change them per opening.
fn fixed_guild_row() -> Result<Action, String> {
   let guild_row = add_menu_action(TAG_GUILD_MENU, MenuTarget::Guild, &MenuAction {
      row:         choice("Clone Expressions"),
      priority:    0,
      conditional: false,
      children:    [
         "Pick Emojis & Stickers…",
         "Clone Everything…",
         "View Clone Progress",
      ]
      .map(choice)
      .into(),
   })?;
   let _ = guild_row.place(MenuSide::With, MenuRow::Privacy.name());
   Ok(guild_row)
}

/// The message menu row for builds without the `menus` surface, whose second
/// entry can't name the emoji's server.
fn fixed_message_row() -> Result<Action, String> {
   let message_row = add_message_action(TAG_MESSAGE, &MessageAction {
      row:         choice("Bulk Clone"),
      priority:    0,
      conditional: true,
      children:    ["Clone Emoji…", "Pick more expressions…"]
         .map(choice)
         .into(),
   })?;
   let _ = message_row.place(MenuSide::With, MenuRow::CopyLink.name());
   Ok(message_row)
}

struct BulkExpressionCloner;

#[sunbird_sdk::plugin(
   settings: Options,
   grants: [gateway, discord_write, http, surfaces],
   description: "Clone emojis & stickers in bulk with a picker-style menu. Send them to any server you manage, or let it create servers for you.",
   version: "0.3.1",
   min_sunbird: "2026.12.26.2130",
   author: "Cindercord",
   platform: "desktop",
)]
impl Plugin for BulkExpressionCloner {
   async fn init() -> Result<(), String> {
      let mut actions = Vec::new();
      let mut held = Vec::new();
      // The fixed row shows in both server menus, so it stands in only where
      // the right-click menu has no surface.
      match listen_menu("guild", TAG_SURFACE_ROWS, TAG_SURFACE_PRESSED) {
         Ok(listeners) => {
            held.extend(listeners);
            match listen_menu("guild-header", TAG_SURFACE_ROWS, TAG_SURFACE_PRESSED) {
               Ok(header) => held.extend(header),
               Err(err) => {
                  write(
                     Level::Info,
                     &format!("no row under the server's name: {err}"),
                  )
               },
            }
         },
         Err(err) => {
            write(
               Level::Info,
               &format!("server menu surface: {err}; using the fixed row"),
            );
            actions.push(fixed_guild_row()?);
         },
      }
      match listen_menu("message", TAG_MESSAGE_ROWS, TAG_MESSAGE_PRESSED) {
         Ok(listeners) => held.extend(listeners),
         Err(err) => {
            write(
               Level::Info,
               &format!("message menu surface: {err}; using the fixed row"),
            );
            actions.push(fixed_message_row()?);
         },
      }
      LISTENERS.set(held);
      ACTIONS.set(actions);
      window::learn_sources().await;
      Ok(())
   }

   fn surface_filter(tag: u32, _area: String, _kind: String, payload: String) -> Option<String> {
      Some(if tag == TAG_MESSAGE_ROWS {
         message_rows(&payload)
      } else {
         guild_rows()
      })
   }

   async fn surface_event(tag: u32, _area: String, _kind: String, payload: String) {
      let Some(pressed) = Json::parse(&payload) else {
         return;
      };
      let id = pressed.get("id").and_then(|id| id.text());
      let child = pressed.get("child").and_then(|child| child.text());
      if tag == TAG_MESSAGE_PRESSED {
         if id.as_deref() == Some(MESSAGE_ROW) {
            let [mut emojis, mut stickers] = menu_items(&payload);
            let pick = child.as_deref() == Some(CHILD_ID_MORE);
            let items = match child.as_deref() {
               Some(CHILD_ID_STICKER) => stickers,
               Some(CHILD_ID_MORE) => {
                  emojis.append(&mut stickers);
                  emojis
               },
               _ => emojis,
            };
            message_pressed(items, pick).await;
         }
         return;
      }
      if id.as_deref() != Some(GUILD_ROW) {
         return;
      }
      let Some(guild) = pressed
         .get("context")
         .and_then(|context| context.get("guild_id"))
         .and_then(|id| id.unsigned())
      else {
         return;
      };
      if let Err(err) = guild_pressed(guild, child.as_deref()).await {
         write(Level::Warn, &format!("clone menu failed: {err}"));
         toast(&format!("Couldn't open the cloner: {err}"));
      }
   }

   async fn setting_changed(key: OptionsKey, settings: Options) {
      window::follow_setting(key, &settings);
   }

   async fn account_switched(_user: u64) {
      if job_running() {
         cancel_job();
         toast("Account switched, stopping the clone");
      }
      window::learn_sources().await;
   }

   fn action_visible(tag: u32, message: &Message) -> bool {
      tag == TAG_MESSAGE
         && message
            .content()
            .is_some_and(|content| !emojis_in(&content).is_empty())
   }

   async fn message_action(tag: u32, child: Option<u32>, message: &Message) {
      if tag != TAG_MESSAGE {
         return;
      }
      let items = message
         .content()
         .map_or_else(Vec::new, |content| emojis_in(&content));
      message_pressed(items, child == Some(CHILD_PICK_MORE)).await;
   }

   async fn menu_action(tag: u32, child: Option<u32>, target: MenuTarget, id: u64) {
      if tag != TAG_GUILD_MENU || !matches!(target, MenuTarget::Guild) {
         return;
      }
      let child = match child {
         Some(CHILD_PROGRESS) => CHILD_ID_PROGRESS,
         Some(CHILD_ALL) => CHILD_ID_ALL,
         None | Some(CHILD_PICK) => CHILD_ID_PICK,
         Some(_) => return,
      };
      let result = guild_pressed(id, Some(child)).await;
      if let Err(err) = result {
         write(Level::Warn, &format!("clone menu failed: {err}"));
         toast(&format!("Couldn't open the cloner: {err}"));
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      window::event(tag, event).await;
   }
}
