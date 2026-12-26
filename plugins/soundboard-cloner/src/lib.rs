mod fold;
mod library;
mod window;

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
   pin::{
      Pin,
      pin,
   },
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
   files::{
      FileError,
      save,
      save_as,
   },
   gateway::Payload,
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
      set as set_setting,
   },
   storage,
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
      add_menu_action,
      notify,
      toast,
   },
};
use sunbird_sdk::{
   MenuRow,
   MenusKind,
   Surface,
};
use window::{
   Init,
   Step,
};

const TAG_GUILD_MENU: u32 = 1;

/// Listener tags for the `audio` surface.
const LISTEN_ENDED: u32 = 1;
const LISTEN_FAILED: u32 = 2;
/// Listener tags for the server menu rows on the `menus` surface.
const LISTEN_ROWS: u32 = 3;
const LISTEN_PRESSED: u32 = 4;
/// Gateway tags: a server's sounds changed, and a new session began.
const LISTEN_SOUNDS: u32 = 1;
const LISTEN_READY: u32 = 2;
/// The volume setting, and where versions before it kept the picker's slider.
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

const PLUGIN_TITLE: &str = "SoundboardCloner";
/// Discord's toasts cut text off after about two lines.
const TOAST_FITS: usize = 50;

const MAX_SOUND_BYTES: usize = 512 * 1024;
const NEW_GUILD_SOUND_SLOTS: u32 = 8;
const MAX_LOG_ENTRIES: usize = 500;
const MAX_RETRIES: u32 = 20;
const DEFAULT_SERVER_NAME: &str = "Sound Vault";
const DEFAULTS_TITLE: &str = "Discord Defaults";
/// The server Discord's own sounds are filed under.
const DEFAULTS_SOURCE: u64 = 0;
/// The zip the picker's sounds are saved in.
const PICKED_TITLE: &str = "Soundboard Sounds";
/// How long opening the cloner waits for the sounds, in milliseconds.
const LOAD_WAIT: u32 = 15_000;
/// Sounds downloaded at once for a zip.
const DOWNLOADS_AT_ONCE: usize = 4;
/// How often a request that can be cancelled looks whether it was, in milliseconds.
const CANCEL_CHECK: u32 = 100;
const WRITE_CHUNK: usize = 1 << 20;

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
   /// The server it is from.
   source:     u64,
}

/// Where a clone goes.
#[derive(Clone, PartialEq, Eq)]
enum Target {
   Existing(u64),
   Create(String),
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

struct LogEntry {
   outcome: Outcome,
   /// The sound it is about.
   name:    Option<String>,
   message: String,
}

/// A server a clone copies to.
struct Reached {
   id:      u64,
   name:    String,
   created: bool,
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
   destinations:  Vec<Reached>,
   log:           VecDeque<LogEntry>,
   started:       u64,
   finished:      Option<u64>,
   cancel:        bool,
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
         destinations: Vec::new(),
         log: VecDeque::new(),
         started: now(),
         finished: None,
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

/// What the destination step asks about besides the server.
#[derive(Clone)]
struct CloneOptions {
   skip:          bool,
   emojis:        bool,
   overflow:      bool,
   overflow_name: String,
   max_overflow:  u32,
   delay_ms:      u32,
}

impl CloneOptions {
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_sign_loss,
      reason = "both are clamped to what fits"
   )]
   fn load() -> Self {
      let options = Options::load();
      Self {
         skip:          options.skip_duplicates,
         emojis:        options.keep_emojis,
         overflow:      options.overflow_servers,
         overflow_name: options.new_server_name,
         max_overflow:  options.max_overflow_servers.floor().clamp(0.0, 20.0) as u32,
         delay_ms:      options.upload_delay.floor().clamp(0.0, 600_000.0) as u32,
      }
   }

   /// Keeps them as the settings, for the next clone.
   fn remember(&self) {
      set_setting("skipDuplicates", &Setting::Switch(self.skip));
      set_setting("keepEmojis", &Setting::Switch(self.emojis));
      set_setting("overflowServers", &Setting::Switch(self.overflow));
      set_setting("newServerName", &Setting::Text(self.overflow_name.clone()));
   }
}

/// A sound being previewed.
#[derive(Clone, Copy)]
struct Preview {
   /// The `audio` surface's id for it.
   playing: u64,
   sound:   u64,
   /// The sound's own volume, 0 to 1.
   volume:  f64,
}

thread_local! {
   /// The running clone, or the last one.
   static JOB: RefCell<Option<Job>> = const { RefCell::new(None) };
   /// Set while the cloner loads what it opens with, so a second press waits.
   static OPENING: Cell<bool> = const { Cell::new(false) };
   static ACTIONS: RefCell<Vec<Action>> = const { RefCell::new(Vec::new()) };
   /// The server menu's `menus` surface listeners.
   static MENU_LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
   /// Set while sounds are being saved to the PC, so a second save doesn't start.
   static SAVING: Cell<bool> = const { Cell::new(false) };
   static PREVIEW: Cell<Option<Preview>> = const { Cell::new(None) };
   /// The sound a preview is being downloaded for, so a second press while it loads wins.
   static PREVIEW_PENDING: Cell<Option<u64>> = const { Cell::new(None) };
   /// Bumped on every press, so a download that finishes late knows it was overtaken.
   static PREVIEW_TURN: Cell<u64> = const { Cell::new(0) };
   static AUDIO_LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
}

/// Says `text`, as a notification where a toast would cut it off.
fn say(text: &str) {
   if text.encode_utf16().count() <= TOAST_FITS {
      toast(text);
   } else {
      notify(PLUGIN_TITLE, Some(text), false);
   }
}

/// `n` of `word`, like `3 sounds`.
fn plural(n: usize, word: &str) -> String {
   format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

/// Runs `jobs`, `limit` of them at once.
async fn all_of<F: Future>(limit: usize, jobs: impl IntoIterator<Item = F>) -> Vec<F::Output> {
   let mut waiting = jobs.into_iter();
   let mut running = Vec::<Pin<Box<F>>>::new();
   let mut done = Vec::new();
   poll_fn(|cx| {
      loop {
         while running.len() < limit
            && let Some(job) = waiting.next()
         {
            running.push(Box::pin(job));
         }
         if running.is_empty() {
            return Poll::Ready(());
         }
         let before = done.len();
         running.retain_mut(|job| {
            match job.as_mut().poll(cx) {
               Poll::Ready(output) => {
                  done.push(output);
                  false
               },
               Poll::Pending => true,
            }
         });
         if done.len() == before {
            return Poll::Pending;
         }
      }
   })
   .await;
   done
}

struct ApiError {
   status:      Option<u16>,
   code:        Option<i64>,
   retry_after: Option<f64>,
   message:     String,
   captcha:     bool,
   emoji_field: bool,
   /// The user cancelled, and nothing went wrong.
   cancelled:   bool,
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
         cancelled:   false,
      }
   }

   fn cancelled() -> Self {
      Self {
         cancelled: true,
         ..Self::plain("Cancelled")
      }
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
         .unwrap_or_else(|| "Unknown error".to_owned())
   };
   ApiError {
      status: Some(status),
      code: field("code").and_then(|code| code.integer()),
      retry_after: field("retry_after").and_then(|after| after.number()),
      message,
      captcha,
      emoji_field,
      cancelled: false,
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
      if cancellable {
         window::tick();
      }
      if left == 0 {
         return true;
      }
      sleep(u32::try_from(left.min(250)).unwrap_or(250)).await;
   }
}

/// What `work` comes to, or None as soon as the job is cancelled.
async fn unless_cancelled<T>(work: impl Future<Output = T>) -> Option<T> {
   if job_cancelled() {
      return None;
   }
   let mut work = pin!(work);
   let mut cancelled = pin!(async {
      while !job_cancelled() {
         sleep(CANCEL_CHECK).await;
      }
   });
   poll_fn(|cx| {
      if let Poll::Ready(done) = work.as_mut().poll(cx) {
         return Poll::Ready(Some(done));
      }
      cancelled.as_mut().poll(cx).map(|()| None)
   })
   .await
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
         Verb::Get if cancellable => {
            unless_cancelled(get(path.to_owned()))
               .await
               .ok_or_else(ApiError::cancelled)?
         },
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
      if !cancellable {
         pause(wait_ms, false).await;
         continue;
      }
      set_waiting(Some(now().saturating_add(wait_ms)));
      let finished = pause(wait_ms, true).await;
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
async fn download(item: &Item) -> Result<String, ApiError> {
   let (bytes, mime) = unless_cancelled(fetch_sound(item.id))
      .await
      .ok_or_else(ApiError::cancelled)?
      .map_err(ApiError::plain)?;
   if bytes.len() > MAX_SOUND_BYTES {
      return Err(ApiError::plain(format!(
         "File is {} KB, Discord allows {} KB",
         bytes.len().div_ceil(1024),
         MAX_SOUND_BYTES / 1024
      )));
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

/// The name a saved file gets: letters without their accents, digits, `_` and `-` only, so it is
/// safe everywhere.
fn saved_file_name(stem: &str, ext: &str, fallback: &str) -> String {
   let mut clean = String::new();
   // One `_` stands for a run of anything else.
   let mut other = false;
   for ch in stem.chars() {
      if ch == '_' {
         clean.push(ch);
         other = false;
         continue;
      }
      let mut ascii = [0; 4];
      let letters = if ch.is_ascii() { &*ch.encode_utf8(&mut ascii) } else { fold::fold(ch).unwrap_or("_") };
      for ch in letters.chars() {
         if ch.is_ascii_alphanumeric() || ch == '-' {
            clean.push(ch);
            other = false;
         } else if !other {
            clean.push('_');
            other = true;
         }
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

/// Asks where to save `bytes` as `name` and says so once they are there.
/// False when the user cancelled.
async fn save_bytes(name: String, bytes: Vec<u8>) -> Result<bool, String> {
   let file = match save_as(name.clone()).await {
      Ok(Some(file)) => file,
      Ok(None) => return Ok(false),
      Err(FileError::NotOnThisPlatform) => {
         save(name.clone(), bytes).await?;
         say(&format!("Saved {name}"));
         return Ok(true);
      },
      Err(FileError::AlreadyExists) => return Err("that file already exists".to_owned()),
      Err(err) => return Err(err.name().to_owned()),
   };
   for chunk in bytes.chunks(WRITE_CHUNK) {
      file
         .write(chunk.to_vec())
         .await
         .map_err(|err| err.name().to_owned())?;
   }
   say(&format!("Saved {}", file.name()));
   Ok(true)
}

/// Saves sounds to the PC: one as its own file, several as the zip
/// `zip_name` with a folder for each server.
async fn save_sounds(items: Vec<Item>, zip_name: &str) {
   if items.is_empty() || SAVING.replace(true) {
      return;
   }
   window::show_saving();
   let saved = save_all(&items, zip_name).await;
   SAVING.set(false);
   window::show_saving();
   if let Err(err) = saved {
      write(Level::Warn, &format!("saving sounds failed: {err}"));
      say(&format!("Couldn't save: {err}"));
   }
}

async fn save_all(items: &[Item], zip_name: &str) -> Result<(), String> {
   if let [item] = items {
      let (bytes, mime) = fetch_sound(item.id).await?;
      let name = saved_file_name(&item.name, extension(mime), &format!("sound_{}", item.id));
      return save_bytes(name, bytes).await.map(drop);
   }

   say(&format!("Downloading {}…", plural(items.len(), "sound")));
   let files = RefCell::new((HashSet::new(), Vec::with_capacity(items.len())));
   all_of(
      DOWNLOADS_AT_ONCE,
      items.iter().map(|item| keep_for_zip(item, &files)),
   )
   .await;
   let (_, files) = files.into_inner();
   let saved = files.len();
   if saved == 0 {
      return Err("None of the sounds could be downloaded".to_owned());
   }
   let name = saved_file_name(zip_name, "zip", "Soundboard_Sounds");
   let failed = items.len() - saved;
   if save_bytes(name, zip(&files)?).await? && failed > 0 {
      say(&format!(
         "Zipped {saved} of {} sounds. {failed} couldn't be downloaded.",
         items.len()
      ));
   }
   Ok(())
}

/// The paths a zip has already, in lower case, and its files.
type ZipFiles = (HashSet<String>, Vec<(String, Vec<u8>)>);

async fn keep_for_zip(item: &Item, files: &RefCell<ZipFiles>) {
   let (bytes, mime) = match fetch_sound(item.id).await {
      Ok(sound) => sound,
      Err(err) => {
         write(
            Level::Warn,
            &format!("couldn't download sound {}: {err}", item.id),
         );
         return;
      },
   };
   let (used, files) = &mut *files.borrow_mut();
   let ext = extension(mime);
   let folder = zip_part_name(&source_name(item.source), "Server");
   let base = format!("{folder}/{}", zip_part_name(&item.name, "sound"));
   let mut path = format!("{base}.{ext}");
   let mut n = 2;
   while !used.insert(path.to_lowercase()) {
      path = format!("{base} ({n}).{ext}");
      n += 1;
   }
   files.push((path, bytes));
}

fn source_name(source: u64) -> String {
   if source == DEFAULTS_SOURCE {
      return DEFAULTS_TITLE.to_owned();
   }
   library::find(source).map_or_else(|| source.to_string(), |guild| guild.name)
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

fn sound_item(value: &Json, source: u64) -> Option<Item> {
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
      source,
   })
}

/// A sound list as Discord returns it: a bare array, or `{ "items": [...] }`.
fn sound_list(json: &Json, source: u64) -> Vec<Item> {
   let list = match json.kind() {
      Kind::Array => json.items(),
      _ => json.get("items").map(|items| items.items()).unwrap_or_default(),
   };
   list.iter().filter_map(|sound| sound_item(sound, source)).collect()
}

fn log(outcome: Outcome, message: String, item: Option<&Item>) {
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
      job.log.push_back(LogEntry {
         outcome,
         name: item.map(|item| item.name.clone()),
         message,
      });
   });
   window::show_logged();
}

fn set_waiting(until: Option<u64>) {
   JOB.with_borrow_mut(|job| {
      if let Some(job) = job.as_mut() {
         job.waiting_until = until;
      }
   });
   window::show_job();
}

/// Has the job's window list `dest`.
fn reached(dest: &Destination, created: bool) {
   JOB.with_borrow_mut(|job| {
      if let Some(job) = job.as_mut() {
         job.destinations.push(Reached {
            id: dest.id,
            name: dest.name.clone(),
            created,
         });
      }
   });
   window::show_destinations();
}

async fn existing_destination(guild_id: u64) -> Result<Destination, ApiError> {
   let guild = match api(Verb::Get, &format!("/guilds/{guild_id}"), None, true).await {
      Err(err) if matches!(err.status, Some(403 | 404)) => {
         return Err(ApiError::plain("That server isn't available anymore"));
      },
      guild => guild?,
   };
   let max = library::slots_for(&guild);
   let sounds = api(Verb::Get, &format!("/guilds/{guild_id}/soundboard-sounds"), None, true).await?;
   let sounds = sound_list(&sounds, guild_id);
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
      empty if empty.is_empty() => DEFAULT_SERVER_NAME.to_owned(),
      clean => clean,
   };
   log(Outcome::Info, format!("Creating server \"{clean}\"…"), None);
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
   library::created(id, &created);
   let dest = Destination {
      id,
      name: created,
      free: NEW_GUILD_SOUND_SLOTS,
      names: HashSet::new(),
   };
   reached(&dest, true);
   log(
      Outcome::Info,
      format!("Created server \"{}\"", dest.name),
      None,
   );
   Ok(dest)
}

fn overflow_name(base: &str, index: u32) -> String {
   let base = match sanitize_server_name(base).chars().take(95).collect::<String>() {
      short if short.chars().count() < 2 => DEFAULT_SERVER_NAME.to_owned(),
      base => base,
   };
   if index <= 1 { base } else { format!("{base} {index}") }
}

struct Runner {
   items:        Vec<Item>,
   target:       Target,
   options:      CloneOptions,
   destinations: Vec<Destination>,
   created:      u32,
   blocked:      bool,
   /// Whether anything was sent to Discord for the sound at hand.
   sent:         bool,
}

impl Runner {
   fn can_make_more(&self) -> bool {
      self.options.overflow && !self.blocked && self.created < self.options.max_overflow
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
      let first_was_created = matches!(self.target, Target::Create(_));
      let index = self.created + 1 + u32::from(first_was_created);
      self.sent = true;
      match create_destination(&overflow_name(&self.options.overflow_name, index)).await {
         Ok(dest) => {
            self.created += 1;
            self.destinations.push(dest);
            Ok(Some(self.destinations.len() - 1))
         },
         Err(err) if err.cancelled || err.captcha || err.code == Some(ERR_MAX_GUILDS) => Err(err),
         Err(err) => {
            self.blocked = true;
            write(Level::Warn, &format!("extra server failed: {:?} {}", err.status, err.message));
            log(
               Outcome::Info,
               format!("Couldn't create an extra server: {}", err.message),
               None,
            );
            Ok(None)
         },
      }
   }

   /// `Err` only for errors that end the whole job.
   async fn clone_one(&mut self, item: &Item) -> Result<(), ApiError> {
      let name = sanitize_sound_name(&item.name);
      let lower = name.to_lowercase();
      if self.options.skip
         && let Some(dest) = self.destinations.iter().find(|dest| dest.names.contains(&lower))
      {
         log(
            Outcome::Skipped,
            format!("\"{name}\" is already in {}", dest.name),
            Some(item),
         );
         return Ok(());
      }
      if !self.has_room() {
         log(
               Outcome::Skipped,
               "No free sound slots left".to_owned(),
               Some(item),
            );
         return Ok(());
      }

      let sound = match download(item).await {
         Ok(sound) => sound,
         Err(err) if err.cancelled => return Err(err),
         Err(err) => {
            log(Outcome::Failed, err.message, Some(item));
            return Ok(());
         },
      };
      let mut emoji_id = if self.options.emojis { item.emoji_id } else { None };
      let mut emoji_name = if self.options.emojis && item.emoji_id.is_none() {
         item.emoji_name.clone()
      } else {
         None
      };
      let volume = if item.volume.is_finite() { item.volume.clamp(0.0, 1.0) } else { 1.0 };

      loop {
         let Some(index) = self.destination_for().await? else {
            log(
               Outcome::Skipped,
               "No free sound slots left".to_owned(),
               Some(item),
            );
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
         self.sent = true;
         match api(Verb::Post, &format!("/guilds/{dest_id}/soundboard-sounds"), Some(&body), true).await {
            Ok(sound) => {
               library::copied(sound_item(&sound, dest_id).unwrap_or_else(|| {
                  Item {
                     name: name.clone(),
                     source: dest_id,
                     ..item.clone()
                  }
               }));
               let dest = &mut self.destinations[index];
               dest.free = dest.free.saturating_sub(1);
               dest.names.insert(lower);
               log(
                  Outcome::Success,
                  format!("Copied to {}", dest.name),
                  Some(item),
               );
               return Ok(());
            },
            Err(err) if err.cancelled || err.captcha || err.code == Some(ERR_MAX_GUILDS) => return Err(err),
            Err(err) if err.is_limit() => {
               let dest = &mut self.destinations[index];
               dest.free = 0;
               let line = format!("{} is out of sound slots", dest.name);
               log(Outcome::Info, line, None);
            },
            Err(err) if matches!(err.code, Some(ERR_MISSING_ACCESS | ERR_MISSING_PERMISSIONS)) => {
               let dest = &mut self.destinations[index];
               dest.free = 0;
               let line = format!("No permission to add sounds in {}", dest.name);
               log(Outcome::Info, line, None);
            },
            Err(err) if (emoji_id.is_some() || emoji_name.is_some()) && err.is_emoji() => {
               emoji_id = None;
               emoji_name = None;
               log(
                  Outcome::Info,
                  format!("Discord didn't accept the emoji for \"{name}\", copying it without one"),
                  Some(item),
               );
            },
            Err(err) => {
               write(Level::Warn, &format!("sound upload failed: {:?} {}", err.status, err.message));
               log(Outcome::Failed, err.message, Some(item));
               return Ok(());
            },
         }
      }
   }

   async fn run(mut self) -> Status {
      let first = match &self.target {
         Target::Create(name) => create_destination(name).await,
         Target::Existing(id) => {
            let dest = existing_destination(*id).await;
            if let Ok(dest) = &dest {
               reached(dest, false);
            }
            dest
         },
      };
      match first {
         Ok(dest) => self.destinations.push(dest),
         Err(err) => return stopped(err),
      }

      let items = std::mem::take(&mut self.items);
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
         self.sent = false;
         if let Err(err) = self.clone_one(item).await {
            return stopped(err);
         }
         JOB.with_borrow_mut(|job| {
            if let Some(job) = job.as_mut() {
               job.processed += 1;
            }
         });
         window::show_job();
         if self.sent
            && self.options.delay_ms > 0
            && index + 1 < count
            && !pause(u64::from(self.options.delay_ms), true).await
         {
            return Status::Cancelled;
         }
      }
      if job_cancelled() { Status::Cancelled } else { Status::Done }
   }
}

fn stopped(err: ApiError) -> Status {
   if job_cancelled() {
      return Status::Cancelled;
   }
   write(
      Level::Warn,
      &format!("the clone stopped: {:?} {}", err.status, err.message),
   );
   JOB.with_borrow_mut(|job| {
      if let Some(job) = job.as_mut() {
         let name = job.current.clone();
         if job.log.len() >= MAX_LOG_ENTRIES {
            job.log.pop_front();
         }
         job.log.push_back(LogEntry {
            outcome: Outcome::Info,
            name,
            message: format!("Stopped: {}", err.message),
         });
      }
   });
   window::show_logged();
   Status::Failed(err.message)
}

fn finish(status: Status) {
   let summary = JOB.with_borrow_mut(|job| {
      let job = job.as_mut()?;
      job.status = status.clone();
      job.current = None;
      job.waiting_until = None;
      job.finished = Some(now());
      let tail = [(job.failed, "failed"), (job.skipped, "skipped")]
         .into_iter()
         .filter(|(count, _)| *count > 0)
         .map(|(count, what)| format!("{count} {what}"))
         .collect::<Vec<_>>()
         .join(", ");
      let copied = format!("{}/{} copied", job.succeeded, job.total);
      Some(if tail.is_empty() { copied } else { format!("{copied} ({tail})") })
   });
   window::show_finished();
   let Some(summary) = summary else {
      return;
   };
   say(&match status {
      Status::Failed(reason) => format!("Sound clone stopped: {reason}"),
      Status::Cancelled => format!("Sound clone cancelled: {summary}"),
      Status::Done | Status::Running => format!("Sound clone finished: {summary}"),
   });
}

fn job_running() -> bool {
   JOB.with_borrow(|job| job.as_ref().is_some_and(Job::running))
}

/// Copies `items` to `target`. The caller has made sure no other clone runs.
async fn run_job(items: Vec<Item>, target: Target, options: CloneOptions) {
   let runner = Runner {
      items,
      target,
      options,
      destinations: Vec::new(),
      created: 0,
      blocked: false,
      sent: false,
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

/// The cloner as `init` asks for it, once the sounds are there. It opens with
/// what has loaded after [`LOAD_WAIT`], and takes in the rest later.
async fn open_cloner(init: Init) {
   if OPENING.replace(true) {
      return;
   }
   let progress = init.step == Step::Progress;
   let focus = init.focus.or(init.all_from);
   let show = |init| {
      if let Err(err) = window::open(init) {
         write(
            Level::Warn,
            &format!("couldn't open the sound cloner: {}", err.name()),
         );
         say("Couldn't open the sound cloner");
      }
   };
   if progress {
      show(init);
      OPENING.set(false);
      return;
   }
   let mut loading = pin!(library::load(focus));
   let mut wait = pin!(sleep(LOAD_WAIT));
   let loaded = poll_fn(|cx| {
      if loading.as_mut().poll(cx).is_ready() {
         return Poll::Ready(true);
      }
      wait.as_mut().poll(cx).map(|()| false)
   })
   .await;
   show(init);
   OPENING.set(false);
   if !loaded {
      loading.await;
      window::show_groups();
      window::draw_rest().await;
   }
   window::load_room().await;
}

/// Moves the volume an earlier version kept to itself into the setting.
fn adopt_volume() {
   let Some(json) = storage::get(PREVIEW_VOLUME_KEY) else {
      return;
   };
   let volume = Json::parse(&json).and_then(|value| value.number());
   if volume.is_none_or(|volume| set_setting(PREVIEW_VOLUME_KEY, &Setting::Number(volume))) {
      storage::delete(PREVIEW_VOLUME_KEY);
   }
}

/// The preview volume, 0 to 100.
fn preview_volume() -> f64 {
   let volume = Options::load().preview_volume;
   if volume.is_finite() { volume.clamp(0.0, 100.0) } else { DEFAULT_PREVIEW_VOLUME }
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
   if let Some(sound) = PREVIEW_PENDING.take() {
      window::show_playing(sound, false);
   }
   if let Some(preview) = PREVIEW.take() {
      let _ = call("audio", "stop", &format!("{{\"id\":{}}}", preview.playing));
      window::show_playing(preview.sound, false);
   }
}

/// The sound that plays or is about to.
fn previewed() -> Option<u64> {
   PREVIEW.get().map(|preview| preview.sound).or(PREVIEW_PENDING.get())
}

/// Plays `item` at its own volume times the preview volume, or stops it when it is the one playing.
async fn toggle_preview(item: Item) {
   let current = previewed();
   stop_preview();
   if current == Some(item.id) {
      return;
   }
   listen_for_previews();
   let turn = PREVIEW_TURN.get();
   PREVIEW_PENDING.set(Some(item.id));
   window::show_playing(item.id, true);
   let fetched = fetch_sound(item.id).await;
   if PREVIEW_TURN.get() != turn {
      return;
   }
   PREVIEW_PENDING.set(None);
   let own = if item.volume.is_finite() { item.volume.clamp(0.0, 1.0) } else { 1.0 };
   let played = fetched.and_then(|(bytes, mime)| {
      let args = format!(
         "{{\"url\":{},\"volume\":{}}}",
         json_string(&format!("data:{mime};base64,{}", base64(&bytes))),
         own * preview_volume(),
      );
      let answer = call("audio", "play", &args).map_err(|err| err.name().to_owned())?;
      Json::parse(&answer)
         .and_then(|answer| answer.get("id")?.unsigned())
         .ok_or_else(|| "no id for it".to_owned())
   });
   match played {
      Ok(playing) => {
         PREVIEW.set(Some(Preview {
            playing,
            sound: item.id,
            volume: own,
         }));
      },
      Err(err) => {
         write(
            Level::Warn,
            &format!("preview of {} failed: {err}", item.name),
         );
         window::show_playing(item.id, false);
      },
   }
}

/// A preview finished or failed on its own.
fn preview_over(payload: &str) {
   let ended = Json::parse(payload).and_then(|payload| payload.get("id")?.unsigned());
   if let Some(preview) = PREVIEW.get()
      && ended == Some(preview.playing)
   {
      PREVIEW.set(None);
      window::show_playing(preview.sound, false);
   }
}

/// The picker's slider moved: the preview volume follows, the playing preview included.
fn set_preview_volume(value: &str) {
   let Some(volume) = value.trim().parse::<f64>().ok().filter(|volume| volume.is_finite()) else {
      return;
   };
   let volume = volume.clamp(0.0, 100.0).round();
   set_setting(PREVIEW_VOLUME_KEY, &Setting::Number(volume));
   window::show_volume(volume);
   if let Some(preview) = PREVIEW.get() {
      let _ = call(
         "audio",
         "set",
         &format!(
            "{{\"id\":{},\"volume\":{}}}",
            preview.playing,
            preview.volume * volume
         ),
      );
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
      on(LISTEN_ROWS, MenusKind::Rows)?,
      on(LISTEN_PRESSED, MenusKind::Pressed)?,
   ])
}

/// The fixed server menu row, for a client without the `menus` surface.
fn fixed_guild_row() -> Result<Action, String> {
   let row = add_menu_action(TAG_GUILD_MENU, MenuTarget::Guild, &MenuAction {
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
   })
   .map_err(|err| err.name().to_owned())?;
   let _ = row.place(MenuSide::With, MenuRow::Privacy.name());
   Ok(row)
}

/// The Clone Sounds row with the submenu Equicord's shows right now: nothing
/// to clone or save on a server known to have no sounds, the progress row once
/// a clone has run, and a cancel row while one runs.
fn guild_rows(payload: &str) -> String {
   let soundless = Json::parse(payload)
      .and_then(|payload| payload.get("context")?.get("guild_id")?.unsigned())
      .is_some_and(library::soundless);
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
         cancel_job();
         return;
      },
      Some(_) => return,
   };
   guild_menu(guild, Some(child)).await;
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

/// Saves every sound of server `id`.
async fn save_guild_sounds(id: u64) {
   if SAVING.get() {
      return;
   }
   // What loads here is kept, so its changes have to arrive from now on.
   library::follow();
   if library::find(id).is_none() {
      library::list().await;
   }
   match library::load_sounds(id).await {
      Ok(items) if items.is_empty() => {
         say(&format!("{} has no soundboard sounds", source_name(id)));
      },
      Ok(items) => save_sounds(items, &source_name(id)).await,
      Err(err) => {
         write(
            Level::Warn,
            &format!("couldn't load the sounds of {id}: {err}"),
         );
         say(&format!("Couldn't save: {err}"));
      },
   }
}

/// Opens what server menu entry `child` asks for on `guild`.
async fn guild_menu(guild: u64, child: Option<u32>) {
   let init = match child {
      None | Some(CHILD_PICK) => {
         Init {
            focus: Some(guild),
            ..Init::default()
         }
      },
      Some(CHILD_ALL) => {
         Init {
            all_from: Some(guild),
            step: Step::Destination,
            ..Init::default()
         }
      },
      Some(CHILD_PROGRESS) if JOB.with_borrow(Option::is_some) => {
         Init {
            step: Step::Progress,
            ..Init::default()
         }
      },
      Some(CHILD_SAVE) => return save_guild_sounds(guild).await,
      Some(_) => return,
   };
   open_cloner(init).await;
}

struct SoundboardCloner;

#[sunbird_sdk::plugin(
   grants: [gateway, discord_write, http, files, surfaces],
   description: "Copy soundboard sounds from any server you're in, or Discord's defaults, into servers you manage, making new servers when slots run out. Right-click a server and pick Clone Sounds. Sounds can also be saved to your PC.",
   version: "1.1.6",
   min_sunbird: "2026.12.24.0100",
   author: "Cindercord",
   platform: "desktop",
)]
impl Plugin for SoundboardCloner {
   async fn init() -> Result<(), String> {
      define_settings();
      adopt_volume();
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

   async fn gateway_event(tag: u32, payload: &Payload) {
      library::changed(tag, payload);
   }

   async fn account_switched(_user: u64) {
      library::forget();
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
      window::event(tag, event).await;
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
         window::show_volume(preview_volume());
      }
   }

   async fn setting_pressed(key: String) {
      if key == OPEN_KEY {
         open_cloner(Init::default()).await;
      }
   }
}
