use std::{
   cell::RefCell,
   collections::{
      HashSet,
      VecDeque,
   },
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
   host::{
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
   types::Place,
   ui::{
      Action,
      Align,
      Button,
      ButtonStyle,
      Choice,
      Component,
      Image,
      Input,
      InputStyle,
      MenuAction,
      MenuTarget,
      Mounted,
      Node,
      Progress,
      Scroll,
      Select,
      SelectEntry,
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
const TAG_STATIC: u32 = 500;
const TAG_SOUND_BASE: u32 = 1000;

const CHILD_PICK: u32 = 0;
const CHILD_ALL: u32 = 1;
const CHILD_DEFAULTS: u32 = 2;
const CHILD_PROGRESS: u32 = 3;

const MAX_SOUND_BYTES: usize = 512 * 1024;
const NEW_GUILD_SOUND_SLOTS: u32 = 8;
const MAX_LOG_ENTRIES: usize = 200;
const SHOWN_LOG_LINES: usize = 12;
const MAX_RETRIES: u32 = 20;
const NEW_DESTINATION: &str = "new";
const DEFAULT_SERVER_NAME: &str = "Sound Vault";
const RUN_LABEL: &str = "Clone selected";

const ERR_MAX_GUILDS: i64 = 30001;
const ERR_MISSING_ACCESS: i64 = 50001;
const ERR_MISSING_PERMISSIONS: i64 = 50013;

const PERM_ADMINISTRATOR: u64 = 1 << 3;
const PERM_CREATE_GUILD_EXPRESSIONS: u64 = 1 << 43;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "uploadDelay",
      title = "Upload delay (ms)",
      description = "Wait between uploads, in milliseconds. Rate limits are handled either way; a small wait just hits them less often.",
      default = 1500.0
   )]
   upload_delay:         f64,
   #[setting(
      key = "skipDuplicates",
      title = "Skip duplicates",
      description = "Skip sounds whose name already exists in the server they're going to",
      default = true
   )]
   skip_duplicates:      bool,
   #[setting(
      key = "keepEmojis",
      title = "Copy emojis",
      description = "Copy each sound's emoji too. Custom emojis Discord won't accept are dropped and the sound is still copied.",
      default = true
   )]
   keep_emojis:          bool,
   #[setting(
      key = "overflowServers",
      title = "Make extra servers",
      description = "When the server runs out of sound slots, create new servers and keep going",
      default = false
   )]
   overflow_servers:     bool,
   #[setting(
      key = "maxOverflowServers",
      title = "Max extra servers",
      description = "Most extra servers one clone may create",
      default = 3.0
   )]
   max_overflow_servers: f64,
   #[setting(
      key = "newServerName",
      title = "New server name",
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

struct Picker {
   items:       Vec<Item>,
   selected:    Vec<bool>,
   toggles:     Vec<Node>,
   summary:     Node,
   destination: Option<String>,
   server_name: String,
   skip:        bool,
   emojis:      bool,
   overflow:    bool,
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
   static ACTIONS: RefCell<Vec<Action>> = const { RefCell::new(Vec::new()) };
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

/// The sound file as a data URI, refused over Discord's 512 KB upload limit.
async fn download(item: &Item) -> Result<String, String> {
   if job_cancelled() {
      return Err("Cancelled".to_owned());
   }
   let response = fetch(HttpRequest {
      method:  HttpMethod::Get,
      url:     sound_url(item.id),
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
   if response.body.len() > MAX_SOUND_BYTES {
      return Err(format!(
         "File is {} KB, Discord allows {} KB",
         response.body.len().div_ceil(1024),
         MAX_SOUND_BYTES / 1024
      ));
   }
   let header = response
      .headers
      .iter()
      .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
      .and_then(|(_, value)| value.split(';').next())
      .map(|value| value.trim().to_ascii_lowercase());
   let mime = match header.as_deref() {
      Some(kind @ ("audio/ogg" | "audio/mpeg")) => kind.to_owned(),
      _ if response.body.starts_with(b"OggS") => "audio/ogg".to_owned(),
      _ => "audio/mpeg".to_owned(),
   };
   Ok(format!("data:{mime};base64,{}", base64(&response.body)))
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

fn summary_text(selected: &[bool]) -> String {
   let count = selected.iter().filter(|on| **on).count();
   format!("{count} of {} selected", selected.len())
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
      let items = picker
         .items
         .iter()
         .zip(&picker.selected)
         .filter(|(_, on)| **on)
         .map(|(item, _)| item.clone())
         .collect::<Vec<_>>();
      Some((
         items,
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

async fn eligible_destinations() -> Result<Vec<SelectEntry>, String> {
   let guilds = api(Verb::Get, "/users/@me/guilds?limit=200", None, false)
      .await
      .map_err(|err| err.message)?;
   let mut entries = vec![SelectEntry {
      value: NEW_DESTINATION.to_owned(),
      label: "New server".to_owned(),
   }];
   for guild in guilds.items() {
      let Some(id) = guild.get("id").and_then(|id| id.unsigned()) else {
         continue;
      };
      let owner = guild.get("owner").and_then(|owner| owner.boolean()) == Some(true);
      let perms = guild.get("permissions").and_then(|perms| perms.unsigned()).unwrap_or(0);
      let allowed = owner
         || perms & PERM_ADMINISTRATOR != 0
         || perms & PERM_CREATE_GUILD_EXPRESSIONS == PERM_CREATE_GUILD_EXPRESSIONS;
      if allowed {
         let name = guild.get("name").and_then(|name| name.text()).unwrap_or_else(|| id.to_string());
         entries.push(SelectEntry {
            value: id.to_string(),
            label: name,
         });
      }
   }
   Ok(entries)
}

async fn open_picker(title: &str, items: Vec<Item>, preselect: bool) -> Result<(), String> {
   if items.is_empty() {
      toast("No soundboard sounds to clone here");
      return Ok(());
   }
   let entries = eligible_destinations().await?;
   let options = Options::load();
   let server_name = match options.new_server_name.trim() {
      "" => DEFAULT_SERVER_NAME.to_owned(),
      name => name.to_owned(),
   };

   let root = ui(Node::create(TAG_ROOT, &Component::Column(stack(Space::Md, Align::Stretch, false))))?;
   root.insert(&text("Sounds", TextStyle::Heading)?, None);
   let selected = vec![preselect; items.len()];
   let summary = text(&summary_text(&selected), TextStyle::Muted)?;
   root.insert(&summary, None);

   let bulk = ui(Node::create(TAG_STATIC, &Component::Row(stack(Space::Sm, Align::Center, true))))?;
   bulk.insert(&button(TAG_SELECT_ALL, "Select all")?, None);
   bulk.insert(&button(TAG_SELECT_NONE, "Select none")?, None);
   root.insert(&bulk, None);

   let grid = ui(Node::create(
      TAG_STATIC,
      &Component::Scroll(Scroll {
         max_height: Some(420),
         columns:    2,
      }),
   ))?;
   let mut toggles = Vec::with_capacity(items.len());
   for (index, item) in items.iter().enumerate() {
      let tag = TAG_SOUND_BASE + u32::try_from(index).map_err(|_| "too many sounds".to_owned())?;
      let row = ui(Node::create(TAG_STATIC, &Component::Row(stack(Space::Sm, Align::Center, false))))?;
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
      let switch = toggle(tag, &sound_label(item), preselect)?;
      row.insert(&switch, None);
      grid.insert(&row, None);
      toggles.push(switch);
   }
   root.insert(&grid, None);
   root.insert(&ui(Node::create(TAG_STATIC, &Component::Divider))?, None);

   root.insert(&text("Destination", TextStyle::Heading)?, None);
   let only_new = entries.len() == 1;
   let destination = only_new.then(|| NEW_DESTINATION.to_owned());
   let select = ui(Node::create_select(TAG_DESTINATION, &Select {
      entries,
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
   root.insert(&toggle(TAG_SKIP, "Skip duplicates", options.skip_duplicates)?, None);
   root.insert(&toggle(TAG_EMOJIS, "Copy emojis", options.keep_emojis)?, None);
   root.insert(&toggle(TAG_OVERFLOW, "Make extra servers", options.overflow_servers)?, None);
   root.insert(&ui(Node::create(TAG_STATIC, &Component::Divider))?, None);

   let job = job_section(&root)?;
   let mounted = ui(open_page(&format!("Sound Cloner · {title}"), &root))?;
   VIEW.set(Some(View {
      _mounted: mounted,
      picker: Some(Picker {
         items,
         selected,
         toggles,
         summary,
         destination,
         server_name,
         skip: options.skip_duplicates,
         emojis: options.keep_emojis,
         overflow: options.overflow_servers,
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

async fn guild_items(guild_id: u64) -> Result<(String, Vec<Item>), String> {
   let sounds = api(Verb::Get, &format!("/guilds/{guild_id}/soundboard-sounds"), None, false)
      .await
      .map_err(|err| err.message)?;
   let items = sound_list(&sounds);
   let name = match api(Verb::Get, &format!("/guilds/{guild_id}"), None, false).await {
      Ok(guild) => guild.get("name").and_then(|name| name.text()),
      Err(_) => None,
   };
   Ok((name.unwrap_or_else(|| "Server".to_owned()), items))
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
         set_toggle(node, &sound_label(item), on);
      }
      set_text(&picker.summary, &summary_text(&picker.selected), TextStyle::Muted);
   });
}

fn with_picker(update: impl FnOnce(&mut Picker)) {
   VIEW.with_borrow_mut(|view| {
      if let Some(picker) = view.as_mut().and_then(|view| view.picker.as_mut()) {
         update(picker);
      }
   });
}

struct SoundboardCloner;

#[sunbird_sdk::plugin(
   settings: Options,
   grants: [discord_write, http],
   description: "Copy soundboard sounds from any server you're in, or Discord's defaults, into servers you manage, making new servers when slots run out. Right-click a server and pick Clone Sounds.",
   version: "1.0.0",
   author: "Cindercord",
   platform: "desktop",
)]
impl Plugin for SoundboardCloner {
   async fn init() -> Result<(), String> {
      let guild_row = add_menu_action(TAG_GUILD_MENU, MenuTarget::Guild, &MenuAction {
         row:         Choice {
            label:  "Clone Sounds".to_owned(),
            icon:   None,
            danger: false,
         },
         priority:    0,
         conditional: false,
         children:    ["Pick Sounds", "Clone All Sounds", "Discord Defaults", "Clone Progress"]
            .into_iter()
            .map(|label| {
               Choice {
                  label:  label.to_owned(),
                  icon:   None,
                  danger: false,
               }
            })
            .collect(),
      })?;
      ACTIONS.set(vec![guild_row]);
      Ok(())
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
      let result = match child {
         Some(CHILD_PROGRESS) => open_progress(),
         Some(CHILD_DEFAULTS) => {
            match default_items().await {
               Ok(items) => open_picker("Discord Defaults", items, false).await,
               Err(err) => Err(err),
            }
         },
         None | Some(CHILD_PICK | CHILD_ALL) => {
            match guild_items(id).await {
               Ok((name, items)) => open_picker(&name, items, child == Some(CHILD_ALL)).await,
               Err(err) => Err(err),
            }
         },
         Some(_) => Ok(()),
      };
      if let Err(err) = result {
         write(Level::Warn, &format!("sound cloner menu failed: {err}"));
         toast(&format!("Couldn't open the sound cloner: {err}"));
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match (tag, event) {
         (TAG_ROOT, Event::Dismissed) => VIEW.set(None),
         (TAG_SELECT_ALL, Event::Press) => set_all(true),
         (TAG_SELECT_NONE, Event::Press) => set_all(false),
         (TAG_DESTINATION, Event::Input(value)) => with_picker(|picker| picker.destination = Some(value)),
         (TAG_SERVER_NAME, Event::Input(value) | Event::Submit(value)) => {
            with_picker(|picker| picker.server_name = value);
         },
         (TAG_SKIP, Event::Toggled(on)) => with_picker(|picker| picker.skip = on),
         (TAG_EMOJIS, Event::Toggled(on)) => with_picker(|picker| picker.emojis = on),
         (TAG_OVERFLOW, Event::Toggled(on)) => with_picker(|picker| picker.overflow = on),
         (TAG_RUN, Event::Toggled(true)) => start_job().await,
         (TAG_RUN, Event::Toggled(false)) => {
            cancel_job();
            refresh();
         },
         (tag, Event::Toggled(on)) if tag >= TAG_SOUND_BASE => {
            let index = (tag - TAG_SOUND_BASE) as usize;
            with_picker(|picker| {
               if let Some(selected) = picker.selected.get_mut(index) {
                  *selected = on;
                  set_text(&picker.summary, &summary_text(&picker.selected), TextStyle::Muted);
               }
            });
         },
         _ => {},
      }
   }
}
