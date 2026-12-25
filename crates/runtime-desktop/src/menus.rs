//! The `menus` surface (B5): rows plugins add to Discord's context menus by
//! target name, past the four the WIT `menu-target` list has. See
//! `work/w2-contract.md` for its operations and events.
//!
//! The native side lives in [`crate::context_menu`]: its builder detours say
//! which targets a menu is on and hand the rows this module collects to the
//! same item constructors plugin actions use. A menu on an image in a message
//! is on `message` and `image` at once, so a plugin listening on either adds
//! its rows.
//!
//! GPUI rebuilds an open menu every frame, so a listener's answer is kept for
//! [`FRESH`] per thing the menu is on. Presses go to a worker thread, as the
//! JS engine may be waiting on the UI thread that runs the click.

use std::{
   collections::{
      HashMap,
      HashSet,
      VecDeque,
   },
   sync::{
      Arc,
      LazyLock,
      Mutex,
      OnceLock,
      PoisonError,
      mpsc,
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_runtime::{
   Surface,
   SurfaceCall,
   SurfaceError,
   SurfaceListener,
   SurfaceOwner,
};
use serde::Deserialize;

use crate::surfaces::unhooked;

/// Every target name a plugin can listen on, hooked in this build or not.
pub const TARGETS: [&str; 17] = [
   "message",
   "image",
   "link",
   "user",
   "guild-user",
   "dm-user",
   "gdm-user",
   "thread-user",
   "voice-user",
   "channel",
   "thread",
   "dm",
   "gdm",
   "category",
   "guild",
   "guild-header",
   "search-result",
];

/// Equicord menus Discord's native client builds without a hook this build
/// has found, refused as not found rather than as invalid.
const UNHOOKED: [&str; 4] = [
   "textarea",
   "expression-picker",
   "settings-cog",
   "attachment",
];

/// How long a listener's rows stand for one thing a menu is on.
const FRESH: Duration = Duration::from_millis(500);
/// Cached answers kept at most.
const CACHED_MAX: usize = 256;
/// Rows and submenu rows one listener adds to one menu at most.
const ROWS_MAX: usize = 32;
/// Characters a row's label keeps.
const LABEL_MAX: usize = 100;
/// Pending presses kept, oldest dropped first.
const PRESSES_MAX: usize = 512;
/// The longest native row id [`Row::after`] names; Discord's ids are short
/// and inline.
const AFTER_MAX: usize = 32;
/// Ids [`Row::group`] keeps.
const GROUP_MAX: usize = 8;
/// Press tokens start here, past the ones [`crate::context_menu`] hands out.
const TOKEN_BASE: u64 = 1 << 60;

/// One row a listener answers.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Row {
   pub id:       String,
   pub label:    String,
   #[serde(default)]
   pub danger:   bool,
   /// Draws a checkbox, ticked or not. Without it the row has none.
   #[serde(default)]
   pub checked:  Option<bool>,
   /// A Mana icon name (`ReactionPlus`) or mobile drawable
   /// (`ic_mana_reaction_plus`). Without one the row draws no icon.
   #[serde(default)]
   pub icon:     Option<String>,
   #[serde(default)]
   pub children: Vec<Child>,
   /// The id Discord gives one of its own rows (`copy-text`), to place this
   /// row right after it rather than with the plugin rows at the end. A menu
   /// without that row gets it at the end.
   #[serde(default)]
   pub after:    Option<String>,
   /// Ids Discord gives its own rows, to place this row last in the group
   /// between separators that holds the first one the menu has. `after` wins.
   /// Both also take the names `action.place` does.
   #[serde(default)]
   pub group:    Vec<String>,
   /// Without one of `group`, gives the row a group of its own above the
   /// menu's last one, which the plugin's other such rows share.
   #[serde(default)]
   pub alone:    bool,
   /// Draws a separator above the row where it goes at the menu's end, for
   /// want of a place among Discord's own.
   #[serde(default)]
   pub apart:    bool,
   /// Rows with a lower one go first, then the ones of older listeners.
   #[serde(default)]
   pub order:    i32,
}

/// A row in a [`Row`]'s submenu.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Child {
   pub id:      String,
   pub label:   String,
   #[serde(default)]
   pub danger:  bool,
   /// [`Row::checked`].
   #[serde(default)]
   pub checked: Option<bool>,
   /// As [`Row::icon`], but a child without one shows none, like
   /// Discord's own submenu rows.
   #[serde(default)]
   pub icon:    Option<String>,
}

/// A menu being built: the targets it is on, most specific last, and the
/// context listeners get.
#[derive(Clone, Debug)]
pub struct Opened {
   pub targets: Vec<&'static str>,
   /// The id of the thing the menu is on, which keys the cached answers.
   pub key:     u64,
   /// JSON object.
   pub context: String,
}

/// A row ready to draw, with the token its press carries and its children.
#[derive(Clone, Debug)]
pub struct Shown {
   pub token:    u64,
   pub label:    String,
   pub danger:   bool,
   pub checked:  Option<bool>,
   pub icon:     Option<String>,
   pub children: Vec<ShownChild>,
   /// [`Row::after`].
   pub after:    Option<String>,
   /// [`Row::group`].
   pub group:    Vec<String>,
   /// [`Row::alone`].
   pub alone:    bool,
   /// [`Row::apart`].
   pub apart:    bool,
   /// The plugin whose row it is.
   pub plugin:   String,
   order:        i32,
}

/// A [`Shown`] row's submenu row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShownChild {
   pub token:   u64,
   pub label:   String,
   pub danger:  bool,
   pub checked: Option<bool>,
   pub icon:    Option<String>,
}

/// What a press token stands for.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Press {
   plugin:  String,
   target:  &'static str,
   key:     u64,
   id:      String,
   child:   Option<String>,
   context: Arc<str>,
}

/// Which hooks this build installed, set by [`crate::context_menu`].
#[derive(Clone, Copy, Debug, Default)]
#[expect(clippy::struct_excessive_bools, reason = "one flag per independently installed hook")]
pub struct Hooked {
   pub message:       bool,
   /// The message input's link and media fields.
   pub extras:        bool,
   pub user:          bool,
   /// The user menu's location field.
   pub user_location: bool,
   pub channel:       bool,
   pub guild:         bool,
   /// The menu under a server's name.
   pub guild_header:  bool,
   /// The menu a message search result opens.
   pub search_result: bool,
}

static HOOKED: OnceLock<Hooked> = OnceLock::new();

/// Records what [`crate::context_menu`] hooked, once at start.
pub fn set_hooked(hooked: Hooked) {
   let _ = HOOKED.set(hooked);
}

fn hooked() -> Hooked {
   HOOKED.get().copied().unwrap_or_default()
}

/// Whether this build draws rows for `target`.
#[must_use]
pub fn supported(target: &str) -> bool {
   let hooked = hooked();
   match target {
      "message" => hooked.message,
      "image" | "link" => hooked.message && hooked.extras,
      "user" => hooked.user,
      "guild-user" | "dm-user" | "gdm-user" | "thread-user" | "voice-user" => {
         hooked.user && hooked.user_location
      },
      "channel" | "thread" | "dm" | "gdm" | "category" => hooked.channel,
      "guild" => hooked.guild,
      "guild-header" => hooked.guild_header,
      "search-result" => hooked.search_result,
      _ => false,
   }
}

/// The target names [`TARGETS`] has for `name`, as a `'static` str.
fn known(name: &str) -> Option<&'static str> {
   TARGETS.iter().copied().find(|target| *target == name)
}

#[derive(Deserialize)]
struct Options {
   target: String,
}

/// The target a listener's options name.
fn target_of(options: &str) -> Result<&'static str, SurfaceError> {
   let options: Options = serde_json::from_str(options).map_err(|_| SurfaceError::Invalid)?;
   if let Some(target) = known(&options.target) {
      return Ok(target);
   }
   if UNHOOKED.contains(&options.target.as_str()) {
      return Err(unhooked(Surface::Menus, &options.target));
   }
   Err(SurfaceError::Invalid)
}

/// Runs `call`, answering JSON.
pub fn call(call: &SurfaceCall<'_>) -> Result<String, SurfaceError> {
   match call.op {
      "targets" => {
         let targets: Vec<&str> = TARGETS
            .iter()
            .copied()
            .filter(|target| supported(target))
            .collect();
         serde_json::to_string(&targets).map_err(|_| SurfaceError::Failed)
      },
      crate::server_button::KIND => crate::server_button::set(call.plugin, call.args),
      crate::server_button::MENU => crate::server_button::menu(call.plugin, call.args),
      crate::tab_bar::KIND => crate::tab_bar::set(call.plugin, call.args),
      crate::tab_bar::MENU => crate::tab_bar::menu(call.plugin, call.args),
      op => Err(unhooked(Surface::Menus, op)),
   }
}

/// Starts `listener`'s events, refusing kinds and targets this build does not
/// hook.
pub fn listened(listener: &SurfaceListener) -> Result<(), SurfaceError> {
   match listener.kind.as_str() {
      "rows" | "pressed" => {},
      crate::server_button::KIND | crate::tab_bar::KIND => return Ok(()),
      #[cfg(windows)]
      crate::link_open::KIND => return Ok(()),
      kind => return Err(unhooked(Surface::Menus, kind)),
   }
   let target = target_of(&listener.options)?;
   if !supported(target) {
      return Err(unhooked(Surface::Menus, target));
   }
   if listener.kind == "rows" {
      answers().forget_listener(listener.id);
   }
   Ok(())
}

/// Stops what [`listened`] started.
pub fn unlistened(listener: &SurfaceListener) {
   if listener.kind == crate::server_button::KIND
      && !crate::server_button::heard(&listener.plugin)
   {
      crate::server_button::forget(&listener.plugin);
   }
   if listener.kind == crate::tab_bar::KIND && !crate::tab_bar::heard(&listener.plugin) {
      crate::tab_bar::forget(&listener.plugin);
   }
   if listener.kind == "rows" {
      answers().forget_listener(listener.id);
   }
}

/// Whether any plugin adds rows to menus, cheap enough for every frame.
#[must_use]
pub fn wanted() -> bool {
   crate::surfaces::any(Surface::Menus, "rows")
}

/// Whether a `rows` listener is on `target`.
#[must_use]
pub fn wanted_on(target: &str) -> bool {
   crate::surfaces::of(Surface::Menus, "rows")
      .iter()
      .any(|listener| target_of(&listener.options).is_ok_and(|on| on == target))
}

/// Answers kept per `(listener, target, key)`, with an epoch so an answer
/// that raced with a press cannot write stale rows back.
struct Answers {
   epoch: u64,
   map:   HashMap<(u64, &'static str, u64), (Vec<Row>, Instant)>,
}

impl Answers {
   fn fresh(&self, key: &(u64, &'static str, u64), now: Instant) -> Option<&Vec<Row>> {
      self
         .map
         .get(key)
         .filter(|(_, at)| now.duration_since(*at) < FRESH)
         .map(|(rows, _)| rows)
   }

   fn insert(&mut self, epoch: u64, key: (u64, &'static str, u64), rows: Vec<Row>, now: Instant) {
      if self.epoch != epoch {
         return;
      }
      if self.map.len() >= CACHED_MAX {
         self
            .map
            .retain(|_, (_, at)| now.duration_since(*at) < FRESH);
         if self.map.len() >= CACHED_MAX
            && let Some(oldest) = self
               .map
               .iter()
               .min_by_key(|(_, (_, at))| *at)
               .map(|(key, _)| *key)
         {
            self.map.remove(&oldest);
         }
      }
      self.map.insert(key, (rows, now));
   }

   fn forget_listener(&mut self, listener: u64) {
      self.epoch = self.epoch.wrapping_add(1);
      self.map.retain(|key, _| key.0 != listener);
   }

   fn forget_key(&mut self, key: u64) {
      self.epoch = self.epoch.wrapping_add(1);
      self.map.retain(|cached, _| cached.2 != key);
   }
}

static ANSWERS: LazyLock<Mutex<Answers>> = LazyLock::new(|| {
   Mutex::new(Answers {
      epoch: 0,
      map:   HashMap::new(),
   })
});

fn answers() -> std::sync::MutexGuard<'static, Answers> {
   ANSWERS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Press tokens and what they stand for, oldest dropped past
/// [`PRESSES_MAX`].
struct Presses {
   next:  u64,
   order: VecDeque<u64>,
   map:   HashMap<u64, Press>,
}

impl Presses {
   /// The token `press` already has, else a new one. Discord rebuilds an open
   /// menu over and over, and a row keeps its element id, and with it its
   /// hover and keyboard focus, only while its token stays the same.
   fn insert(&mut self, press: Press) -> u64 {
      if let Some(token) = self
         .order
         .iter()
         .rev()
         .copied()
         .find(|token| self.map.get(token) == Some(&press))
      {
         self.order.retain(|kept| *kept != token);
         self.order.push_back(token);
         return token;
      }
      let token = TOKEN_BASE + self.next;
      self.next = (self.next + 1) % TOKEN_BASE;
      if self.order.len() >= PRESSES_MAX
         && let Some(oldest) = self.order.pop_front()
      {
         self.map.remove(&oldest);
      }
      self.order.push_back(token);
      self.map.insert(token, press);
      token
   }
}

static PRESSES: LazyLock<Mutex<Presses>> = LazyLock::new(|| {
   Mutex::new(Presses {
      next:  0,
      order: VecDeque::new(),
      map:   HashMap::new(),
   })
});

/// The rows a listener answered, cut to what a menu draws. Rows without an
/// id or label are dropped, as are repeated ids.
fn parse_rows(json: &str) -> Option<Vec<Row>> {
   let rows: Vec<Row> = serde_json::from_str(json).ok()?;
   let mut seen = HashSet::new();
   let mut kept = Vec::new();
   let mut budget = ROWS_MAX;
   for mut row in rows {
      if budget == 0 {
         break;
      }
      if row.id.is_empty() || row.label.trim().is_empty() || !seen.insert(row.id.clone()) {
         continue;
      }
      row.label = clip(&row.label);
      row.icon = icon_name(row.icon.take());
      row.after = row
         .after
         .take()
         .filter(|id| !id.is_empty() && id.len() <= AFTER_MAX);
      row.group
         .retain(|id| !id.is_empty() && id.len() <= AFTER_MAX);
      row.group.truncate(GROUP_MAX);
      budget -= 1;
      let mut child_ids = HashSet::new();
      row.children.retain(|child| {
         !child.id.is_empty() && !child.label.trim().is_empty() && child_ids.insert(child.id.clone())
      });
      row.children.truncate(budget);
      budget -= row.children.len();
      for child in &mut row.children {
         child.label = clip(&child.label);
         child.icon = icon_name(child.icon.take());
      }
      kept.push(row);
   }
   Some(kept)
}

/// `icon` trimmed, or `None` when blank.
fn icon_name(icon: Option<String>) -> Option<String> {
   let icon = icon?;
   let icon = icon.trim();
   (!icon.is_empty()).then(|| icon.to_owned())
}

fn clip(label: &str) -> String {
   let label = label.trim();
   match label.char_indices().nth(LABEL_MAX) {
      Some((at, _)) => format!("{}…", &label[..at]),
      None => label.to_owned(),
   }
}

/// The JSON a `rows` listener on `target` gets for `opened`.
fn rows_payload(target: &str, context: &str) -> String {
   format!(
      r#"{{"target":{},"context":{context}}}"#,
      serde_json::Value::from(target)
   )
}

/// The JSON a `pressed` listener gets.
fn pressed_payload(press: &Press) -> String {
   let mut payload = serde_json::Map::new();
   payload.insert("target".to_owned(), press.target.into());
   payload.insert("id".to_owned(), press.id.clone().into());
   if let Some(child) = &press.child {
      payload.insert("child".to_owned(), child.clone().into());
   }
   payload.insert(
      "context".to_owned(),
      serde_json::from_str(&press.context).unwrap_or(serde_json::Value::Null),
   );
   serde_json::Value::Object(payload).to_string()
}

/// What `listener` answers to `payload`, `None` when it keeps the default or
/// could not be asked. The JS engine is only tried, never waited on, as the
/// menu builds on Discord's UI thread.
#[expect(clippy::option_option, reason = "outer None: the JS engine was busy; inner None: the listener kept the default")]
fn ask(listener: &SurfaceListener, payload: &str) -> Option<Option<String>> {
   match listener.owner {
      SurfaceOwner::Wasm => Some(phoenix_runtime::wasm_surface_filter(listener.id, payload)),
      SurfaceOwner::Js => {
         let engine = phoenix_runtime::try_engine()?;
         Some(crate::js::surfaces::filter(&engine, listener.id, payload))
      },
   }
}

/// The rows every `rows` listener on one of `opened`'s targets adds, in
/// target order then listener age, each with a fresh press token.
#[must_use]
pub fn rows(opened: &Opened) -> Vec<Shown> {
   let listeners = crate::surfaces::of(Surface::Menus, "rows");
   if listeners.is_empty() {
      return Vec::new();
   }
   let context: Arc<str> = Arc::from(opened.context.as_str());
   let mut shown = Vec::new();
   for &target in &opened.targets {
      for listener in &listeners {
         if target_of(&listener.options).ok() != Some(target) {
            continue;
         }
         for row in rows_of(listener, target, opened) {
            let mut press = Press {
               plugin: listener.plugin.clone(),
               target,
               key: opened.key,
               id: row.id.clone(),
               child: None,
               context: Arc::clone(&context),
            };
            let mut presses = PRESSES.lock().unwrap_or_else(PoisonError::into_inner);
            let children = row
               .children
               .iter()
               .map(|child| {
                  let token = presses.insert(Press {
                     child: Some(child.id.clone()),
                     ..press.clone()
                  });
                  ShownChild {
                     token,
                     label: child.label.clone(),
                     danger: child.danger || row.danger,
                     checked: child.checked,
                     icon: child.icon.clone(),
                  }
               })
               .collect();
            press.child = None;
            shown.push(Shown {
               token: presses.insert(press),
               label: row.label,
               danger: row.danger,
               checked: row.checked,
               icon: row.icon,
               children,
               after: row.after,
               group: row.group,
               alone: row.alone,
               apart: row.apart,
               plugin: listener.plugin.clone(),
               order: row.order,
            });
         }
      }
   }
   shown.sort_by_key(|row| row.order);
   shown
}

/// `listener`'s rows for `target` on `opened`, from the cache while fresh.
/// When the listener cannot be asked, rows it answered before stand, so an
/// open menu does not flicker.
fn rows_of(listener: &SurfaceListener, target: &'static str, opened: &Opened) -> Vec<Row> {
   let key = (listener.id, target, opened.key);
   let now = Instant::now();
   let epoch = {
      let held = answers();
      if let Some(rows) = held.fresh(&key, now) {
         return rows.clone();
      }
      held.epoch
   };
   let payload = rows_payload(target, &opened.context);
   let Some(answer) = ask(listener, &payload) else {
      return answers()
         .map
         .get(&key)
         .map_or_default(|(rows, _)| rows.clone());
   };
   let rows = answer.as_deref().and_then(parse_rows).unwrap_or_default();
   answers().insert(epoch, key, rows.clone(), now);
   rows
}

/// Whether `token` still stands for a press.
pub fn holds(token: u64) -> bool {
   token >= TOKEN_BASE
      && PRESSES
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .map
         .contains_key(&token)
}

/// Sends the press behind `token` to its plugin's `pressed` listeners on its
/// target. `false` when `token` is not one of this module's.
pub fn press(token: u64) -> bool {
   if token < TOKEN_BASE {
      return false;
   }
   let press = PRESSES
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .map
      .get(&token)
      .cloned();
   if let Some(press) = press {
      answers().forget_key(press.key);
      let _ = worker().send(press);
   }
   true
}

fn worker() -> &'static mpsc::Sender<Press> {
   static WORKER: OnceLock<mpsc::Sender<Press>> = OnceLock::new();
   WORKER.get_or_init(|| {
      let (sender, receiver) = mpsc::channel::<Press>();
      let spawned = std::thread::Builder::new()
         .name("sunbird-menus".to_owned())
         .spawn(move || {
            for press in receiver {
               let payload = pressed_payload(&press);
               for listener in crate::surfaces::of(Surface::Menus, "pressed") {
                  if listener.plugin == press.plugin
                     && target_of(&listener.options).ok() == Some(press.target)
                  {
                     crate::surfaces::fire_event(&listener, &payload);
                  }
               }
            }
         });
      if let Err(err) = spawned {
         log::warn!("menus: no press worker: {err}");
      }
      sender
   })
}

/// The user menu target its analytics location stands for.
#[must_use]
pub fn user_target(location: &str) -> Option<&'static str> {
   match location {
      "GuildUserContextMenu" | "GuildChannelUserContextMenu" => Some("guild-user"),
      "DMUserContextMenu" => Some("dm-user"),
      "GroupDMUserContextMenu" => Some("gdm-user"),
      "ThreadUserContextMenu" => Some("thread-user"),
      "GuildVoiceUserContextMenu" => Some("voice-user"),
      _ => None,
   }
}

/// The channel menu target Discord's channel type `kind` stands for.
#[must_use]
pub const fn channel_target(kind: u16) -> Option<&'static str> {
   match kind {
      1 => Some("dm"),
      3 => Some("gdm"),
      4 => Some("category"),
      10..=12 => Some("thread"),
      _ => None,
   }
}

/// How long a channel's type is trusted, which only a thread being turned
/// into something else would change.
const TYPE_FRESH: Duration = Duration::from_secs(300);

/// Channel `id`'s type from Phoenix's store, kept so a menu rebuilt every
/// frame queries it once. `None` when the store does not have it.
#[must_use]
pub fn channel_type(id: u64) -> Option<u16> {
   /// A channel's type and when it was looked up.
   type Looked = (Option<u16>, Instant);
   static TYPES: LazyLock<Mutex<HashMap<u64, Looked>>> =
      LazyLock::new(|| Mutex::new(HashMap::new()));
   let now = Instant::now();
   if let Some(&(kind, at)) = TYPES
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .get(&id)
      && now.duration_since(at) < TYPE_FRESH
   {
      return kind;
   }
   let kind = phoenix_runtime::state()
      .and_then(|state| phoenix_runtime::store::channel_type(&state.files_dir(), id));
   let mut types = TYPES.lock().unwrap_or_else(PoisonError::into_inner);
   if types.len() >= CACHED_MAX {
      types.retain(|_, (_, at)| now.duration_since(*at) < TYPE_FRESH);
      if types.len() >= CACHED_MAX {
         types.clear();
      }
   }
   types.insert(id, (kind, now));
   kind
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn rows_parse_and_clip() {
      let long = "x".repeat(LABEL_MAX + 5);
      let json = format!(
         r#"[{{"id":"a","label":"A","danger":true,"children":[{{"id":"c","label":"C"}},{{"id":"c","label":"dup"}}]}},
            {{"id":"a","label":"again"}},{{"id":"","label":"no id"}},{{"id":"b","label":"{long}"}}]"#
      );
      let rows = parse_rows(&json).unwrap();
      assert_eq!(rows.len(), 2);
      assert!(rows[0].danger);
      assert_eq!(rows[0].children.len(), 1);
      assert_eq!(rows[1].label.chars().count(), LABEL_MAX + 1);
      assert_eq!(rows[0].icon, None);
   }

   #[test]
   fn rows_keep_their_icons() {
      let json = r#"[{"id":"a","label":"A","icon":" ReactionPlus ","children":[
         {"id":"c","label":"C","icon":"ic_mana_copy"},{"id":"d","label":"D","icon":"  "}]}]"#;
      let rows = parse_rows(json).unwrap();
      assert_eq!(rows[0].icon.as_deref(), Some("ReactionPlus"));
      assert_eq!(rows[0].children[0].icon.as_deref(), Some("ic_mana_copy"));
      assert_eq!(rows[0].children[1].icon, None);
      assert!(parse_rows("{}").is_none());
      assert_eq!(parse_rows("[]"), Some(Vec::new()));
   }

   #[test]
   fn rows_keep_a_short_after() {
      let long = "x".repeat(AFTER_MAX + 1);
      let rows = parse_rows(&format!(
         r#"[{{"id":"a","label":"A","after":"copy-text"}},{{"id":"b","label":"B","after":""}},{{"id":"c","label":"C","after":"{long}"}},{{"id":"d","label":"D"}}]"#
      ))
      .unwrap();
      let after: Vec<_> = rows.iter().map(|row| row.after.as_deref()).collect();
      assert_eq!(after, [Some("copy-text"), None, None, None]);
   }

   #[test]
   fn rows_name_their_group() {
      let rows = parse_rows(
         r#"[{"id":"a","label":"A","group":["roles","mute"],"alone":true},{"id":"b","label":"B","apart":true}]"#,
      )
      .unwrap();
      assert_eq!(rows[0].group, ["roles", "mute"]);
      assert!(rows[0].alone);
      assert!(rows[1].group.is_empty() && !rows[1].alone);
      assert!(rows[1].apart && !rows[0].apart);
   }

   #[test]
   fn rows_and_children_take_a_checkbox_and_red() {
      let rows = parse_rows(
         r#"[{"id":"a","label":"A","checked":true,"children":[{"id":"c","label":"C","checked":false,"danger":true},{"id":"d","label":"D"}]},{"id":"b","label":"B"}]"#,
      )
      .unwrap();
      assert_eq!(rows[0].checked, Some(true));
      assert_eq!(rows[1].checked, None);
      let [c, d] = rows[0].children.as_slice() else {
         panic!("two children");
      };
      assert_eq!((c.checked, c.danger), (Some(false), true));
      assert_eq!((d.checked, d.danger), (None, false));
   }

   #[test]
   fn rows_stop_at_the_budget() {
      let many: Vec<String> = (0..ROWS_MAX + 8)
         .map(|n| format!(r#"{{"id":"{n}","label":"{n}"}}"#))
         .collect();
      let rows = parse_rows(&format!("[{}]", many.join(","))).unwrap();
      assert_eq!(rows.len(), ROWS_MAX);
   }

   #[test]
   fn targets_from_options() {
      assert_eq!(target_of(r#"{"target":"image"}"#), Ok("image"));
      assert_eq!(
         target_of(r#"{"target":"search-result"}"#),
         Ok("search-result")
      );
      assert_eq!(target_of(r#"{"target":"nope"}"#), Err(SurfaceError::Invalid));
      assert_eq!(target_of("null"), Err(SurfaceError::Invalid));
      assert_eq!(
         target_of(r#"{"target":"textarea"}"#),
         Err(SurfaceError::NotFoundInThisBuild)
      );
   }

   #[test]
   fn payloads_are_json() {
      let payload: serde_json::Value =
         serde_json::from_str(&rows_payload("link", r#"{"url":"https://a"}"#)).unwrap();
      assert_eq!(payload["target"], "link");
      assert_eq!(payload["context"]["url"], "https://a");
      let press = Press {
         plugin:  "p".to_owned(),
         target:  "image",
         key:     1,
         id:      "dl".to_owned(),
         child:   Some("png".to_owned()),
         context: Arc::from(r#"{"message_id":"1"}"#),
      };
      let payload: serde_json::Value = serde_json::from_str(&pressed_payload(&press)).unwrap();
      assert_eq!(payload["id"], "dl");
      assert_eq!(payload["child"], "png");
      assert_eq!(payload["context"]["message_id"], "1");
   }

   #[test]
   fn press_tokens_stay_in_their_range() {
      let mut presses = Presses {
         next:  0,
         order: VecDeque::new(),
         map:   HashMap::new(),
      };
      let entry = |key| {
         Press {
            plugin: String::new(),
            target: "user",
            key,
            id: String::new(),
            child: None,
            context: Arc::from("{}"),
         }
      };
      for key in 0..PRESSES_MAX as u64 + 3 {
         assert!(presses.insert(entry(key)) >= TOKEN_BASE);
      }
      assert_eq!(presses.map.len(), PRESSES_MAX);
      let again = presses.insert(entry(PRESSES_MAX as u64));
      assert_eq!(presses.insert(entry(PRESSES_MAX as u64)), again);
      assert_eq!(presses.map.len(), PRESSES_MAX);
      assert!(!super::press(TOKEN_BASE - 1));
   }

   #[test]
   fn sub_targets() {
      assert_eq!(user_target("GuildVoiceUserContextMenu"), Some("voice-user"));
      assert_eq!(user_target("ContextMenu"), None);
      assert_eq!(channel_target(11), Some("thread"));
      assert_eq!(channel_target(0), None);
      for target in TARGETS {
         assert_eq!(known(target), Some(target));
      }
      for name in [
         "GuildUserContextMenu",
         "GuildChannelUserContextMenu",
         "GroupDMUserContextMenu",
         "GuildVoiceUserContextMenu",
         "ThreadUserContextMenu",
         "DMUserContextMenu",
      ] {
         assert!(user_target(name).is_some());
      }
   }
}
