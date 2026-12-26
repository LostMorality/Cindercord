use std::{
   cell::RefCell,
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
   entities::Message,
   host::{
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
   stores::{
      Cell as Stored,
      sql,
   },
   surfaces::{
      Listener,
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
      MessageAction,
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
      add_message_action,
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
const TAG_MESSAGE: u32 = 2;
const TAG_ROOT: u32 = 3;
const TAG_SELECT_ALL: u32 = 4;
const TAG_SELECT_NONE: u32 = 5;
const TAG_DESTINATION: u32 = 6;
const TAG_SERVER_NAME: u32 = 7;
const TAG_SKIP: u32 = 8;
const TAG_OVERFLOW: u32 = 9;
const TAG_RUN: u32 = 10;
const TAG_SURFACE_ROWS: u32 = 11;
const TAG_SURFACE_PRESSED: u32 = 12;
const TAG_STATIC: u32 = 500;
const TAG_EMOJI_BASE: u32 = 1000;

const CHILD_PICK: u32 = 0;
const CHILD_ALL: u32 = 1;
const CHILD_PROGRESS: u32 = 2;

/// The message row's child that opens the picker with nothing ticked.
const CHILD_PICK_MORE: u32 = 1;

/// The server menu row's id, and its children's, on the `menus` surface.
const GUILD_ROW: &str = "clone";
const CHILD_ID_PICK: &str = "pick";
const CHILD_ID_ALL: &str = "all";
const CHILD_ID_PROGRESS: &str = "progress";
const CHILD_ID_CANCEL: &str = "cancel";

const MAX_EMOJI_BYTES: usize = 256 * 1024;
const NEW_GUILD_EMOJI_SLOTS: u32 = 50;
const MAX_LOG_ENTRIES: usize = 200;
const SHOWN_LOG_LINES: usize = 12;
const MAX_RETRIES: u32 = 20;
const NEW_DESTINATION: &str = "new";
const DEFAULT_SERVER_NAME: &str = "Expression Vault";
const RUN_LABEL: &str = "Clone selected";

const ERR_MAX_GUILDS: i64 = 30001;
const ERR_MAX_EMOJIS: i64 = 30008;
const ERR_MAX_ANIMATED_EMOJIS: i64 = 30018;
const ERR_MISSING_ACCESS: i64 = 50001;
const ERR_MISSING_PERMISSIONS: i64 = 50013;

const PERM_ADMINISTRATOR: u64 = 1 << 3;
const PERM_CREATE_GUILD_EXPRESSIONS: u64 = 1 << 43;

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
      description = "Skip emojis whose name already exists in the destination",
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
      key = "newServerName",
      title = "New Server Name",
      description = "Default name for servers created by the cloner",
      default = "Expression Vault"
   )]
   new_server_name:         String,
}

#[derive(Clone)]
struct Item {
   id:       u64,
   name:     String,
   animated: bool,
}

struct Destination {
   id:            u64,
   name:          String,
   free_static:   u32,
   free_animated: u32,
   names:         HashSet<String>,
}

impl Destination {
   const fn free(&self, animated: bool) -> u32 {
      if animated {
         self.free_animated
      } else {
         self.free_static
      }
   }

   const fn take_slot(&mut self, animated: bool) {
      if animated {
         self.free_animated = self.free_animated.saturating_sub(1);
      } else {
         self.free_static = self.free_static.saturating_sub(1);
      }
   }

   const fn close_slots(&mut self, animated: bool) {
      if animated {
         self.free_animated = 0;
      } else {
         self.free_static = 0;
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
   overflow:    bool,
   skip_toggle: Node,
   overflow_toggle: Node,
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
   overflow:     bool,
   max_overflow: u32,
   delay_ms:     u32,
}

thread_local! {
   static VIEW: RefCell<Option<View>> = const { RefCell::new(None) };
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

fn job_cancelled() -> bool {
   JOB.with_borrow(|job| job.as_ref().is_some_and(|job| job.cancel))
}

/// Waits `ms`, waking early when `cancellable` and the job is cancelled. False
/// when cancelled.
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

/// One Discord API call, retried through rate limits. A 2xx body comes back
/// parsed.
async fn api(
   verb: Verb,
   path: &str,
   body: Option<&str>,
   cancellable: bool,
) -> Result<Json, ApiError> {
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

fn emoji_url(item: &Item, size: u32) -> String {
   let ext = if item.animated { "gif" } else { "png" };
   format!(
      "https://cdn.discordapp.com/emojis/{}.{ext}?size={size}&quality=lossless",
      item.id
   )
}

/// The emoji as a data URI, at the largest CDN size under Discord's upload
/// limit.
async fn download(item: &Item) -> Result<String, String> {
   let mime = if item.animated {
      "image/gif"
   } else {
      "image/png"
   };
   let mut size = 4096;
   while size >= 16 {
      if job_cancelled() {
         return Err("Cancelled".to_owned());
      }
      let response = fetch(HttpRequest {
         method:  HttpMethod::Get,
         url:     emoji_url(item, size),
         headers: vec![],
         body:    None,
      })
      .await;
      match response {
         Ok(response) if response.status == 200 => {
            if response.body.len() <= MAX_EMOJI_BYTES {
               return Ok(format!("data:{mime};base64,{}", base64(&response.body)));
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
      MAX_EMOJI_BYTES / 1024
   ))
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

fn emoji_item(value: &Json) -> Option<Item> {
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
   Some(Item { id, name, animated })
}

/// Custom emojis written in message text, `<:name:id>` and `<a:name:id>`, once
/// each.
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
         items.push(Item {
            id,
            name: name.to_owned(),
            animated,
         });
      }
      rest = &rest[end + 1..];
   }
   items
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

fn summary_text(items: &[Item], selected: &[bool]) -> String {
   let (mut still, mut animated) = (0, 0);
   for (item, &on) in items.iter().zip(selected) {
      if on {
         if item.animated {
            animated += 1;
         } else {
            still += 1;
         }
      }
   }
   format!(
      "{} selected: {still} static, {animated} animated",
      still + animated
   )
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
            format!(
               "Rate limited, waiting {}s",
               until.saturating_sub(now()).div_ceil(1000)
            )
         } else if let Some(current) = &job.current {
            format!("Cloning :{current}:")
         } else {
            "Working".to_owned()
         }
      },
      Status::Done => "Finished".to_owned(),
      Status::Cancelled => "Cancelled".to_owned(),
      Status::Failed(reason) => format!("Stopped: {reason}"),
   };
   format!(
      "{state} · {}/{} processed · {counts}",
      job.processed, job.total
   )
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
            let value = if job.total == 0 {
               1.0
            } else {
               job.processed as f32 / job.total as f32
            };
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

fn slots_for(guild: &Json) -> u32 {
   let tier = guild
      .get("premium_tier")
      .and_then(|tier| tier.integer())
      .unwrap_or(0);
   let by_tier = match tier {
      1 => 100,
      2 => 150,
      3 => 250,
      _ => 50,
   };
   let more_emoji = guild.get("features").is_some_and(|features| {
      features
         .items()
         .iter()
         .any(|feature| feature.text().as_deref() == Some("MORE_EMOJI"))
   });
   by_tier.max(if more_emoji { 200 } else { 50 })
}

async fn existing_destination(guild_id: u64) -> Result<Destination, ApiError> {
   let guild = api(Verb::Get, &format!("/guilds/{guild_id}"), None, true).await?;
   let max = slots_for(&guild);
   let emojis = match guild.get("emojis") {
      Some(list) if list.kind() == Kind::Array => list,
      _ => api(Verb::Get, &format!("/guilds/{guild_id}/emojis"), None, true).await?,
   };
   let (mut still, mut animated) = (0u32, 0u32);
   let mut names = HashSet::new();
   for emoji in emojis.items() {
      if let Some(name) = emoji.get("name").and_then(|name| name.text()) {
         names.insert(name.to_lowercase());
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
   Ok(Destination {
      id: guild_id,
      name: guild
         .get("name")
         .and_then(|name| name.text())
         .unwrap_or_else(|| guild_id.to_string()),
      free_static: max.saturating_sub(still),
      free_animated: max.saturating_sub(animated),
      names,
   })
}

async fn create_destination(name: &str) -> Result<Destination, ApiError> {
   let clean = match sanitize_server_name(name) {
      empty if empty.is_empty() => DEFAULT_SERVER_NAME.to_owned(),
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
   let created = guild
      .get("name")
      .and_then(|name| name.text())
      .unwrap_or(clean);
   log(Outcome::Info, &format!("Created server \"{created}\""));
   Ok(Destination {
      id,
      name: created,
      free_static: NEW_GUILD_EMOJI_SLOTS,
      free_animated: NEW_GUILD_EMOJI_SLOTS,
      names: HashSet::new(),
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
   created:      u32,
}

impl Runner {
   async fn destination_for(&mut self, animated: bool) -> Result<Option<usize>, ApiError> {
      if let Some(index) = self
         .destinations
         .iter()
         .position(|dest| dest.free(animated) > 0)
      {
         return Ok(Some(index));
      }
      if !self.plan.overflow || self.created >= self.plan.max_overflow {
         return Ok(None);
      }
      self.created += 1;
      let first_was_created = self.plan.destination == NEW_DESTINATION;
      let index = self.created + u32::from(first_was_created);
      let dest = create_destination(&overflow_name(&self.plan.server_name, index)).await?;
      self.destinations.push(dest);
      Ok(Some(self.destinations.len() - 1))
   }

   /// `Err` only for errors that end the whole job.
   async fn clone_one(&mut self, item: &Item) -> Result<(), ApiError> {
      let name = sanitize_emoji_name(&item.name);
      let lower = name.to_lowercase();
      if self.plan.skip
         && let Some(dest) = self
            .destinations
            .iter()
            .find(|dest| dest.names.contains(&lower))
      {
         log(
            Outcome::Skipped,
            &format!("\"{name}\" already exists in {}", dest.name),
         );
         return Ok(());
      }

      let image = match download(item).await {
         Ok(image) => image,
         Err(_) if job_cancelled() => return Err(ApiError::cancelled()),
         Err(err) => {
            log(Outcome::Failed, &format!(":{name}: {err}"));
            return Ok(());
         },
      };
      let body = format!(
         "{{\"name\":{},\"image\":{},\"roles\":[]}}",
         json_string(&name),
         json_string(&image)
      );

      loop {
         let Some(index) = self.destination_for(item.animated).await? else {
            let kind = if item.animated { "animated" } else { "static" };
            log(
               Outcome::Skipped,
               &format!(":{name}: no free {kind} slots left"),
            );
            return Ok(());
         };
         let dest_id = self.destinations[index].id;
         match api(
            Verb::Post,
            &format!("/guilds/{dest_id}/emojis"),
            Some(&body),
            true,
         )
         .await
         {
            Ok(_) => {
               let dest = &mut self.destinations[index];
               dest.take_slot(item.animated);
               dest.names.insert(lower);
               log(
                  Outcome::Success,
                  &format!(":{name}: cloned to {}", dest.name),
               );
               return Ok(());
            },
            Err(err) if job_cancelled() => return Err(err),
            Err(err) if err.captcha || err.code == Some(ERR_MAX_GUILDS) => return Err(err),
            Err(err) => {
               let dest = &mut self.destinations[index];
               match err.code {
                  Some(ERR_MAX_EMOJIS | ERR_MAX_ANIMATED_EMOJIS) => {
                     dest.close_slots(item.animated);
                     let kind = if item.animated { "animated" } else { "static" };
                     let line = format!("{} is out of {kind} slots", dest.name);
                     log(Outcome::Info, &line);
                  },
                  Some(ERR_MISSING_ACCESS | ERR_MISSING_PERMISSIONS) => {
                     dest.free_static = 0;
                     dest.free_animated = 0;
                     let line = format!("Missing permission to add emojis in {}", dest.name);
                     log(Outcome::Info, &line);
                  },
                  _ => {
                     write(
                        Level::Warn,
                        &format!("emoji upload failed: {:?} {}", err.status, err.message),
                     );
                     log(Outcome::Failed, &format!(":{name}: {}", err.message));
                     return Ok(());
                  },
               }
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
      Status::Failed(reason) => toast(&format!("Expression clone stopped: {reason}")),
      Status::Cancelled => toast(&format!("Expression clone cancelled: {summary}")),
      Status::Done | Status::Running => toast(&format!("Expression clone finished: {summary}")),
   }
}

fn job_running() -> bool {
   JOB.with_borrow(|job| job.as_ref().is_some_and(Job::running))
}

async fn start_job() {
   if job_running() {
      toast("A clone is already running");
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
         picker.overflow,
      ))
   });
   let Some((items, destination, server_name, skip, overflow)) = plan else {
      toast("Open the emoji picker to start a clone");
      refresh();
      return;
   };
   if items.is_empty() {
      toast("Select at least one emoji");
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
         overflow,
         max_overflow: options.max_overflow_servers.max(0.0).floor().min(100.0) as u32,
         delay_ms: options.upload_delay.max(0.0).floor().min(600_000.0) as u32,
      },
      destinations: Vec::new(),
      created:      0,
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
      let perms = guild
         .get("permissions")
         .and_then(|perms| perms.unsigned())
         .unwrap_or(0);
      let allowed = owner
         || perms & PERM_ADMINISTRATOR != 0
         || perms & PERM_CREATE_GUILD_EXPRESSIONS == PERM_CREATE_GUILD_EXPRESSIONS;
      if allowed {
         let name = guild
            .get("name")
            .and_then(|name| name.text())
            .unwrap_or_else(|| id.to_string());
         entries.push(SelectEntry {
            value: id.to_string(),
            label: name,
         });
      }
   }
   Ok(entries)
}

fn open_picker(
   title: &str,
   items: Vec<Item>,
   entries: Vec<SelectEntry>,
   preselect: bool,
) -> Result<(), String> {
   if items.is_empty() {
      toast("No custom emojis to clone here");
      return Ok(());
   }
   let options = Options::load();
   let server_name = match options.new_server_name.trim() {
      "" => DEFAULT_SERVER_NAME.to_owned(),
      name => name.to_owned(),
   };

   let root = ui(Node::create(
      TAG_ROOT,
      &Component::Column(stack(Space::Md, Align::Stretch, false)),
   ))?;
   root.insert(&text("Emojis", TextStyle::Heading)?, None);
   let selected = vec![preselect; items.len()];
   let summary = text(&summary_text(&items, &selected), TextStyle::Muted)?;
   root.insert(&summary, None);

   let bulk = ui(Node::create(
      TAG_STATIC,
      &Component::Row(stack(Space::Sm, Align::Center, true)),
   ))?;
   bulk.insert(&button(TAG_SELECT_ALL, "Select all")?, None);
   bulk.insert(&button(TAG_SELECT_NONE, "Select none")?, None);
   root.insert(&bulk, None);

   let grid = ui(Node::create(
      TAG_STATIC,
      &Component::Scroll(Scroll {
         max_height: Some(420),
         columns:    3,
      }),
   ))?;
   let mut toggles = Vec::with_capacity(items.len());
   for (index, item) in items.iter().enumerate() {
      let tag = TAG_EMOJI_BASE + u32::try_from(index).map_err(|_| "too many emojis".to_owned())?;
      let row = cell(290)?;
      if let Ok(image) = Node::create(
         TAG_STATIC,
         &Component::Image(Image {
            url:    emoji_url(item, 48),
            width:  24,
            height: 24,
         }),
      ) {
         row.insert(&image, None);
      }
      let switch = tick(tag, &format!(":{}:", item.name), preselect)?;
      let slot = cell(250)?;
      slot.insert(&switch, None);
      row.insert(&slot, None);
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
         &text(
            "You can't add emojis to any of your servers, so a new one is made",
            TextStyle::Muted,
         )?,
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
   let skip_toggle = toggle(TAG_SKIP, SKIP_LABEL, options.skip_duplicates)?;
   root.insert(&skip_toggle, None);
   let overflow_toggle = toggle(
      TAG_OVERFLOW,
      OVERFLOW_LABEL,
      options.create_overflow_servers,
   )?;
   root.insert(&overflow_toggle, None);
   root.insert(&ui(Node::create(TAG_STATIC, &Component::Divider))?, None);

   let job = job_section(&root)?;
   let mounted = ui(open_page(&format!("Bulk Clone · {title}"), &root))?;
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
         overflow: options.create_overflow_servers,
         skip_toggle,
         overflow_toggle,
      }),
      job,
   }));
   refresh();
   Ok(())
}

/// The server menu's row with the original's children: the progress entry
/// only once a clone has run, the cancel entry only while one runs.
fn guild_rows() -> String {
   let running = job_running();
   let ran = JOB.with_borrow(Option::is_some);
   let mut children = vec![
      format!(r#"{{"id":"{CHILD_ID_PICK}","label":"Pick Emojis…"}}"#),
      format!(r#"{{"id":"{CHILD_ID_ALL}","label":"Clone All Emojis…"}}"#),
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

/// Opens what a server menu entry asks for.
async fn guild_pressed(guild: u64, child: Option<&str>) -> Result<(), String> {
   match child {
      Some(CHILD_ID_PROGRESS) => open_progress(),
      Some(CHILD_ID_CANCEL) => {
         cancel_job();
         refresh();
         toast("Cancelling the clone");
         Ok(())
      },
      None | Some(CHILD_ID_PICK | CHILD_ID_ALL) => {
         let (found, entries) = both(guild_items(guild), eligible_destinations()).await;
         let (name, items) = found?;
         open_picker(&name, items, entries?, child == Some(CHILD_ID_ALL))
      },
      Some(_) => Ok(()),
   }
}

fn open_progress() -> Result<(), String> {
   if JOB.with_borrow(Option::is_none) {
      toast("No clone has run yet");
      return Ok(());
   }
   let root = ui(Node::create(
      TAG_ROOT,
      &Component::Column(stack(Space::Md, Align::Stretch, false)),
   ))?;
   let job = job_section(&root)?;
   let mounted = ui(open_page("Bulk Clone · Progress", &root))?;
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
   let saved = saved_guild(guild_id).await;
   let kept = saved
      .as_ref()
      .and_then(|guild| guild.get("emojis"))
      .filter(|emojis| !emojis.items().is_empty());
   let emojis = match kept {
      Some(emojis) => emojis,
      None => {
         api(
            Verb::Get,
            &format!("/guilds/{guild_id}/emojis"),
            None,
            false,
         )
         .await
         .map_err(|err| err.message)?
      },
   };
   let items = emojis
      .items()
      .iter()
      .filter_map(emoji_item)
      .collect::<Vec<_>>();
   Ok((guild_name(guild_id, saved.as_ref()).await, items))
}

fn set_all(on: bool) {
   VIEW.with_borrow_mut(|view| {
      let Some(picker) = view.as_mut().and_then(|view| view.picker.as_mut()) else {
         return;
      };
      for ((item, selected), node) in picker
         .items
         .iter()
         .zip(&mut picker.selected)
         .zip(&picker.toggles)
      {
         *selected = on;
         set_tick(node, &format!(":{}:", item.name), on);
      }
      set_text(
         &picker.summary,
         &summary_text(&picker.items, &picker.selected),
         TextStyle::Muted,
      );
   });
}

const SKIP_LABEL: &str = "Skip duplicates";
const OVERFLOW_LABEL: &str = "Overflow servers";

/// Moves an open picker's switch to a setting changed on the settings page.
fn follow_setting(key: OptionsKey, options: &Options) {
   with_picker(|picker| match key {
      OptionsKey::SkipDuplicates => {
         picker.skip = options.skip_duplicates;
         set_toggle(&picker.skip_toggle, SKIP_LABEL, picker.skip);
      },
      OptionsKey::CreateOverflowServers => {
         picker.overflow = options.create_overflow_servers;
         set_toggle(&picker.overflow_toggle, OVERFLOW_LABEL, picker.overflow);
      },
      _ => {},
   });
   refresh();
}

fn with_picker(update: impl FnOnce(&mut Picker)) {
   VIEW.with_borrow_mut(|view| {
      if let Some(picker) = view.as_mut().and_then(|view| view.picker.as_mut()) {
         update(picker);
      }
   });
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
      children:    ["Pick Emojis…", "Clone All Emojis…", "View Clone Progress"]
         .map(choice)
         .into(),
   })?;
   let _ = guild_row.place(MenuSide::With, MenuRow::Privacy.name());
   Ok(guild_row)
}

struct BulkExpressionCloner;

#[sunbird_sdk::plugin(
   settings: Options,
   grants: [gateway, discord_write, http, surfaces],
   description: "Clone emojis in bulk from any server or message into servers you manage, making new servers when slots run out",
   version: "0.2.4",
   min_sunbird: "2026.12.24.0100",
   author: "Cindercord",
   platform: "desktop",
)]
impl Plugin for BulkExpressionCloner {
   async fn init() -> Result<(), String> {
      let mut actions = Vec::new();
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
            LISTENERS.set(listeners);
         },
         Err(err) => {
            write(
               Level::Info,
               &format!("server menu surface: {err}; using the fixed row"),
            );
            actions.push(fixed_guild_row()?);
         },
      }
      let message_row = add_message_action(TAG_MESSAGE, &MessageAction {
         row:         choice("Bulk Clone"),
         priority:    0,
         conditional: true,
         children:    ["Clone Emoji…", "Pick more expressions…"].map(choice).into(),
      })?;
      let _ = message_row.place(MenuSide::With, MenuRow::CopyLink.name());
      actions.push(message_row);
      ACTIONS.set(actions);
      Ok(())
   }

   fn surface_filter(_tag: u32, _area: String, _kind: String, _payload: String) -> Option<String> {
      Some(guild_rows())
   }

   async fn surface_event(_tag: u32, _area: String, _kind: String, payload: String) {
      let Some(pressed) = Json::parse(&payload) else {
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
      let child = pressed.get("child").and_then(|child| child.text());
      if let Err(err) = guild_pressed(guild, child.as_deref()).await {
         write(Level::Warn, &format!("clone menu failed: {err}"));
         toast(&format!("Couldn't open the cloner: {err}"));
      }
   }

   async fn setting_changed(key: OptionsKey, settings: Options) {
      follow_setting(key, &settings);
   }

   async fn account_switched(_user: u64) {
      if job_running() {
         cancel_job();
         toast("Account switched, stopping the clone");
      }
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
         .map(|content| emojis_in(&content))
         .unwrap_or_default();
      let opened = match eligible_destinations().await {
         Ok(entries) => open_picker("Message", items, entries, child != Some(CHILD_PICK_MORE)),
         Err(err) => Err(err),
      };
      if let Err(err) = opened {
         write(Level::Warn, &format!("open picker failed: {err}"));
         toast(&format!("Couldn't open the cloner: {err}"));
      }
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
      match (tag, event) {
         (TAG_ROOT, Event::Dismissed) => VIEW.set(None),
         (TAG_SELECT_ALL, Event::Press) => set_all(true),
         (TAG_SELECT_NONE, Event::Press) => set_all(false),
         (TAG_DESTINATION, Event::Input(value)) => {
            with_picker(|picker| picker.destination = Some(value))
         },
         (TAG_SERVER_NAME, Event::Input(value) | Event::Submit(value)) => {
            with_picker(|picker| picker.server_name = value);
         },
         (TAG_SKIP, Event::Toggled(on)) => with_picker(|picker| picker.skip = on),
         (TAG_OVERFLOW, Event::Toggled(on)) => with_picker(|picker| picker.overflow = on),
         (TAG_RUN, Event::Toggled(true)) => start_job().await,
         (TAG_RUN, Event::Toggled(false)) => {
            cancel_job();
            refresh();
         },
         (tag, Event::Toggled(on)) if tag >= TAG_EMOJI_BASE => {
            let index = (tag - TAG_EMOJI_BASE) as usize;
            with_picker(|picker| {
               if let Some(selected) = picker.selected.get_mut(index) {
                  *selected = on;
                  set_text(
                     &picker.summary,
                     &summary_text(&picker.items, &picker.selected),
                     TextStyle::Muted,
                  );
               }
            });
         },
         _ => {},
      }
   }
}
