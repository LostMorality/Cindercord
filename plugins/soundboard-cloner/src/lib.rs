use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::{
      HashSet,
      VecDeque,
   },
   future::poll_fn,
   pin::pin,
   task::Poll,
};

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   discord::{
      RequestError,
      get,
   },
   discord_write::{
      Write,
      WriteMethod,
      send,
   },
   files::save,
   host::{
      local_offset,
      now,
      sleep,
   },
   http::{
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
   settings::{
      Field,
      FieldKind,
      Kind as SettingKind,
      Value as Setting,
      define_page,
   },
   storage,
   stores::{
      Cell as Stored,
      sql,
   },
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::Place,
   ui::{
      Action,
      Align,
      BoxStyle,
      Button,
      ButtonStyle,
      Checkbox,
      Choice,
      Component,
      Image,
      Input,
      InputStyle,
      Justify,
      MenuAction,
      MenuSide,
      MenuTarget,
      Mounted,
      Node,
      Progress,
      Scroll,
      Select,
      SelectEntry,
      Slider,
      SliderMark,
      Space,
      Stack,
      Text,
      TextStyle,
      Toggle,
      add_menu_action,
      open_page,
      toast,
   },
};
use sunbird_sdk::{
   MenuRow,
   MenusKind,
   Surface,
};

const TAG_GUILD_MENU: u32 = 1;
const TAG_EMOJIS: u32 = 2;
const TAG_ROOT: u32 = 3;
const TAG_SELECT_ALL: u32 = 4;
const TAG_SELECT_NONE: u32 = 5;
const TAG_DESTINATION: u32 = 6;
const TAG_SERVER_NAME: u32 = 7;
const TAG_SKIP: u32 = 8;
const TAG_OVERFLOW: u32 = 9;
const TAG_RUN: u32 = 10;
const TAG_SAVE: u32 = 11;
const TAG_VOLUME: u32 = 12;
const TAG_DEFAULTS: u32 = 13;
const TAG_SOURCE: u32 = 14;
const TAG_STATIC: u32 = 500;
const TAG_SOUND_BASE: u32 = 1000;
/// The ▶ button of sound `n` is `TAG_PLAY_BASE + n`.
const TAG_PLAY_BASE: u32 = 100_000;
/// The save button of sound `n` is `TAG_SAVE_ONE_BASE + n`.
const TAG_SAVE_ONE_BASE: u32 = 200_000;

/// Listener tags for the `audio` surface.
const LISTEN_ENDED: u32 = 1;
const LISTEN_FAILED: u32 = 2;
/// Listener tags for the server menu rows on the `menus` surface.
const LISTEN_ROWS: u32 = 3;
const LISTEN_PRESSED: u32 = 4;
/// Where the picker's volume slider keeps its value, over the setting until the setting changes.
const PREVIEW_VOLUME_KEY: &str = "previewVolume";
const DEFAULT_PREVIEW_VOLUME: f64 = 50.0;

/// The settings page's button, and the row it is drawn in.
const OPEN_KEY: &str = "openCloner";
const OPEN_ROW_KEY: &str = "row:openCloner";

const CHILD_PICK: u32 = 0;
const CHILD_ALL: u32 = 1;
const CHILD_SAVE: u32 = 2;
const CHILD_PROGRESS: u32 = 3;

/// The server menu row's id, and its children's, on the `menus` surface.
const GUILD_ROW: &str = "clone-sounds";
const CHILD_ID_PICK: &str = "pick";
const CHILD_ID_ALL: &str = "all";
const CHILD_ID_SAVE: &str = "save";
const CHILD_ID_PROGRESS: &str = "progress";
const CHILD_ID_CANCEL: &str = "cancel";

const MAX_SOUND_BYTES: usize = 512 * 1024;
const NEW_GUILD_SOUND_SLOTS: u32 = 8;
const MAX_LOG_ENTRIES: usize = 200;
const SHOWN_LOG_LINES: usize = 12;
const MAX_RETRIES: u32 = 20;
const NEW_DESTINATION: &str = "new";
const DEFAULT_SERVER_NAME: &str = "Sound Vault";
const DEFAULTS_TITLE: &str = "Discord Defaults";
/// What the picker's server list calls Discord's own sounds.
const DEFAULTS_SOURCE: &str = "0";
/// The folder and zip the picker's sounds are saved under.
const PICKED_TITLE: &str = "Soundboard Sounds";
const RUN_LABEL: &str = "Clone selected";
const SAVE_LABEL: &str = "Save selected";

const ERR_MAX_GUILDS: i64 = 30001;
const ERR_MISSING_ACCESS: i64 = 50001;
const ERR_MISSING_PERMISSIONS: i64 = 50013;

const PERM_ADMINISTRATOR: u64 = 1 << 3;
const PERM_CREATE_GUILD_EXPRESSIONS: u64 = 1 << 43;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "marks:previewVolume",
      title = "",
      description = "0,25,50,75,100"
   )]
   #[expect(dead_code, reason = "the host draws the marks")]
   volume_marks:         (),
   #[setting(
      key = "previewVolume",
      title = "Preview Volume",
      description = "How loud sounds play when you press ▶ in the cloner. Some sounds are very \
                     loud, so this starts at half.",
      default = 50.0,
      min = 0.0,
      max = 100.0,
      step = 1.0
   )]
   preview_volume:       f64,
   #[setting(
      key = "uploadDelay",
      title = "Upload Delay",
      description = "Wait between uploads, in milliseconds. Rate limits are handled either way; a \
                     small wait just hits them less often.",
      default = 1500.0
   )]
   upload_delay:         f64,
   #[setting(
      key = "skipDuplicates",
      title = "Skip Duplicates",
      description = "Skip sounds whose name already exists in the server they're going to",
      default = true
   )]
   skip_duplicates:      bool,
   #[setting(
      key = "keepEmojis",
      title = "Keep Emojis",
      description = "Copy each sound's emoji too. Custom emojis Discord won't accept are dropped \
                     and the sound is still copied.",
      default = true
   )]
   keep_emojis:          bool,
   #[setting(
      key = "overflowServers",
      title = "Overflow Servers",
      description = "When the server runs out of sound slots, create new servers and keep going",
      default = false
   )]
   overflow_servers:     bool,
   #[setting(
      key = "maxOverflowServers",
      title = "Max Overflow Servers",
      description = "Most extra servers one clone may create",
      default = 3.0
   )]
   max_overflow_servers: f64,
   #[setting(
      key = "newServerName",
      title = "New Server Name",
      description = "Name for servers the cloner creates",
      default = "Sound Vault"
   )]
   new_server_name:      String,
}

#[derive(Clone)]
struct Item {
   id:         u64,
   name:       String,
   volume:     f64,
   emoji_id:   Option<u64>,
   emoji_name: Option<String>,
}

struct Destination {
   id:    u64,
   name:  String,
   free:  u32,
   names: HashSet<String>,
}

#[derive(Clone, PartialEq, Eq)]
enum Status {
   Running,
   Done,
   Cancelled,
   Failed(String),
}

struct Job {
   status:        Status,
   total:         usize,
   processed:     usize,
   succeeded:     usize,
   skipped:       usize,
   failed:        usize,
   current:       Option<String>,
   waiting_until: Option<u64>,
   log:           VecDeque<String>,
   cancel:        bool,
}

impl Job {
   const fn new(total: usize) -> Self {
      Self {
         status: Status::Running,
         total,
         processed: 0,
         succeeded: 0,
         skipped: 0,
         failed: 0,
         current: None,
         waiting_until: None,
         log: VecDeque::new(),
         cancel: false,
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

struct JobNodes {
   progress: Option<Node>,
   status:   Node,
   log:      Node,
   run:      Node,
}

/// The account's servers, as the picker lists them.
#[derive(Clone)]
struct Servers {
   /// Where sounds can go, a new server first.
   destinations: Vec<SelectEntry>,
   /// Where sounds can come from, Discord's own last.
   sources:      Vec<SelectEntry>,
}

/// What the picker keeps when it goes to another server's sounds.
struct Carried {
   picked:      Vec<Item>,
   destination: Option<String>,
   server_name: String,
   skip:        bool,
   emojis:      bool,
   overflow:    bool,
}

impl Carried {
   /// `picked`, going wherever the settings say.
   fn new(picked: Vec<Item>) -> Self {
      let options = Options::load();
      Self {
         picked,
         destination: None,
         server_name: match options.new_server_name.trim() {
            "" => DEFAULT_SERVER_NAME.to_owned(),
            name => name.to_owned(),
         },
         skip: options.skip_duplicates,
         emojis: options.keep_emojis,
         overflow: options.overflow_servers,
      }
   }
}

struct Picker {
   /// The value of the server shown, in `servers.sources`.
   source:      String,
   source_list: Node,
   servers:     Servers,
   /// Sounds picked from the servers shown before.
   elsewhere:   Vec<Item>,
   items:       Vec<Item>,
   selected:    Vec<bool>,
   toggles:     Vec<Node>,
   plays:       Vec<Node>,
   saves:       Vec<Node>,
   volume:      Node,
   volume_text: Node,
   summary:     Node,
   save:        Node,
   destination: Option<String>,
   server_name: String,
   skip:        bool,
   emojis:      bool,
   overflow:    bool,
}

impl Picker {
   /// Every sound picked, from this server and the ones before.
   fn picked(&self) -> Vec<Item> {
      let shown = self
         .items
         .iter()
         .zip(&self.selected)
         .filter(|(_, on)| **on)
         .map(|(item, _)| item);
      self.elsewhere.iter().chain(shown).cloned().collect()
   }

   fn show_summary(&self) {
      set_text(
         &self.summary,
         &summary_text(&self.selected, self.elsewhere.len()),
         TextStyle::Muted,
      );
   }
}

struct View {
   _mounted: Mounted,
   picker:   Option<Picker>,
   job:      JobNodes,
}

struct JobPlan {
   items:        Vec<Item>,
   destination:  String,
   server_name:  String,
   skip:         bool,
   emojis:       bool,
   overflow:     bool,
   max_overflow: u32,
   delay_ms:     u32,
}

thread_local! {
   static VIEW: RefCell<Option<View>> = const { RefCell::new(None) };
   static JOB: RefCell<Option<Job>> = const { RefCell::new(None) };
   /// Set while the settings button loads the picker, so a second press waits.
   static OPENING: Cell<bool> = const { Cell::new(false) };
   /// Bumped on every server picked, so sounds that load late know they were overtaken.
   static SOURCE_TURN: Cell<u64> = const { Cell::new(0) };
   static ACTIONS: RefCell<Vec<Action>> = const { RefCell::new(Vec::new()) };
   /// The server menu's `menus` surface listeners.
   static MENU_LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
   /// Servers whose sounds came back empty when last loaded.
   static SOUNDLESS: RefCell<HashSet<u64>> = RefCell::new(HashSet::new());
   /// Set while sounds are being saved to the PC, so a second save doesn't start.
   static SAVING: Cell<bool> = const { Cell::new(false) };
   /// Set when the picker's save toggle is switched off mid-save.
   static SAVE_CANCEL: Cell<bool> = const { Cell::new(false) };
   /// The playing preview: the audio surface's id and the sound's index in the picker.
   static PREVIEW: Cell<Option<(u64, usize)>> = const { Cell::new(None) };
   /// The sound a preview is being downloaded for, so a second press while it loads wins.
   static PREVIEW_PENDING: Cell<Option<usize>> = const { Cell::new(None) };
   /// Bumped on every press, so a download that finishes late knows it was overtaken.
   static PREVIEW_TURN: Cell<u64> = const { Cell::new(0) };
   static AUDIO_LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
}

struct ApiError {
   status:      Option<u16>,
   code:        Option<i64>,
   retry_after: Option<f64>,
   message:     String,
   captcha:     bool,
   emoji_field: bool,
}

impl ApiError {
   fn plain(message: impl Into<String>) -> Self {
      Self {
         status:      None,
         code:        None,
         retry_after: None,
         message:     message.into(),
         captcha:     false,
         emoji_field: false,
      }
   }

   fn cancelled() -> Self {
      Self::plain("Cancelled")
   }

   /// Discord's "too many of this" codes, other than the server cap.
   fn is_limit(&self) -> bool {
      self.code.is_some_and(|code| code > ERR_MAX_GUILDS && code < 30100)
   }

   fn is_emoji(&self) -> bool {
      self.emoji_field || (self.status == Some(400) && self.message.to_lowercase().contains("emoji"))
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
      return Some(if path.is_empty() { own } else { format!("{}: {own}", path.join(".")) });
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
   let errors = field("errors").filter(|errors| errors.kind() == Kind::Object);
   let emoji_field = errors
      .as_ref()
      .is_some_and(|errors| errors.entries().iter().any(|(key, _)| key.starts_with("emoji")));
   let message = if captcha {
      "Discord asked for a captcha. Add one sound by hand in Server Settings, then try again".to_owned()
   } else {
      errors
         .as_ref()
         .and_then(|errors| first_field_error(errors, &mut Vec::new()))
         .or_else(|| field("message").and_then(|message| message.text()))
         .unwrap_or_else(|| format!("HTTP {status}"))
   };
   ApiError {
      status: Some(status),
      code: field("code").and_then(|code| code.integer()),
      retry_after: field("retry_after").and_then(|after| after.number()),
      message,
      captcha,
      emoji_field,
   }
}

fn request_error_text(err: &RequestError) -> &'static str {
   match err {
      RequestError::NoSessionYet => "Discord isn't signed in yet",
      RequestError::BadPath => "Bad request path",
      RequestError::Network => "Couldn't reach Discord",
   }
}

fn job_cancelled() -> bool {
   JOB.with_borrow(|job| job.as_ref().is_some_and(|job| job.cancel))
}

/// Waits `ms`, waking early when `cancellable` and the job is cancelled. False when cancelled.
async fn pause(ms: u64, cancellable: bool) -> bool {
   let until = now().saturating_add(ms);
   loop {
      if cancellable && job_cancelled() {
         return false;
      }
      let left = until.saturating_sub(now());
      if left == 0 {
         return true;
      }
      sleep(u32::try_from(left.min(250)).unwrap_or(250)).await;
   }
}

#[derive(Clone, Copy)]
enum Verb {
   Get,
   Post,
}

/// One Discord API call, retried through rate limits. A 2xx body comes back parsed.
async fn api(verb: Verb, path: &str, body: Option<&str>, cancellable: bool) -> Result<Json, ApiError> {
   for attempt in 0.. {
      if cancellable && job_cancelled() {
         return Err(ApiError::cancelled());
      }
      let result = match verb {
         Verb::Get => get(path.to_owned()).await,
         Verb::Post => {
            send(Write {
               method: WriteMethod::Post,
               path:   path.to_owned(),
               body:   body.map(str::to_owned),
            })
            .await
         },
      };
      let response = result.map_err(|err| ApiError::plain(request_error_text(&err)))?;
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
      set_waiting(Some(now().saturating_add(wait_ms)));
      let finished = pause(wait_ms, cancellable).await;
      set_waiting(None);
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
      let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
      let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
      out.push(char::from(BASE64[(n >> 18) as usize & 63]));
      out.push(char::from(BASE64[(n >> 12) as usize & 63]));
      out.push(if chunk.len() > 1 { char::from(BASE64[(n >> 6) as usize & 63]) } else { '=' });
      out.push(if chunk.len() > 2 { char::from(BASE64[n as usize & 63]) } else { '=' });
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

fn sound_url(id: u64) -> String {
   format!("https://cdn.discordapp.com/soundboard-sounds/{id}")
}

fn emoji_url(id: u64) -> String {
   format!("https://cdn.discordapp.com/emojis/{id}.webp?size=32")
}

/// A sound file's bytes and type (`audio/ogg` or `audio/mpeg`), by the header or the bytes.
async fn fetch_sound(id: u64) -> Result<(Vec<u8>, &'static str), String> {
   let response = fetch(HttpRequest {
      method:  HttpMethod::Get,
      url:     sound_url(id),
      headers: vec![],
      body:    None,
   })
   .await
   .map_err(|err| format!("Download failed: {}", String::from(err)))?;
   if response.status != 200 {
      return Err(format!("Download failed (HTTP {})", response.status));
   }
   if response.body.is_empty() {
      return Err("Downloaded file is empty".to_owned());
   }
   let header = response
      .headers
      .iter()
      .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
      .and_then(|(_, value)| value.split(';').next())
      .map(|value| value.trim().to_ascii_lowercase());
   let mime = match header.as_deref() {
      Some("audio/ogg") => "audio/ogg",
      Some("audio/mpeg") => "audio/mpeg",
      _ if response.body.starts_with(b"OggS") => "audio/ogg",
      _ => "audio/mpeg",
   };
   Ok((response.body, mime))
}

/// The sound file as a data URI, refused over Discord's 512 KB upload limit.
async fn download(item: &Item) -> Result<String, String> {
   if job_cancelled() {
      return Err("Cancelled".to_owned());
   }
   let (bytes, mime) = fetch_sound(item.id).await?;
   if bytes.len() > MAX_SOUND_BYTES {
      return Err(format!(
         "File is {} KB, Discord allows {} KB",
         bytes.len().div_ceil(1024),
         MAX_SOUND_BYTES / 1024
      ));
   }
   Ok(format!("data:{mime};base64,{}", base64(&bytes)))
}

fn extension(mime: &str) -> &'static str {
   if mime == "audio/ogg" { "ogg" } else { "mp3" }
}

/// A name that is safe as a path part inside the zip: characters Windows refuses become `_`,
/// trailing dots and spaces go, and reserved device names get a `_`.
fn zip_part_name(raw: &str, fallback: &str) -> String {
   let replaced = raw
      .chars()
      .map(|ch| if "<>:\"/\\|?*".contains(ch) || ch.is_control() { '_' } else { ch })
      .collect::<String>();
   let mut name = replaced.trim().trim_end_matches(['.', ' ']).chars().take(80).collect::<String>();
   if name.is_empty() {
      return fallback.to_owned();
   }
   let upper = name.to_ascii_uppercase();
   let device = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
      || ((upper.starts_with("COM") || upper.starts_with("LPT"))
         && upper.len() == 4
         && upper.as_bytes()[3].is_ascii_digit());
   if device {
      name.push('_');
   }
   name
}

/// The name a saved file gets: letters, digits, `_` and `-` only, so it is safe everywhere.
fn saved_file_name(stem: &str, ext: &str, fallback: &str) -> String {
   let mut clean = String::new();
   for ch in stem.chars() {
      if ch.is_ascii_alphanumeric() || ch == '-' {
         clean.push(ch);
      } else if !clean.ends_with('_') {
         clean.push('_');
      }
   }
   let clean = clean.trim_matches('_').chars().take(80).collect::<String>();
   let stem = if clean.chars().any(|ch| ch.is_ascii_alphanumeric()) { clean } else { fallback.to_owned() };
   format!("{stem}.{ext}")
}

fn crc32(bytes: &[u8]) -> u32 {
   let mut crc = !0u32;
   for &byte in bytes {
      crc ^= u32::from(byte);
      for _ in 0..8 {
         crc = if crc & 1 == 1 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
      }
   }
   !crc
}

/// The local time now as an MS-DOS date and time, which zip entries carry.
fn dos_now() -> (u16, u16) {
   let ms = now();
   let offset = local_offset(ms).map_or(0, i64::from);
   let secs = i64::try_from(ms / 1000).unwrap_or(0) + offset;
   let days = secs.div_euclid(86_400);
   let rest = secs.rem_euclid(86_400);
   let z = days + 719_468;
   let era = z.div_euclid(146_097);
   let doe = z - era * 146_097;
   let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
   let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
   let mp = (5 * doy + 2) / 153;
   let day = doy - (153 * mp + 2) / 5 + 1;
   let month = if mp < 10 { mp + 3 } else { mp - 9 };
   let year = yoe + era * 400 + i64::from(month <= 2);
   if !(1980..=2107).contains(&year) {
      return (0x21, 0);
   }
   let date = ((year - 1980) << 9) | (month << 5) | day;
   let time = ((rest / 3600) << 11) | (((rest % 3600) / 60) << 5) | ((rest % 60) / 2);
   (u16::try_from(date).unwrap_or(0x21), u16::try_from(time).unwrap_or(0))
}

/// An uncompressed zip of `files`, as the original saves several sounds. Sounds are already
/// compressed, so storing them loses nothing.
fn zip(files: &[(String, Vec<u8>)]) -> Result<Vec<u8>, String> {
   let too_big = || "The sounds are too big to zip".to_owned();
   let (date, time) = dos_now();
   let mut out = Vec::new();
   let mut central = Vec::new();
   for (path, data) in files {
      let offset = u32::try_from(out.len()).map_err(|_| too_big())?;
      let size = u32::try_from(data.len()).map_err(|_| too_big())?;
      let name_len = u16::try_from(path.len()).map_err(|_| too_big())?;
      let crc = crc32(data);
      let flags: u16 = if path.is_ascii() { 0 } else { 0x0800 };
      let mut fields = Vec::with_capacity(26);
      fields.extend_from_slice(&10u16.to_le_bytes());
      fields.extend_from_slice(&flags.to_le_bytes());
      fields.extend_from_slice(&0u16.to_le_bytes());
      fields.extend_from_slice(&time.to_le_bytes());
      fields.extend_from_slice(&date.to_le_bytes());
      fields.extend_from_slice(&crc.to_le_bytes());
      fields.extend_from_slice(&size.to_le_bytes());
      fields.extend_from_slice(&size.to_le_bytes());
      fields.extend_from_slice(&name_len.to_le_bytes());
      fields.extend_from_slice(&0u16.to_le_bytes());

      out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
      out.extend_from_slice(&fields);
      out.extend_from_slice(path.as_bytes());
      out.extend_from_slice(data);

      central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
      central.extend_from_slice(&20u16.to_le_bytes());
      central.extend_from_slice(&fields);
      central.extend_from_slice(&0u16.to_le_bytes());
      central.extend_from_slice(&0u16.to_le_bytes());
      central.extend_from_slice(&0u16.to_le_bytes());
      central.extend_from_slice(&0u32.to_le_bytes());
      central.extend_from_slice(&offset.to_le_bytes());
      central.extend_from_slice(path.as_bytes());
   }
   let count = u16::try_from(files.len()).map_err(|_| too_big())?;
   let central_offset = u32::try_from(out.len()).map_err(|_| too_big())?;
   let central_size = u32::try_from(central.len()).map_err(|_| too_big())?;
   out.extend_from_slice(&central);
   out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
   out.extend_from_slice(&0u16.to_le_bytes());
   out.extend_from_slice(&0u16.to_le_bytes());
   out.extend_from_slice(&count.to_le_bytes());
   out.extend_from_slice(&count.to_le_bytes());
   out.extend_from_slice(&central_size.to_le_bytes());
   out.extend_from_slice(&central_offset.to_le_bytes());
   out.extend_from_slice(&0u16.to_le_bytes());
   Ok(out)
}

/// Turns the picker's save toggle on or off, when the picker is open.
fn show_saving(on: bool) {
   VIEW.with_borrow(|view| {
      if let Some(picker) = view.as_ref().and_then(|view| view.picker.as_ref()) {
         set_toggle(&picker.save, SAVE_LABEL, on);
         for node in &picker.saves {
            let _ = node.update(&save_one_button(on));
         }
      }
   });
}

/// Saves sounds to the Downloads folder: one sound as its own file, several as one zip with a
/// folder named after `source`, as the original's Save to PC does.
async fn save_sounds(items: Vec<Item>, source: &str) {
   if items.is_empty() {
      toast("Pick at least one sound to save");
      show_saving(false);
      return;
   }
   if SAVING.replace(true) {
      toast("Already saving sounds");
      return;
   }
   SAVE_CANCEL.set(false);
   show_saving(true);
   save_sounds_inner(&items, source).await;
   SAVING.set(false);
   show_saving(false);
}

async fn save_sounds_inner(items: &[Item], source: &str) {
   if let [item] = items {
      let result = match fetch_sound(item.id).await {
         Ok((bytes, mime)) => {
            let name = saved_file_name(&item.name, extension(mime), &format!("sound_{}", item.id));
            save(name, bytes).await
         },
         Err(err) => Err(err),
      };
      match result {
         Ok(path) => toast(&format!("Saved to {path}")),
         Err(err) => {
            write(Level::Warn, &format!("saving a sound failed: {err}"));
            toast(&format!("Couldn't save: {err}"));
         },
      }
      return;
   }

   toast(&format!("Downloading {} sounds", items.len()));
   let folder = zip_part_name(source, "Server");
   let mut used = HashSet::new();
   let mut files = Vec::with_capacity(items.len());
   let mut failed = 0usize;
   for item in items {
      if SAVE_CANCEL.get() {
         toast("Save cancelled");
         return;
      }
      match fetch_sound(item.id).await {
         Ok((bytes, mime)) => {
            let ext = extension(mime);
            let base = format!("{folder}/{}", zip_part_name(&item.name, "sound"));
            let mut path = format!("{base}.{ext}");
            let mut n = 2;
            while !used.insert(path.to_lowercase()) {
               path = format!("{base} ({n}).{ext}");
               n += 1;
            }
            files.push((path, bytes));
         },
         Err(err) => {
            failed += 1;
            write(Level::Warn, &format!("couldn't download sound {}: {err}", item.id));
         },
      }
   }
   if SAVE_CANCEL.get() {
      toast("Save cancelled");
      return;
   }
   if files.is_empty() {
      toast("Couldn't save: none of the sounds could be downloaded");
      return;
   }
   let saved = files.len();
   let result = match zip(&files) {
      Ok(bytes) => save(saved_file_name(source, "zip", "Soundboard_Sounds"), bytes).await,
      Err(err) => Err(err),
   };
   match result {
      Ok(path) if failed > 0 => {
         toast(&format!(
            "Zipped {saved} of {} sounds to {path}. {failed} couldn't be downloaded.",
            items.len()
         ));
      },
      Ok(path) => toast(&format!("Saved to {path}")),
      Err(err) => {
         write(Level::Warn, &format!("saving sounds failed: {err}"));
         toast(&format!("Couldn't save: {err}"));
      },
   }
}

/// The sounds picked in the open picker.
fn picked_sounds() -> Option<Vec<Item>> {
   VIEW.with_borrow(|view| Some(view.as_ref()?.picker.as_ref()?.picked()))
}

fn sanitize_sound_name(raw: &str) -> String {
   let mut name = raw.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(32).collect::<String>();
   while name.chars().count() < 2 {
      name.push('_');
   }
   name
}

fn sanitize_server_name(raw: &str) -> String {
   raw.trim().chars().take(100).collect()
}

fn short_label(text: &str) -> String {
   if text.chars().count() <= 21 {
      text.to_owned()
   } else {
      let mut cut = text.chars().take(20).collect::<String>();
      cut.push('…');
      cut
   }
}

fn sound_item(value: &Json) -> Option<Item> {
   let id = value
      .get("sound_id")
      .or_else(|| value.get("id"))
      .and_then(|id| id.unsigned())
      .filter(|&id| id != 0)?;
   let name = value.get("name").and_then(|name| name.text()).unwrap_or_else(|| "sound".to_owned());
   let volume = value.get("volume").and_then(|volume| volume.number()).unwrap_or(1.0);
   let emoji_id = value.get("emoji_id").and_then(|id| id.unsigned()).filter(|&id| id != 0);
   let emoji_name = value
      .get("emoji_name")
      .and_then(|name| name.text())
      .filter(|name| !name.is_empty());
   Some(Item {
      id,
      name,
      volume,
      emoji_id,
      emoji_name,
   })
}

/// A sound list as Discord returns it: a bare array, or `{ "items": [...] }`.
fn sound_list(json: &Json) -> Vec<Item> {
   let list = match json.kind() {
      Kind::Array => json.items(),
      _ => json.get("items").map(|items| items.items()).unwrap_or_default(),
   };
   list.iter().filter_map(sound_item).collect()
}

fn sound_label(item: &Item) -> String {
   match (&item.emoji_id, &item.emoji_name) {
      (None, Some(emoji)) => short_label(&format!("{emoji} {}", item.name)),
      _ => short_label(&item.name),
   }
}

fn ui<T>(result: Result<T, sunbird::plugin::ui::UiError>) -> Result<T, String> {
   result.map_err(|err| err.name().to_owned())
}

const fn stack(gap: Space, align: Align, wrap: bool) -> Stack {
   Stack { gap, align, wrap }
}

fn text(value: &str, style: TextStyle) -> Result<Node, String> {
   ui(Node::create(
      TAG_STATIC,
      &Component::Text(Text {
         value: value.to_owned(),
         style,
         color: None,
      }),
   ))
}

fn set_text(node: &Node, value: &str, style: TextStyle) {
   let _ = node.update(&Component::Text(Text {
      value: value.to_owned(),
      style,
      color: None,
   }));
}

fn button(tag: u32, label: &str) -> Result<Node, String> {
   ui(Node::create(
      tag,
      &Component::Button(Button {
         label:    label.to_owned(),
         icon:     None,
         style:    ButtonStyle::Secondary,
         active:   false,
         disabled: false,
      }),
   ))
}

fn toggle(tag: u32, label: &str, on: bool) -> Result<Node, String> {
   ui(Node::create(
      tag,
      &Component::Toggle(Toggle {
         label: short_label(label),
         on,
      }),
   ))
}

fn set_toggle(node: &Node, label: &str, on: bool) {
   let _ = node.update(&Component::Toggle(Toggle {
      label: short_label(label),
      on,
   }));
}

/// One entry of a list, as wide as the others so the columns line up.
fn cell(width: u32) -> Result<Node, String> {
   ui(Node::create_box(TAG_STATIC, &BoxStyle {
      row:          true,
      gap:          8,
      align:        Align::Center,
      justify:      Justify::Start,
      wrap:         false,
      fill:         false,
      width:        Some(width),
      min_width:    None,
      max_width:    None,
      height:       None,
      padding:      (0, 0),
      margin:       (0, 0),
      background:   None,
      border:       None,
      border_width: 0,
      radius:       0,
      opacity:      1.0,
      hover:        None,
      pressable:    false,
   }))
}

/// A box to tick for one entry of a list, a toggle where Discord has none.
fn tick(tag: u32, label: &str, on: bool) -> Result<Node, String> {
   let checkbox = Checkbox {
      label:   short_label(label),
      checked: on,
   };
   Node::create_checkbox(tag, &checkbox).or_else(|_| toggle(tag, label, on))
}

fn set_tick(node: &Node, label: &str, on: bool) {
   let checkbox = Checkbox {
      label:   short_label(label),
      checked: on,
   };
   if node.update_checkbox(&checkbox).is_err() {
      set_toggle(node, label, on);
   }
}

fn summary_text(selected: &[bool], elsewhere: usize) -> String {
   let count = selected.iter().filter(|on| **on).count();
   let shown = format!("{count} of {} selected", selected.len());
   if elsewhere == 0 {
      shown
   } else {
      format!("{shown}, and {elsewhere} from other servers")
   }
}

fn status_line(job: &Job) -> String {
   let tail = [
      (job.failed > 0).then(|| format!("{} failed", job.failed)),
      (job.skipped > 0).then(|| format!("{} skipped", job.skipped)),
   ]
   .into_iter()
   .flatten()
   .collect::<Vec<_>>()
   .join(", ");
   let counts = if tail.is_empty() {
      format!("{}/{} cloned", job.succeeded, job.total)
   } else {
      format!("{}/{} cloned ({tail})", job.succeeded, job.total)
   };
   let state = match &job.status {
      Status::Running => {
         if let Some(until) = job.waiting_until {
            format!("Rate limited, waiting {}s", until.saturating_sub(now()).div_ceil(1000))
         } else if let Some(current) = &job.current {
            format!("Cloning \"{current}\"")
         } else {
            "Working".to_owned()
         }
      },
      Status::Done => "Finished".to_owned(),
      Status::Cancelled => "Cancelled".to_owned(),
      Status::Failed(reason) => format!("Stopped: {reason}"),
   };
   format!("{state} · {}/{} processed · {counts}", job.processed, job.total)
}

fn refresh() {
   JOB.with_borrow(|job| {
      VIEW.with_borrow(|view| {
         let Some(view) = view.as_ref() else {
            return;
         };
         let nodes = &view.job;
         let Some(job) = job.as_ref() else {
            set_text(&nodes.status, "No clone has run yet", TextStyle::Muted);
            set_text(&nodes.log, "", TextStyle::Code);
            if let Some(bar) = &nodes.progress {
               let _ = bar.update_progress(&Progress {
                  value: 0.0,
                  label: "Clone progress".to_owned(),
               });
            }
            set_toggle(&nodes.run, RUN_LABEL, false);
            return;
         };
         if let Some(bar) = &nodes.progress {
            #[expect(clippy::cast_precision_loss, reason = "counts stay far below 2^24")]
            let value = if job.total == 0 { 1.0 } else { job.processed as f32 / job.total as f32 };
            let _ = bar.update_progress(&Progress {
               value,
               label: "Clone progress".to_owned(),
            });
         }
         set_text(&nodes.status, &status_line(job), TextStyle::Body);
         let shown = job
            .log
            .iter()
            .skip(job.log.len().saturating_sub(SHOWN_LOG_LINES))
            .cloned()
            .collect::<Vec<_>>()
            .join("\n");
         set_text(&nodes.log, &shown, TextStyle::Code);
         set_toggle(&nodes.run, RUN_LABEL, job.running());
      });
   });
}

fn log(outcome: Outcome, message: &str) {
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
      let mark = match outcome {
         Outcome::Info => "·",
         Outcome::Success => "✓",
         Outcome::Skipped => "→",
         Outcome::Failed => "✗",
      };
      if job.log.len() >= MAX_LOG_ENTRIES {
         job.log.pop_front();
      }
      job.log.push_back(format!("{mark} {message}"));
   });
   refresh();
}

fn set_waiting(until: Option<u64>) {
   JOB.with_borrow_mut(|job| {
      if let Some(job) = job.as_mut() {
         job.waiting_until = until;
      }
   });
   refresh();
}

/// Sound slots: 8, more with boosts, 200 with Discord's raised limit.
fn slots_for(guild: &Json) -> u32 {
   let tier = guild.get("premium_tier").and_then(|tier| tier.integer()).unwrap_or(0);
   let by_tier = match tier {
      1 => 24,
      2 => 36,
      3 => 48,
      _ => NEW_GUILD_SOUND_SLOTS,
   };
   let more_sounds = guild.get("features").is_some_and(|features| {
      features
         .items()
         .iter()
         .any(|feature| feature.text().as_deref() == Some("MORE_SOUNDBOARD"))
   });
   if more_sounds { by_tier.max(200) } else { by_tier }
}

async fn existing_destination(guild_id: u64) -> Result<Destination, ApiError> {
   let guild = api(Verb::Get, &format!("/guilds/{guild_id}"), None, true).await?;
   let max = slots_for(&guild);
   let sounds = api(Verb::Get, &format!("/guilds/{guild_id}/soundboard-sounds"), None, true).await?;
   let sounds = sound_list(&sounds);
   let names = sounds.iter().map(|sound| sound.name.to_lowercase()).collect::<HashSet<_>>();
   Ok(Destination {
      id: guild_id,
      name: guild
         .get("name")
         .and_then(|name| name.text())
         .unwrap_or_else(|| guild_id.to_string()),
      free: max.saturating_sub(u32::try_from(sounds.len()).unwrap_or(u32::MAX)),
      names,
   })
}

async fn create_destination(name: &str) -> Result<Destination, ApiError> {
   let clean = match sanitize_server_name(name) {
      short if short.chars().count() < 2 => DEFAULT_SERVER_NAME.to_owned(),
      clean => clean,
   };
   log(Outcome::Info, &format!("Creating server \"{clean}\""));
   let body = format!(
      "{{\"name\":{},\"icon\":null,\"channels\":[],\"system_channel_id\":null}}",
      json_string(&clean)
   );
   let guild = api(Verb::Post, "/guilds", Some(&body), true).await?;
   let id = guild
      .get("id")
      .and_then(|id| id.unsigned())
      .ok_or_else(|| ApiError::plain("Discord didn't return the new server"))?;
   let created = guild.get("name").and_then(|name| name.text()).unwrap_or(clean);
   log(Outcome::Info, &format!("Created server \"{created}\""));
   Ok(Destination {
      id,
      name: created,
      free: NEW_GUILD_SOUND_SLOTS,
      names: HashSet::new(),
   })
}

fn overflow_name(base: &str, index: u32) -> String {
   let base = match sanitize_server_name(base) {
      empty if empty.is_empty() => DEFAULT_SERVER_NAME.to_owned(),
      base => base,
   };
   if index <= 1 { base } else { format!("{base} {index}") }
}

struct Runner {
   plan:         JobPlan,
   destinations: Vec<Destination>,
   created:      u32,
   blocked:      bool,
}

impl Runner {
   fn can_make_more(&self) -> bool {
      self.plan.overflow && !self.blocked && self.created < self.plan.max_overflow
   }

   fn has_room(&self) -> bool {
      self.destinations.iter().any(|dest| dest.free > 0) || self.can_make_more()
   }

   async fn destination_for(&mut self) -> Result<Option<usize>, ApiError> {
      if let Some(index) = self.destinations.iter().position(|dest| dest.free > 0) {
         return Ok(Some(index));
      }
      if !self.can_make_more() {
         return Ok(None);
      }
      let first_was_created = self.plan.destination == NEW_DESTINATION;
      let index = self.created + 1 + u32::from(first_was_created);
      match create_destination(&overflow_name(&self.plan.server_name, index)).await {
         Ok(dest) => {
            self.created += 1;
            self.destinations.push(dest);
            Ok(Some(self.destinations.len() - 1))
         },
         Err(err) if job_cancelled() || err.captcha || err.code == Some(ERR_MAX_GUILDS) => Err(err),
         Err(err) => {
            self.blocked = true;
            write(Level::Warn, &format!("extra server failed: {:?} {}", err.status, err.message));
            log(Outcome::Info, &format!("Couldn't create an extra server: {}", err.message));
            Ok(None)
         },
      }
   }

   /// `Err` only for errors that end the whole job.
   async fn clone_one(&mut self, item: &Item) -> Result<(), ApiError> {
      let name = sanitize_sound_name(&item.name);
      let lower = name.to_lowercase();
      if self.plan.skip
         && let Some(dest) = self.destinations.iter().find(|dest| dest.names.contains(&lower))
      {
         log(Outcome::Skipped, &format!("\"{name}\" is already in {}", dest.name));
         return Ok(());
      }
      if !self.has_room() {
         log(Outcome::Skipped, &format!("\"{name}\": no free sound slots left"));
         return Ok(());
      }

      let sound = match download(item).await {
         Ok(sound) => sound,
         Err(_) if job_cancelled() => return Err(ApiError::cancelled()),
         Err(err) => {
            log(Outcome::Failed, &format!("\"{name}\": {err}"));
            return Ok(());
         },
      };
      let mut emoji_id = if self.plan.emojis { item.emoji_id } else { None };
      let mut emoji_name = if self.plan.emojis && item.emoji_id.is_none() {
         item.emoji_name.clone()
      } else {
         None
      };
      let volume = if item.volume.is_finite() { item.volume.clamp(0.0, 1.0) } else { 1.0 };

      loop {
         let Some(index) = self.destination_for().await? else {
            log(Outcome::Skipped, &format!("\"{name}\": no free sound slots left"));
            return Ok(());
         };
         let body = format!(
            "{{\"name\":{},\"sound\":{},\"volume\":{volume},\"emoji_id\":{},\"emoji_name\":{}}}",
            json_string(&name),
            json_string(&sound),
            emoji_id.map_or_else(|| "null".to_owned(), |id| json_string(&id.to_string())),
            emoji_name.as_deref().map_or_else(|| "null".to_owned(), json_string),
         );
         let dest_id = self.destinations[index].id;
         match api(Verb::Post, &format!("/guilds/{dest_id}/soundboard-sounds"), Some(&body), true).await {
            Ok(_) => {
               let dest = &mut self.destinations[index];
               dest.free = dest.free.saturating_sub(1);
               dest.names.insert(lower);
               log(Outcome::Success, &format!("\"{name}\" copied to {}", dest.name));
               return Ok(());
            },
            Err(err) if job_cancelled() => return Err(err),
            Err(err) if err.captcha || err.code == Some(ERR_MAX_GUILDS) => return Err(err),
            Err(err) if err.is_limit() => {
               let dest = &mut self.destinations[index];
               dest.free = 0;
               let line = format!("{} is out of sound slots", dest.name);
               log(Outcome::Info, &line);
            },
            Err(err) if matches!(err.code, Some(ERR_MISSING_ACCESS | ERR_MISSING_PERMISSIONS)) => {
               let dest = &mut self.destinations[index];
               dest.free = 0;
               let line = format!("No permission to add sounds in {}", dest.name);
               log(Outcome::Info, &line);
            },
            Err(err) if (emoji_id.is_some() || emoji_name.is_some()) && err.is_emoji() => {
               emoji_id = None;
               emoji_name = None;
               log(Outcome::Info, &format!("Discord didn't take the emoji for \"{name}\", copying it without one"));
            },
            Err(err) => {
               write(Level::Warn, &format!("sound upload failed: {:?} {}", err.status, err.message));
               log(Outcome::Failed, &format!("\"{name}\": {}", err.message));
               return Ok(());
            },
         }
      }
   }

   async fn run(mut self) -> Status {
      if self.plan.destination == NEW_DESTINATION {
         match create_destination(&self.plan.server_name).await {
            Ok(dest) => self.destinations.push(dest),
            Err(err) => return self.stopped(err),
         }
      } else {
         let Ok(guild_id) = self.plan.destination.parse::<u64>() else {
            return Status::Failed("Destination server not found".to_owned());
         };
         match existing_destination(guild_id).await {
            Ok(dest) => self.destinations.push(dest),
            Err(err) => return self.stopped(err),
         }
      }

      let items = std::mem::take(&mut self.plan.items);
      let count = items.len();
      for (index, item) in items.iter().enumerate() {
         if job_cancelled() {
            return Status::Cancelled;
         }
         JOB.with_borrow_mut(|job| {
            if let Some(job) = job.as_mut() {
               job.current = Some(item.name.clone());
            }
         });
         refresh();
         if let Err(err) = self.clone_one(item).await {
            return self.stopped(err);
         }
         JOB.with_borrow_mut(|job| {
            if let Some(job) = job.as_mut() {
               job.processed += 1;
            }
         });
         refresh();
         if self.plan.delay_ms > 0
            && index + 1 < count
            && !pause(u64::from(self.plan.delay_ms), true).await
         {
            return Status::Cancelled;
         }
      }
      Status::Done
   }

   fn stopped(&self, err: ApiError) -> Status {
      if job_cancelled() {
         return Status::Cancelled;
      }
      log(Outcome::Failed, &err.message);
      Status::Failed(err.message)
   }
}

fn finish(status: Status) {
   let summary = JOB.with_borrow_mut(|job| {
      let job = job.as_mut()?;
      job.status = status.clone();
      job.current = None;
      job.waiting_until = None;
      let tail = [
         (job.failed > 0).then(|| format!("{} failed", job.failed)),
         (job.skipped > 0).then(|| format!("{} skipped", job.skipped)),
      ]
      .into_iter()
      .flatten()
      .collect::<Vec<_>>()
      .join(", ");
      Some(if tail.is_empty() {
         format!("{}/{} cloned", job.succeeded, job.total)
      } else {
         format!("{}/{} cloned ({tail})", job.succeeded, job.total)
      })
   });
   refresh();
   let Some(summary) = summary else {
      return;
   };
   match status {
      Status::Failed(reason) => toast(&format!("Sound clone stopped: {reason}")),
      Status::Cancelled => toast(&format!("Sound clone cancelled: {summary}")),
      Status::Done | Status::Running => toast(&format!("Sound clone finished: {summary}")),
   }
}

fn job_running() -> bool {
   JOB.with_borrow(|job| job.as_ref().is_some_and(Job::running))
}

async fn start_job() {
   if job_running() {
      toast("A sound clone is already running");
      refresh();
      return;
   }
   let options = Options::load();
   let plan = VIEW.with_borrow(|view| {
      let picker = view.as_ref()?.picker.as_ref()?;
      Some((
         picker.picked(),
         picker.destination.clone(),
         picker.server_name.clone(),
         picker.skip,
         picker.emojis,
         picker.overflow,
      ))
   });
   let Some((items, destination, server_name, skip, emojis, overflow)) = plan else {
      toast("Open the sound picker to start a clone");
      refresh();
      return;
   };
   if items.is_empty() {
      toast("Select at least one sound");
      refresh();
      return;
   }
   let Some(destination) = destination else {
      toast("Pick a destination server");
      refresh();
      return;
   };
   let total = items.len();
   JOB.set(Some(Job::new(total)));
   refresh();

   let runner = Runner {
      plan:         JobPlan {
         items,
         destination,
         server_name,
         skip,
         emojis,
         overflow,
         max_overflow: options.max_overflow_servers.max(0.0).floor().min(20.0) as u32,
         delay_ms: options.upload_delay.max(0.0).floor().min(600_000.0) as u32,
      },
      destinations: Vec::new(),
      created:      0,
      blocked:      false,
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

fn job_section(root: &Node) -> Result<JobNodes, String> {
   root.insert(&text("Progress", TextStyle::Heading)?, None);
   let progress = Node::create_progress(TAG_STATIC, &Progress {
      value: 0.0,
      label: "Clone progress".to_owned(),
   })
   .ok();
   if let Some(bar) = &progress {
      root.insert(bar, None);
   }
   let status = text("No clone has run yet", TextStyle::Muted)?;
   root.insert(&status, None);
   let run = toggle(TAG_RUN, RUN_LABEL, false)?;
   root.insert(&run, None);
   let log = text("", TextStyle::Code)?;
   root.insert(&log, None);
   Ok(JobNodes {
      progress,
      status,
      log,
      run,
   })
}

/// Waits for both at once, so two answers from Discord take as long as the
/// slower one.
async fn both<A, B>(first: impl Future<Output = A>, second: impl Future<Output = B>) -> (A, B) {
   let mut first = pin!(first);
   let mut second = pin!(second);
   let (mut a, mut b) = (None, None);
   poll_fn(|cx| {
      if a.is_none()
         && let Poll::Ready(done) = first.as_mut().poll(cx)
      {
         a = Some(done);
      }
      if b.is_none()
         && let Poll::Ready(done) = second.as_mut().poll(cx)
      {
         b = Some(done);
      }
      match (a.take(), b.take()) {
         (Some(first), Some(second)) => Poll::Ready((first, second)),
         (first, second) => {
            a = first;
            b = second;
            Poll::Pending
         },
      }
   })
   .await
}

async fn servers() -> Result<Servers, String> {
   let guilds = api(Verb::Get, "/users/@me/guilds?limit=200", None, false)
      .await
      .map_err(|err| err.message)?;
   let mut destinations = vec![SelectEntry {
      value: NEW_DESTINATION.to_owned(),
      label: "New server".to_owned(),
   }];
   let mut sources = Vec::new();
   for guild in guilds.items() {
      let Some(id) = guild.get("id").and_then(|id| id.unsigned()) else {
         continue;
      };
      let owner = guild.get("owner").and_then(|owner| owner.boolean()) == Some(true);
      let perms = guild.get("permissions").and_then(|perms| perms.unsigned()).unwrap_or(0);
      let allowed = owner
         || perms & PERM_ADMINISTRATOR != 0
         || perms & PERM_CREATE_GUILD_EXPRESSIONS == PERM_CREATE_GUILD_EXPRESSIONS;
      let entry = SelectEntry {
         value: id.to_string(),
         label: guild.get("name").and_then(|name| name.text()).unwrap_or_else(|| id.to_string()),
      };
      if allowed {
         destinations.push(entry.clone());
      }
      sources.push(entry);
   }
   sources.push(SelectEntry {
      value: DEFAULTS_SOURCE.to_owned(),
      label: DEFAULTS_TITLE.to_owned(),
   });
   Ok(Servers {
      destinations,
      sources,
   })
}

/// Opens the picker on `items`, the sounds of server `source`, with the ones in
/// `carried` ticked.
fn open_picker(
   source: &str,
   title: &str,
   items: Vec<Item>,
   servers: Servers,
   carried: Carried,
) -> Result<(), String> {
   if items.is_empty() {
      toast("No soundboard sounds to clone here");
      return Ok(());
   }
   let Carried {
      picked,
      destination,
      server_name,
      skip,
      emojis,
      overflow,
   } = carried;
   let wanted = picked.iter().map(|item| item.id).collect::<HashSet<_>>();
   let here = items.iter().map(|item| item.id).collect::<HashSet<_>>();
   let selected = items
      .iter()
      .map(|item| wanted.contains(&item.id))
      .collect::<Vec<_>>();
   let elsewhere = picked
      .into_iter()
      .filter(|item| !here.contains(&item.id))
      .collect::<Vec<_>>();

   let root = ui(Node::create(TAG_ROOT, &Component::Column(stack(Space::Md, Align::Stretch, false))))?;
   root.insert(&text("Sounds", TextStyle::Heading)?, None);
   let source_list = ui(Node::create_select(TAG_SOURCE, &Select {
      entries:  servers.sources.clone(),
      selected: Some(source.to_owned()),
   }))?;
   root.insert(&source_list, None);
   let summary = text(&summary_text(&selected, elsewhere.len()), TextStyle::Muted)?;
   root.insert(&summary, None);

   let bulk = ui(Node::create(TAG_STATIC, &Component::Row(stack(Space::Sm, Align::Center, true))))?;
   bulk.insert(&button(TAG_SELECT_ALL, "Select all")?, None);
   bulk.insert(&button(TAG_SELECT_NONE, "Select none")?, None);
   bulk.insert(&button(TAG_DEFAULTS, DEFAULTS_TITLE)?, None);
   let save_toggle = toggle(TAG_SAVE, SAVE_LABEL, SAVING.get())?;
   bulk.insert(&save_toggle, None);
   root.insert(&bulk, None);

   let volume_now = preview_volume();
   let volume_row = ui(Node::create(TAG_STATIC, &Component::Row(stack(Space::Sm, Align::Center, false))))?;
   volume_row.insert(&text("Preview volume", TextStyle::Label)?, None);
   let volume = ui(Node::create_slider(TAG_VOLUME, &volume_slider(volume_now)))?;
   volume_row.insert(&volume, None);
   let volume_text = text(&volume_label(volume_now), TextStyle::Muted)?;
   volume_row.insert(&volume_text, None);
   root.insert(&volume_row, None);

   let grid = ui(Node::create(
      TAG_STATIC,
      &Component::Scroll(Scroll {
         max_height: Some(420),
         columns:    2,
      }),
   ))?;
   let mut toggles = Vec::with_capacity(items.len());
   let mut plays = Vec::with_capacity(items.len());
   let mut saves = Vec::with_capacity(items.len());
   for (index, (item, &picked)) in items.iter().zip(&selected).enumerate() {
      let offset = u32::try_from(index)
         .ok()
         .filter(|offset| *offset < TAG_PLAY_BASE - TAG_SOUND_BASE)
         .ok_or_else(|| "too many sounds".to_owned())?;
      let tag = TAG_SOUND_BASE + offset;
      let row = cell(440)?;
      let play = ui(Node::create(TAG_PLAY_BASE + offset, &play_button(false)))?;
      let slot = cell(32)?;
      slot.insert(&play, None);
      row.insert(&slot, None);
      let save_one = ui(Node::create(TAG_SAVE_ONE_BASE + offset, &save_one_button(SAVING.get())))?;
      let slot = cell(64)?;
      slot.insert(&save_one, None);
      row.insert(&slot, None);
      let switch = tick(tag, &sound_label(item), picked)?;
      let slot = cell(260)?;
      slot.insert(&switch, None);
      row.insert(&slot, None);
      if let Some(emoji) = item.emoji_id
         && let Ok(image) = Node::create(
            TAG_STATIC,
            &Component::Image(Image {
               url:    emoji_url(emoji),
               width:  20,
               height: 20,
            }),
         )
      {
         row.insert(&image, None);
      }
      grid.insert(&row, None);
      toggles.push(switch);
      plays.push(play);
      saves.push(save_one);
   }
   root.insert(&grid, None);
   root.insert(&ui(Node::create(TAG_STATIC, &Component::Divider))?, None);

   root.insert(&text("Destination", TextStyle::Heading)?, None);
   let only_new = servers.destinations.len() == 1;
   let destination = if only_new {
      Some(NEW_DESTINATION.to_owned())
   } else {
      destination
   };
   let select = ui(Node::create_select(TAG_DESTINATION, &Select {
      entries:  servers.destinations.clone(),
      selected: destination.clone(),
   }))?;
   root.insert(&select, None);
   if only_new {
      root.insert(
         &text("You can't add sounds to any of your servers, so a new one is made", TextStyle::Muted)?,
         None,
      );
   }
   root.insert(&text("New server name", TextStyle::Label)?, None);
   root.insert(
      &ui(Node::create(
         TAG_SERVER_NAME,
         &Component::Input(Input {
            initial:     server_name.clone(),
            placeholder: DEFAULT_SERVER_NAME.to_owned(),
            style:       InputStyle::Plain,
            multiline:   false,
         }),
      ))?,
      None,
   );
   root.insert(&toggle(TAG_SKIP, "Skip duplicates", skip)?, None);
   root.insert(&toggle(TAG_EMOJIS, "Copy emojis", emojis)?, None);
   root.insert(&toggle(TAG_OVERFLOW, "Make extra servers", overflow)?, None);
   root.insert(&ui(Node::create(TAG_STATIC, &Component::Divider))?, None);

   let job = job_section(&root)?;
   let mounted = ui(open_page(&format!("Sound Cloner · {title}"), &root))?;
   stop_preview();
   // A server picked in the page before this one no longer counts.
   SOURCE_TURN.set(SOURCE_TURN.get().wrapping_add(1));
   VIEW.set(Some(View {
      _mounted: mounted,
      picker: Some(Picker {
         source: source.to_owned(),
         source_list,
         servers,
         elsewhere,
         items,
         selected,
         toggles,
         plays,
         saves,
         volume,
         volume_text,
         summary,
         save: save_toggle,
         destination,
         server_name,
         skip,
         emojis,
         overflow,
      }),
      job,
   }));
   refresh();
   Ok(())
}

fn open_progress() -> Result<(), String> {
   if JOB.with_borrow(Option::is_none) {
      toast("No clone has run yet");
      return Ok(());
   }
   let root = ui(Node::create(TAG_ROOT, &Component::Column(stack(Space::Md, Align::Stretch, false))))?;
   let job = job_section(&root)?;
   let mounted = ui(open_page("Sound Cloner · Progress", &root))?;
   VIEW.set(Some(View {
      _mounted: mounted,
      picker: None,
      job,
   }));
   refresh();
   Ok(())
}

/// What the client has saved of a server, its name, emojis and all.
async fn saved_guild(guild_id: u64) -> Option<Json> {
   let found = sql(
      "SELECT CAST(v AS TEXT) FROM guilds WHERE k = ? LIMIT 1".to_owned(),
      vec![format!("{guild_id:020}")],
   )
   .await
   .ok()?;
   match found.rows.first()?.first()? {
      Stored::Text(text) => Json::parse(text),
      Stored::Blob(bytes) => Json::parse(std::str::from_utf8(bytes).ok()?),
      _ => None,
   }
}

fn saved_name(guild: &Json) -> Option<String> {
   guild.get("properties")?.get("name")?.text()
}

/// The server's name, asked for only when the client has not saved it.
async fn guild_name(guild_id: u64, saved: Option<&Json>) -> String {
   if let Some(name) = saved.and_then(saved_name) {
      return name;
   }
   let guild = api(Verb::Get, &format!("/guilds/{guild_id}"), None, false).await;
   guild
      .ok()
      .and_then(|guild| guild.get("name")?.text())
      .unwrap_or_else(|| "Server".to_owned())
}

async fn guild_items(guild_id: u64) -> Result<(String, Vec<Item>), String> {
   let sounds = api(Verb::Get, &format!("/guilds/{guild_id}/soundboard-sounds"), None, false)
      .await
      .map_err(|err| err.message)?;
   let items = sound_list(&sounds);
   SOUNDLESS.with_borrow_mut(|soundless| {
      if items.is_empty() {
         soundless.insert(guild_id);
      } else {
         soundless.remove(&guild_id);
      }
   });
   let saved = saved_guild(guild_id).await;
   Ok((guild_name(guild_id, saved.as_ref()).await, items))
}

async fn default_items() -> Result<Vec<Item>, String> {
   let sounds = api(Verb::Get, "/soundboard-default-sounds", None, false)
      .await
      .map_err(|err| err.message)?;
   Ok(sound_list(&sounds))
}

fn set_all(on: bool) {
   VIEW.with_borrow_mut(|view| {
      let Some(picker) = view.as_mut().and_then(|view| view.picker.as_mut()) else {
         return;
      };
      for ((item, selected), node) in picker.items.iter().zip(&mut picker.selected).zip(&picker.toggles) {
         *selected = on;
         set_tick(node, &sound_label(item), on);
      }
      picker.show_summary();
   });
}

fn with_picker(update: impl FnOnce(&mut Picker)) {
   VIEW.with_borrow_mut(|view| {
      if let Some(picker) = view.as_mut().and_then(|view| view.picker.as_mut()) {
         update(picker);
      }
   });
}

/// The preview volume, 0 to 100: the picker slider's last value, else the setting.
fn preview_volume() -> f64 {
   let stored = storage::get(PREVIEW_VOLUME_KEY)
      .and_then(|json| Json::parse(&json))
      .and_then(|value| value.number());
   let volume = stored.unwrap_or_else(|| Options::load().preview_volume);
   if volume.is_finite() { volume.clamp(0.0, 100.0) } else { DEFAULT_PREVIEW_VOLUME }
}

fn volume_label(volume: f64) -> String {
   let icon = match volume {
      v if v <= 0.0 => "🔇",
      v if v < 50.0 => "🔉",
      _ => "🔊",
   };
   format!("{icon} {}%", volume.round())
}

#[expect(clippy::cast_possible_truncation, reason = "the volume is clamped to 0-100")]
fn volume_slider(volume: f64) -> Slider {
   Slider {
      min:   0.0,
      max:   100.0,
      step:  1.0,
      value: volume as f32,
      marks: [0.0, 25.0, 50.0, 75.0, 100.0]
         .into_iter()
         .map(|value: f32| {
            SliderMark {
               value,
               label: Some(format!("{value}")),
            }
         })
         .collect(),
   }
}

/// A sound row's save button, greyed out while a save runs, as the original's is.
fn save_one_button(saving: bool) -> Component {
   Component::Button(Button {
      label:    "Save".to_owned(),
      icon:     None,
      style:    ButtonStyle::Ghost,
      active:   false,
      disabled: saving,
   })
}

fn play_button(playing: bool) -> Component {
   Component::Button(Button {
      label:    if playing { "■" } else { "▶" }.to_owned(),
      icon:     None,
      style:    ButtonStyle::Ghost,
      active:   playing,
      disabled: false,
   })
}

/// Redraws sound `index`'s ▶ button, when the picker is open.
fn show_playing(index: usize, playing: bool) {
   VIEW.with_borrow(|view| {
      if let Some(node) = view
         .as_ref()
         .and_then(|view| view.picker.as_ref())
         .and_then(|picker| picker.plays.get(index))
      {
         let _ = node.update(&play_button(playing));
      }
   });
}

/// Listens for previews ending, once, so the ■ turns back into ▶.
fn listen_for_previews() {
   if AUDIO_LISTENERS.with_borrow(|listeners| !listeners.is_empty()) {
      return;
   }
   let mut listeners = Vec::with_capacity(2);
   for (tag, kind) in [(LISTEN_ENDED, "playback-ended"), (LISTEN_FAILED, "playback-error")] {
      match listen(tag, "audio", kind, "null") {
         Ok(listener) => listeners.push(listener),
         Err(err) => write(Level::Warn, &format!("sound previews can't tell when they end ({kind}: {})", err.name())),
      }
   }
   AUDIO_LISTENERS.set(listeners);
}

/// Stops the preview, if one plays or loads.
fn stop_preview() {
   PREVIEW_TURN.set(PREVIEW_TURN.get().wrapping_add(1));
   if let Some(index) = PREVIEW_PENDING.take() {
      show_playing(index, false);
   }
   if let Some((id, index)) = PREVIEW.take() {
      let _ = call("audio", "stop", &format!("{{\"id\":{id}}}"));
      show_playing(index, false);
   }
}

/// ▶ on sound `index`: plays it at its own volume times the preview volume, or stops it when it
/// is the one playing, as the original's button does.
async fn toggle_preview(index: usize) {
   let current = PREVIEW.get().map(|(_, at)| at).or(PREVIEW_PENDING.get());
   stop_preview();
   if current == Some(index) {
      return;
   }
   let Some(item) = VIEW.with_borrow(|view| {
      view.as_ref()?.picker.as_ref()?.items.get(index).cloned()
   }) else {
      return;
   };
   listen_for_previews();
   let turn = PREVIEW_TURN.get();
   PREVIEW_PENDING.set(Some(index));
   show_playing(index, true);
   let fetched = fetch_sound(item.id).await;
   if PREVIEW_TURN.get() != turn {
      return;
   }
   PREVIEW_PENDING.set(None);
   let (bytes, mime) = match fetched {
      Ok(sound) => sound,
      Err(err) => {
         write(Level::Warn, &format!("preview of {} failed: {err}", item.name));
         show_playing(index, false);
         return;
      },
   };
   let volume = (item.volume.clamp(0.0, 1.0) * preview_volume()).clamp(0.0, 100.0);
   let args = format!(
      "{{\"url\":{},\"volume\":{volume}}}",
      json_string(&format!("data:{mime};base64,{}", base64(&bytes)))
   );
   match call("audio", "play", &args) {
      Ok(answer) => {
         match Json::parse(&answer).and_then(|answer| answer.get("id")?.unsigned()) {
            Some(id) => PREVIEW.set(Some((id, index))),
            None => show_playing(index, false),
         }
      },
      Err(err) => {
         write(Level::Warn, &format!("preview of {} failed: {}", item.name, err.name()));
         show_playing(index, false);
         toast(&format!("Couldn't play {}", short_label(&item.name)));
      },
   }
}

/// A preview finished or failed on its own.
fn preview_over(payload: &str) {
   let Some(id) = Json::parse(payload).and_then(|payload| payload.get("id")?.unsigned()) else {
      return;
   };
   if let Some((playing, index)) = PREVIEW.get()
      && playing == id
   {
      PREVIEW.set(None);
      show_playing(index, false);
   }
}

/// The picker's slider moved: the preview volume follows, the playing preview included.
fn set_preview_volume(value: &str) {
   let Ok(volume) = value.trim().parse::<f64>() else {
      return;
   };
   if !volume.is_finite() {
      return;
   }
   let volume = volume.clamp(0.0, 100.0).round();
   let _ = storage::set(PREVIEW_VOLUME_KEY, &format!("{volume}"));
   VIEW.with_borrow(|view| {
      if let Some(picker) = view.as_ref().and_then(|view| view.picker.as_ref()) {
         let _ = picker.volume.update_slider(&volume_slider(volume));
         set_text(&picker.volume_text, &volume_label(volume), TextStyle::Muted);
      }
   });
   if let Some((id, index)) = PREVIEW.get() {
      let own = VIEW.with_borrow(|view| {
         view.as_ref()?.picker.as_ref()?.items.get(index).map(|item| item.volume)
      });
      let gain = (own.unwrap_or(1.0).clamp(0.0, 1.0) * volume).clamp(0.0, 100.0);
      let _ = call("audio", "set", &format!("{{\"id\":{id},\"volume\":{gain}}}"));
   }
}

/// Saves one sound from its row's button.
async fn save_one(index: usize) {
   let Some(item) = VIEW.with_borrow(|view| {
      view.as_ref()?.picker.as_ref()?.items.get(index).cloned()
   }) else {
      return;
   };
   let name = item.name.clone();
   save_sounds(vec![item], &name).await;
}

/// Listens for the rows and presses of the menu on `target`, `guild` or
/// `guild-header`.
fn listen_menu(target: &str) -> Result<[Listener; 2], String> {
   let only = format!(r#"{{"target":"{target}"}}"#);
   let on = |tag: u32, kind: MenusKind| {
      listen(tag, Surface::Menus.name(), kind.name(), &only).map_err(|err| err.name().to_owned())
   };
   Ok([
      on(LISTEN_ROWS, MenusKind::Rows)?,
      on(LISTEN_PRESSED, MenusKind::Pressed)?,
   ])
}

/// The fixed server menu row, for a client without the `menus` surface.
fn fixed_guild_row() -> Result<Action, String> {
   let row = ui(add_menu_action(TAG_GUILD_MENU, MenuTarget::Guild, &MenuAction {
      row:         Choice {
         label:  "Clone Sounds".to_owned(),
         icon:   None,
         danger: false,
      },
      priority:    0,
      conditional: false,
      children:    [
         "Pick Sounds…",
         "Clone All Sounds…",
         "Save All Sounds…",
         "View Clone Progress",
      ]
      .into_iter()
      .map(|label| {
         Choice {
            label:  label.to_owned(),
            icon:   None,
            danger: false,
         }
      })
      .collect(),
   }))?;
   let _ = row.place(MenuSide::With, MenuRow::Privacy.name());
   Ok(row)
}

/// The Clone Sounds row with the submenu Equicord's shows right now: nothing
/// to clone or save on a server known to have no sounds, the progress row once
/// a clone has run, and a cancel row while one runs.
fn guild_rows(payload: &str) -> String {
   let soundless = Json::parse(payload)
      .and_then(|payload| payload.get("context")?.get("guild_id")?.unsigned())
      .is_some_and(|guild| SOUNDLESS.with_borrow(|soundless| soundless.contains(&guild)));
   let running = job_running();
   let ran = JOB.with_borrow(Option::is_some);
   let mut children = vec![format!(
      r#"{{"id":"{CHILD_ID_PICK}","label":"Pick Sounds…"}}"#
   )];
   if !soundless {
      children.push(format!(
         r#"{{"id":"{CHILD_ID_ALL}","label":"Clone All Sounds…"}}"#
      ));
      children.push(format!(
         r#"{{"id":"{CHILD_ID_SAVE}","label":"Save All Sounds…"}}"#
      ));
   }
   if ran {
      let label = if running { "View Clone Progress" } else { "View Last Clone" };
      children.push(format!(r#"{{"id":"{CHILD_ID_PROGRESS}","label":"{label}"}}"#));
   }
   if running {
      children.push(format!(r#"{{"id":"{CHILD_ID_CANCEL}","label":"Cancel Running Clone","danger":true}}"#));
   }
   format!(
      r#"[{{"id":"{GUILD_ROW}","label":"Clone Sounds","group":["privacy"],"order":1,"children":[{}]}}]"#,
      children.join(",")
   )
}

/// Runs a press on the server menu row from the `menus` surface.
async fn guild_row_pressed(payload: &str) {
   let Some(pressed) = Json::parse(payload) else {
      return;
   };
   if pressed.get("id").and_then(|id| id.text()).as_deref() != Some(GUILD_ROW) {
      return;
   }
   let Some(guild) = pressed
      .get("context")
      .and_then(|context| context.get("guild_id"))
      .and_then(|id| id.unsigned())
   else {
      return;
   };
   let child = match pressed.get("child").and_then(|child| child.text()).as_deref() {
      None | Some(CHILD_ID_PICK) => CHILD_PICK,
      Some(CHILD_ID_ALL) => CHILD_ALL,
      Some(CHILD_ID_SAVE) => CHILD_SAVE,
      Some(CHILD_ID_PROGRESS) => CHILD_PROGRESS,
      Some(CHILD_ID_CANCEL) => {
         if job_running() {
            cancel_job();
            refresh();
            toast("Cancelling the sound clone");
         }
         return;
      },
      Some(_) => return,
   };
   guild_menu(guild, Some(child)).await;
}

/// The name and sounds of server `source`, or of Discord's own.
async fn source_items(source: &str) -> Result<(String, Vec<Item>), String> {
   match source.parse::<u64>() {
      Ok(guild) if source != DEFAULTS_SOURCE => guild_items(guild).await,
      _ => Ok((DEFAULTS_TITLE.to_owned(), default_items().await?)),
   }
}

async fn open_defaults(servers: Servers) -> Result<(), String> {
   let items = default_items().await?;
   open_picker(
      DEFAULTS_SOURCE,
      DEFAULTS_TITLE,
      items,
      servers,
      Carried::new(Vec::new()),
   )
}

/// Opens the picker as the settings page's button does: on the running clone
/// when there is one, else on the first server, or on Discord's own sounds when
/// that one has none.
async fn open_cloner() -> Result<(), String> {
   if job_running() {
      return open_progress();
   }
   let servers = servers().await?;
   let first = servers
      .sources
      .first()
      .map_or_else(|| DEFAULTS_SOURCE.to_owned(), |entry| entry.value.clone());
   match source_items(&first).await {
      Ok((title, items)) if !items.is_empty() => {
         open_picker(&first, &title, items, servers, Carried::new(Vec::new()))
      },
      Ok(_) => open_defaults(servers).await,
      Err(err) => {
         write(
            Level::Warn,
            &format!("the first server's sounds failed to load: {err}"),
         );
         open_defaults(servers).await
      },
   }
}

/// Goes from the server in the open picker to `source`, keeping every sound
/// picked so far.
async fn switch_source(source: String) {
   let turn = SOURCE_TURN.get().wrapping_add(1);
   SOURCE_TURN.set(turn);
   let loaded = source_items(&source).await;
   if SOURCE_TURN.get() != turn {
      return;
   }
   let result = match loaded {
      Ok((_, items)) if items.is_empty() => {
         toast("This server has no soundboard sounds");
         show_source();
         return;
      },
      Ok((title, items)) => {
         // Closed while the sounds loaded.
         let Some(picker) = VIEW.with_borrow_mut(|view| view.as_mut()?.picker.take()) else {
            return;
         };
         let carried = Carried {
            picked:      picker.picked(),
            destination: picker.destination,
            server_name: picker.server_name,
            skip:        picker.skip,
            emojis:      picker.emojis,
            overflow:    picker.overflow,
         };
         stop_preview();
         VIEW.set(None);
         open_picker(&source, &title, items, picker.servers, carried)
      },
      Err(err) => Err(err),
   };
   if let Err(err) = result {
      write(
         Level::Warn,
         &format!("a server's sounds failed to load: {err}"),
      );
      toast(&format!("Couldn't load the sounds: {err}"));
      show_source();
   }
}

/// Puts the picker's server list back on the server it shows.
fn show_source() {
   with_picker(|picker| {
      let _ = picker.source_list.update_select(&Select {
         entries:  picker.servers.sources.clone(),
         selected: Some(picker.source.clone()),
      });
   });
}

/// The settings page: the original's button, then its settings.
fn define_settings() {
   let mut fields = vec![
      Field {
         key:         OPEN_ROW_KEY.to_owned(),
         title:       String::new(),
         description: None,
         kind:        FieldKind::Notice(false),
      },
      Field {
         key:         OPEN_KEY.to_owned(),
         title:       "Open Sound Cloner".to_owned(),
         description: Some("primary".to_owned()),
         kind:        FieldKind::Basic(SettingKind::Button(None)),
      },
   ];
   fields.extend(Options::specs());
   define_page(&fields);
}

/// Opens what server menu entry `child` asks for on `guild`.
async fn guild_menu(guild: u64, child: Option<u32>) {
   let result = match child {
      Some(CHILD_PROGRESS) => open_progress(),
      Some(CHILD_SAVE) => {
         match guild_items(guild).await {
            Ok((_, items)) if items.is_empty() => {
               toast("This server has no soundboard sounds");
               Ok(())
            },
            Ok((name, items)) => {
               save_sounds(items, &name).await;
               Ok(())
            },
            Err(err) => Err(err),
         }
      },
      None | Some(CHILD_PICK | CHILD_ALL) => {
         match both(guild_items(guild), servers()).await {
            (Ok((_, items)), Ok(servers)) if items.is_empty() && child != Some(CHILD_ALL) => {
               open_defaults(servers).await
            },
            (Ok((name, items)), Ok(servers)) => {
               let picked = if child == Some(CHILD_ALL) { items.clone() } else { Vec::new() };
               open_picker(&guild.to_string(), &name, items, servers, Carried::new(picked))
            },
            (Err(err), _) | (_, Err(err)) => Err(err),
         }
      },
      Some(_) => Ok(()),
   };
   if let Err(err) = result {
      write(Level::Warn, &format!("sound cloner menu failed: {err}"));
      toast(&format!("Couldn't open the sound cloner: {err}"));
   }
}

struct SoundboardCloner;

#[sunbird_sdk::plugin(
   grants: [gateway, discord_write, http, files, surfaces],
   description: "Copy soundboard sounds from any server you're in, or Discord's defaults, into servers you manage, making new servers when slots run out. Right-click a server and pick Clone Sounds. Sounds can also be saved to your PC.",
   version: "1.1.5",
   min_sunbird: "2026.12.24.0100",
   author: "Cindercord",
   platform: "desktop",
)]
impl Plugin for SoundboardCloner {
   async fn init() -> Result<(), String> {
      define_settings();
      // The fixed row shows in both server menus, so it stands in only where
      // the right-click menu has no surface.
      match listen_menu("guild") {
         Ok(listeners) => {
            let mut listeners = Vec::from(listeners);
            match listen_menu("guild-header") {
               Ok(header) => listeners.extend(header),
               Err(err) => {
                  write(
                     Level::Info,
                     &format!("no row under the server's name: {err}"),
                  )
               },
            }
            MENU_LISTENERS.set(listeners);
         },
         Err(err) => {
            write(
               Level::Info,
               &format!("server menu surface: {err}; using the fixed row"),
            );
            ACTIONS.set(vec![fixed_guild_row()?]);
         },
      }
      Ok(())
   }

   fn surface_filter(tag: u32, _area: String, _kind: String, payload: String) -> Option<String> {
      (tag == LISTEN_ROWS).then(|| guild_rows(&payload))
   }

   async fn account_switched(_user: u64) {
      if job_running() {
         cancel_job();
         toast("Account switched, stopping the sound clone");
      }
   }

   async fn menu_action(tag: u32, child: Option<u32>, target: MenuTarget, id: u64) {
      if tag != TAG_GUILD_MENU || !matches!(target, MenuTarget::Guild) {
         return;
      }
      guild_menu(id, child).await;
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match (tag, event) {
         (TAG_ROOT, Event::Dismissed) => {
            stop_preview();
            VIEW.set(None);
            AUDIO_LISTENERS.set(Vec::new());
         },
         (TAG_VOLUME, Event::Input(value)) => set_preview_volume(&value),
         (tag, Event::Press) if (TAG_PLAY_BASE..TAG_SAVE_ONE_BASE).contains(&tag) => {
            toggle_preview((tag - TAG_PLAY_BASE) as usize).await;
         },
         (tag, Event::Press) if tag >= TAG_SAVE_ONE_BASE => save_one((tag - TAG_SAVE_ONE_BASE) as usize).await,
         (TAG_SELECT_ALL, Event::Press) => set_all(true),
         (TAG_SELECT_NONE, Event::Press) => set_all(false),
         (TAG_DEFAULTS, Event::Press) => switch_source(DEFAULTS_SOURCE.to_owned()).await,
         (TAG_SOURCE, Event::Input(source)) => switch_source(source).await,
         (TAG_DESTINATION, Event::Input(value)) => with_picker(|picker| picker.destination = Some(value)),
         (TAG_SERVER_NAME, Event::Input(value) | Event::Submit(value)) => {
            with_picker(|picker| picker.server_name = value);
         },
         (TAG_SKIP, Event::Toggled(on)) => with_picker(|picker| picker.skip = on),
         (TAG_EMOJIS, Event::Toggled(on)) => with_picker(|picker| picker.emojis = on),
         (TAG_OVERFLOW, Event::Toggled(on)) => with_picker(|picker| picker.overflow = on),
         (TAG_RUN, Event::Toggled(true)) => start_job().await,
         (TAG_SAVE, Event::Toggled(true)) => {
            if let Some(items) = picked_sounds() {
               save_sounds(items, PICKED_TITLE).await;
            }
         },
         (TAG_SAVE, Event::Toggled(false)) => {
            if SAVING.get() {
               SAVE_CANCEL.set(true);
            }
         },
         (TAG_RUN, Event::Toggled(false)) => {
            cancel_job();
            refresh();
         },
         (tag, Event::Toggled(on)) if (TAG_SOUND_BASE..TAG_PLAY_BASE).contains(&tag) => {
            let index = (tag - TAG_SOUND_BASE) as usize;
            with_picker(|picker| {
               if let Some(selected) = picker.selected.get_mut(index) {
                  *selected = on;
                  picker.show_summary();
               }
            });
         },
         _ => {},
      }
   }

   async fn surface_event(tag: u32, _area: String, _kind: String, payload: String) {
      match tag {
         LISTEN_ENDED | LISTEN_FAILED => preview_over(&payload),
         LISTEN_PRESSED => guild_row_pressed(&payload).await,
         _ => {},
      }
   }

   async fn setting_changed(key: String, _value: Setting) {
      if key == PREVIEW_VOLUME_KEY {
         storage::delete(PREVIEW_VOLUME_KEY);
      }
   }

   async fn setting_pressed(key: String) {
      if key != OPEN_KEY || OPENING.replace(true) {
         return;
      }
      let opened = open_cloner().await;
      OPENING.set(false);
      if let Err(err) = opened {
         write(
            Level::Warn,
            &format!("couldn't open the sound cloner: {err}"),
         );
         toast("Couldn't open the sound cloner");
      }
   }
}
