//! The `menus` surface (B5): rows plugins add to Discord's context menus by
//! target name, past the four the WIT `menu-target` list has. See
//! `work/w2-contract.md` for its operations and events.
//!
//! The native side lives in [`crate::context_menu`]: its builder detours say
//! which targets a menu is on and hand the rows this module collects to the
//! same item constructors plugin actions use. A menu on an image in a message
//! is on `message` and `image` at once, so a plugin listening on either adds
//! its rows. The one on the picture open in the media viewer, web's
//! `image-context`, is on `image` alone, with the picture's address as `src`
//! and `"viewer":true`.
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

use crate::{
   menu_sliders,
   os::{
      DesktopOs as _,
      Os,
   },
   surfaces::unhooked,
};

/// Every target name a plugin can listen on, hooked in this build or not.
pub const TARGETS: [&str; 27] = [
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
   "folder",
   "role",
   "channel-mention",
   "stream",
   "textarea",
   "channel-attach",
   "search-result",
   "status",
   "settings-role",
   "expression-picker",
   "registered-game",
];

/// Equicord menus Discord's native client builds without a hook this build
/// has found, refused as not found rather than as invalid.
const UNHOOKED: [&str; 2] = [
   "settings-cog",
   "attachment",
];

/// How long a listener's rows stand for one thing a menu is on.
const FRESH: Duration = Duration::from_millis(500);
/// Cached answers kept at most.
const CACHED_MAX: usize = 256;
/// Rows and submenu rows one listener adds to one menu at most.
const ROWS_MAX: usize = 200;
/// Submenus in one another at most.
const DEPTH_MAX: usize = 4;
/// Characters a row's label keeps.
const LABEL_MAX: usize = 100;
/// Pending presses kept, oldest dropped first.
const PRESSES_MAX: usize = 1024;
/// The longest native row id [`Row::after`] names; Discord's ids are short
/// and inline.
const AFTER_MAX: usize = 32;
/// Ids [`Row::group`] keeps.
const GROUP_MAX: usize = 8;
/// Ids [`Row::hide`] keeps.
const HIDE_MAX: usize = 32;
/// Press tokens start here, past the ones [`crate::context_menu`] hands out.
const TOKEN_BASE: u64 = 1 << 60;

/// One row a listener answers.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[expect(clippy::struct_excessive_bools, reason = "independent facts about one row")]
pub struct Row {
   pub id:       String,
   pub label:    String,
   #[serde(default)]
   pub danger:   bool,
   /// Draws a checkbox, ticked or not. Without it the row has none.
   #[serde(default)]
   pub checked:  Option<bool>,
   /// Draws `checked` as a radio button, for a listener whose options say
   /// `"radios":true`. Where a row can't end in one it stays a checkbox.
   #[serde(default)]
   pub radio:    bool,
   /// A Mana icon name (`ReactionPlus`), mobile drawable
   /// (`ic_mana_reaction_plus`), SVG source or `https` picture address.
   /// Without one the row draws no icon.
   #[serde(default, deserialize_with = "icon_arg")]
   pub icon:     Option<String>,
   /// `0xRRGGBB` for the label and the icon.
   #[serde(default)]
   pub color:    Option<u32>,
   #[serde(default)]
   pub children: Vec<Child>,
   /// Draws a slider under the label, for a listener whose options say
   /// `"sliders":true`. `pressed` listeners get its new `value` once it stands
   /// still and when it is let go.
   #[serde(default)]
   pub slider:   Option<menu_sliders::Spec>,
   /// The id Discord gives one of its own rows (`copy-text`), to place this
   /// row right after it rather than with the plugin rows at the end. A menu
   /// without that row gets it at the end.
   #[serde(default)]
   pub after:    Option<String>,
   /// As `after`, to place this row right before that one instead.
   #[serde(default)]
   pub before:   Option<String>,
   /// Ids Discord gives its own rows, to place this row last in the group
   /// between separators that holds the first one the menu has. `after` and
   /// `before` win.
   /// Both also take the names `action.place` does.
   #[serde(default)]
   pub group:    Vec<String>,
   /// As `group`, to place this row first in it instead. It wins over the
   /// other places.
   #[serde(default)]
   pub lead:     Vec<String>,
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
   /// Ids of Discord's own rows this menu goes without, on `message`.
   #[serde(default)]
   pub hide:     Vec<String>,
   /// Draws the row in the muted color, and a press on it does nothing.
   #[serde(default)]
   pub disabled: bool,
   /// On `status`, one of Discord's own rows (`idle`, `dnd` or `invisible`)
   /// whose submenu lists `children` in place of its own. The rest of that row
   /// stays Discord's, its press too. A menu without the row gets this one.
   #[serde(default)]
   pub replace:  Option<String>,
}

/// An icon by name, SVG source or address, or `{"emoji": "🦊"}` for the
/// picture of an emoji.
#[derive(Deserialize)]
#[serde(untagged)]
enum IconArg {
   Text(String),
   Emoji { emoji: String },
}

fn icon_arg<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Option<String>, D::Error> {
   Ok(match Option::<IconArg>::deserialize(from)? {
      Some(IconArg::Text(text)) => Some(text),
      Some(IconArg::Emoji { emoji }) => {
         Some(format!("{}{}", crate::mana_icons::EMOJI, emoji.trim()))
      },
      None => None,
   })
}

/// A row in a [`Row`]'s submenu.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[expect(clippy::struct_excessive_bools, reason = "independent facts about one row")]
pub struct Child {
   #[serde(default)]
   pub id:        String,
   #[serde(default)]
   pub label:     String,
   /// A line between groups, with no id or label.
   #[serde(default)]
   pub separator: bool,
   #[serde(default)]
   pub danger:    bool,
   /// [`Row::checked`].
   #[serde(default)]
   pub checked:   Option<bool>,
   /// [`Row::radio`].
   #[serde(default)]
   pub radio:     bool,
   /// As [`Row::icon`], but a child without one shows none, like
   /// Discord's own submenu rows.
   #[serde(default, deserialize_with = "icon_arg")]
   pub icon:      Option<String>,
   /// [`Row::color`].
   #[serde(default)]
   pub color:     Option<u32>,
   /// The rows of a submenu this one opens.
   #[serde(default)]
   pub children:  Vec<Self>,
   /// [`Row::disabled`]. Its own submenu still opens.
   #[serde(default)]
   pub disabled:  bool,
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
#[expect(clippy::struct_excessive_bools, reason = "independent facts about one row")]
pub struct Shown {
   pub token:    u64,
   pub label:    String,
   pub danger:   bool,
   pub checked:  Option<bool>,
   pub radio:    bool,
   pub icon:     Option<String>,
   pub color:    Option<u32>,
   pub children: Vec<ShownChild>,
   /// [`Row::after`].
   pub after:    Option<String>,
   /// [`Row::before`].
   pub before:   Option<String>,
   /// [`Row::group`].
   pub group:    Vec<String>,
   /// [`Row::lead`].
   pub lead:     Vec<String>,
   /// [`Row::alone`].
   pub alone:    bool,
   /// [`Row::apart`].
   pub apart:    bool,
   /// The plugin whose row it is.
   pub plugin:   String,
   /// [`Row::hide`].
   pub hide:     Vec<String>,
   /// [`Row::disabled`].
   pub disabled: bool,
   /// [`Row::replace`].
   pub replace:  Option<String>,
   order:        i32,
}

/// A [`Shown`] row's submenu row.
#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "independent facts about one row")]
pub struct ShownChild {
   pub token:     u64,
   pub label:     String,
   pub separator: bool,
   pub danger:    bool,
   pub checked:   Option<bool>,
   pub radio:     bool,
   pub icon:      Option<String>,
   pub color:     Option<u32>,
   pub disabled:  bool,
   pub children:  Vec<Self>,
}

/// What a press token stands for.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Press {
   plugin:  String,
   target:  &'static str,
   key:     u64,
   id:      String,
   /// The ids of the submenu rows down to the pressed one.
   path:    Vec<String>,
   context: Arc<str>,
   /// [`Row::disabled`]: the press goes nowhere.
   dead:    bool,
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
   pub group_dm:      bool,
   pub guild:         bool,
   pub folder:        bool,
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
      #[cfg(x86_desktop)]
      "image" if crate::context_menu::places::viewer() => true,
      "image" | "link" => hooked.message && hooked.extras,
      "user" => hooked.user,
      "guild-user" | "dm-user" | "gdm-user" | "thread-user" | "voice-user" => {
         hooked.user && hooked.user_location
      },
      "channel" | "thread" | "dm" | "category" => hooked.channel,
      "gdm" => hooked.group_dm,
      "guild" => hooked.guild,
      "guild-header" => hooked.guild_header,
      "folder" => hooked.folder,
      "status" => crate::context_menu::supports(phoenix_runtime::MenuTarget::Status),
      "search-result" => hooked.search_result,
      #[cfg(x86_desktop)]
      _ => {
         crate::context_menu::places::hooked(target) || crate::context_menu::more::hooked(target)
      },
      #[cfg(not(x86_desktop))]
      _ => false,
   }
}

/// The target names [`TARGETS`] has for `name`, as a `'static` str.
fn known(name: &str) -> Option<&'static str> {
   TARGETS.iter().copied().find(|target| *target == name)
}

#[derive(Deserialize)]
#[expect(clippy::struct_excessive_bools, reason = "what a listener asks for")]
struct Options {
   target:    String,
   #[serde(default)]
   sliders:   bool,
   #[serde(default)]
   radios:    bool,
   /// Asks again as Shift, Ctrl or Alt goes down or up over an open menu.
   #[serde(default)]
   modifiers: bool,
   /// Has the context say the emoji the menu opened on.
   #[serde(default)]
   emoji:     bool,
}

/// Whether a plugin asks for the emoji its rows are on.
fn on_emoji() -> bool {
   crate::surfaces::of(Surface::Menus, "rows")
      .iter()
      .any(|listener| {
         serde_json::from_str::<Options>(&listener.options).is_ok_and(|options| options.emoji)
      })
}

/// Has the rows of the menu with `key` asked for again.
pub fn forget(key: u64) {
   answers().forget_key(key);
}

/// Whether a listener with `options` follows the modifier keys.
fn follows_modifiers(options: &str) -> bool {
   serde_json::from_str::<Options>(options).is_ok_and(|options| options.modifiers)
}

/// The modifier keys held, as bits.
fn modifiers_held() -> u8 {
   Os::keys_held().map_or(0, |keys| {
      u8::from(keys.shift) | u8::from(keys.ctrl) << 1 | u8::from(keys.alt) << 2
   })
}

/// When a menu that follows the modifier keys was last built, while a thread
/// watches them for it.
static WATCHED: Mutex<Option<Instant>> = Mutex::new(None);

/// How often the modifier keys are looked at under such a menu.
const WATCH_EVERY: Duration = Duration::from_millis(50);
/// How long a menu may stand without being built again after its keys changed,
/// past which it is closed.
const WATCH_GRACE: Duration = Duration::from_millis(700);
/// How long a menu nothing happens to is watched at most.
const WATCH_MOST: Duration = Duration::from_mins(5);

/// Has the menu being built drawn again when the modifier keys change.
fn watch_modifiers(held: u8) {
   let mut watched = WATCHED.lock().unwrap_or_else(PoisonError::into_inner);
   let running = watched.replace(Instant::now()).is_some();
   drop(watched);
   if running {
      return;
   }
   let spawned = std::thread::Builder::new()
      .name("sunbird-menu-keys".to_owned())
      .spawn(move || {
         let mut seen = held;
         let mut changed = None::<Instant>;
         loop {
            std::thread::sleep(WATCH_EVERY);
            let gone = WATCHED
               .lock()
               .unwrap_or_else(PoisonError::into_inner)
               .take_if(|built| menu_gone(*built, changed, Instant::now()));
            if gone.is_some() {
               return;
            }
            let now = modifiers_held();
            if now != seen {
               seen = now;
               changed = Some(Instant::now());
               crate::accessories::invalidate_discord_windows();
            }
         }
      });
   if let Err(err) = spawned {
      *WATCHED.lock().unwrap_or_else(PoisonError::into_inner) = None;
      log::warn!("menus: rows don't follow the modifier keys: {err}");
   }
}

/// Whether the menu last built at `built` is closed, its keys having last
/// changed at `changed`.
fn menu_gone(built: Instant, changed: Option<Instant>, now: Instant) -> bool {
   changed.is_some_and(|changed| changed > built && now.duration_since(changed) > WATCH_GRACE)
      || now.saturating_duration_since(built) > WATCH_MOST
}

/// Whether any listener's rows may have sliders or radio buttons.
fn sliding() -> bool {
   crate::surfaces::of(Surface::Menus, "rows")
      .iter()
      .any(|listener| draws_on_rows(&listener.options))
}

/// Whether a listener with `options` may answer rows with sliders or radio
/// buttons.
fn draws_on_rows(options: &str) -> bool {
   serde_json::from_str::<Options>(options)
      .is_ok_and(|options| options.sliders || options.radios)
}

/// Whether a listener with `options` may answer rows with sliders.
fn has_sliders(options: &str) -> bool {
   serde_json::from_str::<Options>(options).is_ok_and(|options| options.sliders)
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
      #[cfg(all(windows, x86_desktop))]
      crate::downloads::KIND if crate::downloads::ready() => return Ok(()),
      kind => return Err(unhooked(Surface::Menus, kind)),
   }
   let target = target_of(&listener.options)?;
   if !supported(target) {
      return Err(unhooked(Surface::Menus, target));
   }
   if listener.kind == "rows" {
      answers().forget_listener(listener.id);
      menu_sliders::want(draws_on_rows(&listener.options) || sliding());
      let options = serde_json::from_str::<Options>(&listener.options);
      crate::emoji_press::want(options.is_ok_and(|options| options.emoji) || on_emoji());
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
      menu_sliders::want(sliding());
      crate::emoji_press::want(on_emoji());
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

/// Answers kept per [`AnswerKey`], with an epoch so an answer
/// that raced with a press cannot write stale rows back.
struct Answers {
   epoch: u64,
   map:   HashMap<AnswerKey, (Vec<Row>, Instant)>,
}

/// The listener, its target, the thing the menu is on and the modifier keys
/// held, for a listener that follows them.
type AnswerKey = (u64, &'static str, u64, u8);

impl Answers {
   fn fresh(&self, key: &AnswerKey, now: Instant) -> Option<&Vec<Row>> {
      self
         .map
         .get(key)
         .filter(|(_, at)| now.duration_since(*at) < FRESH)
         .map(|(rows, _)| rows)
   }

   fn insert(&mut self, epoch: u64, key: AnswerKey, rows: Vec<Row>, now: Instant) {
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
      row.slider.take_if(|slider| !slider.valid());
      row.icon = icon_name(row.icon.take());
      for id in [&mut row.after, &mut row.before] {
         *id = id
            .take()
            .filter(|id| !id.is_empty() && id.len() <= AFTER_MAX);
      }
      for ids in [&mut row.group, &mut row.lead] {
         ids.retain(|id| !id.is_empty() && id.len() <= AFTER_MAX);
         ids.truncate(GROUP_MAX);
      }
      row.hide
         .retain(|id| !id.is_empty() && id.len() <= AFTER_MAX);
      row.hide.truncate(HIDE_MAX);
      budget -= 1;
      trim_children(&mut row.children, &mut budget, DEPTH_MAX);
      kept.push(row);
   }
   Some(kept)
}

/// Cuts a submenu to what it draws, taking its rows off `budget`: rows as
/// [`parse_rows`] keeps them, and separators only between two of them.
fn trim_children(children: &mut Vec<Child>, budget: &mut usize, depth: usize) {
   let mut seen = HashSet::new();
   let mut apart = true;
   children.retain_mut(|child| {
      let keep = *budget > 0
         && if child.separator {
            !apart
         } else {
            !child.id.is_empty()
               && !child.label.trim().is_empty()
               && seen.insert(child.id.clone())
         };
      if !keep {
         return false;
      }
      *budget -= 1;
      apart = child.separator;
      child.label = clip(&child.label);
      child.icon = icon_name(child.icon.take());
      if child.separator || depth <= 1 {
         child.children.clear();
      } else {
         trim_children(&mut child.children, budget, depth - 1);
      }
      true
   });
   if children.last().is_some_and(|child| child.separator) {
      children.pop();
   }
}

/// `children` ready to draw. `press` is the row's they open from.
fn show_children(presses: &mut Presses, press: &Press, children: &[Child], danger: bool) -> Vec<ShownChild> {
   children
      .iter()
      .map(|child| {
         let danger = child.danger || danger;
         let mut press = press.clone();
         press.path.push(child.id.clone());
         press.dead = child.disabled;
         ShownChild {
            token: if child.separator {
               0
            } else {
               presses.insert(press.clone())
            },
            label: child.label.clone(),
            separator: child.separator,
            danger,
            checked: child.checked,
            radio: child.radio,
            icon: child.icon.clone(),
            color: child.color,
            disabled: child.disabled,
            children: show_children(presses, &press, &child.children, danger),
         }
      })
      .collect()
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

/// The JSON a `pressed` listener gets, with the `value` of a row's slider.
fn pressed_payload(press: &Press, value: Option<f64>) -> String {
   let mut payload = serde_json::Map::new();
   payload.insert("target".to_owned(), press.target.into());
   payload.insert("id".to_owned(), press.id.clone().into());
   if let Some(child) = press.path.last() {
      payload.insert("child".to_owned(), child.clone().into());
   }
   if let Some(value) = value {
      payload.insert("value".to_owned(), value.into());
   }
   if press.path.len() > 1 {
      payload.insert("path".to_owned(), press.path.clone().into());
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
         let sliders = has_sliders(&listener.options);
         for row in rows_of(listener, target, opened) {
            let press = Press {
               plugin: listener.plugin.clone(),
               target,
               key: opened.key,
               id: row.id.clone(),
               path: Vec::new(),
               context: Arc::clone(&context),
               dead: row.disabled,
            };
            let mut presses = PRESSES.lock().unwrap_or_else(PoisonError::into_inner);
            let children = show_children(&mut presses, &press, &row.children, row.danger);
            let token = presses.insert(press);
            drop(presses);
            // A row asked for anew keeps its token, and may have lost its slider.
            match &row.slider {
               Some(slider) if sliders => menu_sliders::keep(token, slider),
               _ => menu_sliders::forget(token),
            }
            shown.push(Shown {
               token,
               label: row.label,
               danger: row.danger,
               checked: row.checked,
               radio: row.radio,
               icon: row.icon,
               color: row.color,
               children,
               after: row.after,
               before: row.before,
               group: row.group,
               lead: row.lead,
               alone: row.alone,
               apart: row.apart,
               plugin: listener.plugin.clone(),
               hide: row.hide,
               disabled: row.disabled,
               replace: row.replace,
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
   let held = if follows_modifiers(&listener.options) {
      let held = modifiers_held();
      watch_modifiers(held);
      held
   } else {
      0
   };
   let key = (listener.id, target, opened.key, held);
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

/// Whether `token` is of a row in the menu where you set your status.
pub fn on_status(token: u64) -> bool {
   PRESSES
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .map
      .get(&token)
      .is_some_and(|press| press.target == "status")
}

/// Sends the press behind `token` to its plugin's `pressed` listeners on its
/// target. `false` when `token` is not one of this module's.
pub fn press(token: u64) -> bool {
   if token < TOKEN_BASE {
      return false;
   }
   send(token, None);
   true
}

/// Tells the plugin of row `token` where its slider went.
pub fn slid(token: u64, value: f64) {
   send(token, Some(value));
}

fn send(token: u64, value: Option<f64>) {
   let press = PRESSES
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .map
      .get(&token)
      .cloned();
   if let Some(press) = press.filter(|press| !press.dead) {
      answers().forget_key(press.key);
      let _ = worker().send((press, value));
   }
}

fn worker() -> &'static mpsc::Sender<(Press, Option<f64>)> {
   static WORKER: OnceLock<mpsc::Sender<(Press, Option<f64>)>> = OnceLock::new();
   WORKER.get_or_init(|| {
      let (sender, receiver) = mpsc::channel::<(Press, Option<f64>)>();
      let spawned = std::thread::Builder::new()
         .name("sunbird-menus".to_owned())
         .spawn(move || {
            for (press, value) in receiver {
               let payload = pressed_payload(&press, value);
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

/// The servers in folder `id`, kept so a menu rebuilt every frame reads them
/// once.
#[must_use]
pub fn folder_guilds(id: u64) -> Vec<u64> {
   static LAST: Mutex<Option<(u64, Instant, Vec<u64>)>> = Mutex::new(None);
   const KEPT: Duration = Duration::from_secs(5);
   let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
   if let Some((folder, at, guilds)) = last.as_ref()
      && *folder == id
      && at.elapsed() < KEPT
   {
      return guilds.clone();
   }
   let guilds = phoenix_runtime::state()
      .and_then(|state| phoenix_runtime::store::folder_guilds(&state.files_dir(), id))
      .unwrap_or_default();
   *last = Some((id, Instant::now(), guilds.clone()));
   guilds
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
   fn a_menu_is_watched_until_its_keys_change_without_it() {
      let start = Instant::now();
      let at = |ms| start + Duration::from_millis(ms);
      assert!(!menu_gone(start, None, at(60_000)));
      assert!(!menu_gone(start, Some(at(100)), at(200)));
      assert!(menu_gone(start, Some(at(100)), at(900)));
      // Built again after the change, so it is still open.
      assert!(!menu_gone(at(110), Some(at(100)), at(900)));
      assert!(menu_gone(start, None, start + WATCH_MOST + WATCH_EVERY));
   }

   #[test]
   fn rows_name_the_ones_they_hide() {
      let json = r#"[{"id":"a","label":"A","hide":["edit","","pin"]}]"#;
      let rows = parse_rows(json).expect("parses");
      assert_eq!(rows[0].hide, ["edit", "pin"]);
      assert!(follows_modifiers(r#"{"target":"message","modifiers":true}"#));
      assert!(!follows_modifiers(r#"{"target":"message"}"#));
   }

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
   fn rows_take_an_emoji_and_name_the_row_they_replace() {
      let rows = parse_rows(
         r#"[{"id":"a","label":"A","replace":"idle","icon":{"emoji":"\ud83e\udd8a"},"children":[
            {"id":"c","label":"C","disabled":true,"icon":null,"children":[{"id":"d","label":"D"}]}]}]"#,
      )
      .unwrap();
      assert_eq!(rows[0].icon.as_deref(), Some("emoji:\u{1F98A}"));
      assert_eq!(rows[0].replace.as_deref(), Some("idle"));
      assert!(!rows[0].disabled && rows[0].children[0].disabled);
      let mut presses = Presses {
         next:  0,
         order: VecDeque::new(),
         map:   HashMap::new(),
      };
      let press = Press {
         plugin:  String::new(),
         target:  "status",
         key:     1,
         id:      "a".to_owned(),
         path:    Vec::new(),
         context: Arc::from("{}"),
         dead:    false,
      };
      let shown = show_children(&mut presses, &press, &rows[0].children, false);
      // The greyed row goes nowhere, the one in its submenu does.
      assert!(presses.map[&shown[0].token].dead);
      assert!(!presses.map[&shown[0].children[0].token].dead);
   }

   #[test]
   fn rows_keep_a_short_after() {
      let long = "x".repeat(AFTER_MAX + 1);
      let rows = parse_rows(&format!(
         r#"[{{"id":"a","label":"A","after":"copy-text"}},{{"id":"b","label":"B","after":""}},{{"id":"c","label":"C","after":"{long}"}},{{"id":"d","label":"D","before":"copy-text"}}]"#
      ))
      .unwrap();
      assert_eq!(rows[3].before.as_deref(), Some("copy-text"));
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
      assert!(!rows[0].radio && !c.radio);
   }

   #[test]
   fn a_check_can_be_a_radio_button() {
      let rows = parse_rows(
         r#"[{"id":"a","label":"A","checked":true,"radio":true,"children":[{"id":"c","label":"C","checked":false,"radio":true}]}]"#,
      )
      .expect("rows");
      assert!(rows[0].radio && rows[0].children[0].radio);
      assert!(draws_on_rows(r#"{"target":"user","radios":true}"#));
      assert!(!has_sliders(r#"{"target":"user","radios":true}"#));
      assert!(!draws_on_rows(r#"{"target":"user"}"#));
   }

   #[test]
   fn submenus_nest_and_keep_lines_between_rows() {
      let rows = parse_rows(
         r#"[{"id":"a","label":"A","color":16711680,"children":[{"separator":true},
            {"id":"b","label":"B","children":[{"id":"c","label":"C","color":255},{"separator":true}]},
            {"separator":true},{"separator":true},{"id":"d","label":"D"},{"id":"d","label":"D"}]}]"#,
      )
      .unwrap();
      assert_eq!(rows[0].color, Some(0xFF_0000));
      let kept: Vec<_> = rows[0].children.iter().map(|child| child.id.as_str()).collect();
      assert_eq!(kept, ["b", "", "d"]);
      assert_eq!(rows[0].children[0].children.len(), 1);
      let mut presses = Presses {
         next:  0,
         order: VecDeque::new(),
         map:   HashMap::new(),
      };
      let press = Press {
         plugin:  String::new(),
         target:  "user",
         key:     1,
         id:      "a".to_owned(),
         path:    Vec::new(),
         context: Arc::from("{}"),
         dead:    false,
      };
      let shown = show_children(&mut presses, &press, &rows[0].children, false);
      let inner = &shown[0].children[0];
      assert_eq!((inner.label.as_str(), inner.color), ("C", Some(255)));
      let payload: serde_json::Value =
         serde_json::from_str(&pressed_payload(&presses.map[&inner.token], None)).unwrap();
      assert_eq!(payload["child"], "c");
      assert_eq!(payload["path"], serde_json::json!(["b", "c"]));
      assert!(shown[1].separator && shown[1].token == 0);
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
         target_of(r#"{"target":"settings-cog"}"#),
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
         path:    vec!["png".to_owned()],
         context: Arc::from(r#"{"message_id":"1"}"#),
         dead:    false,
      };
      let payload: serde_json::Value = serde_json::from_str(&pressed_payload(&press, None)).unwrap();
      assert_eq!(payload["id"], "dl");
      assert_eq!(payload["child"], "png");
      assert!(payload.get("path").is_none());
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
            path: Vec::new(),
            context: Arc::from("{}"),
            dead:    false,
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
