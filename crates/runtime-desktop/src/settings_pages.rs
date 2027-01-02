//! The `settings-pages` surface (B15): settings pages, the settings header
//! and channel settings. See `work/w2-contract.md` for its operations and
//! events.
//!
//! `add-page` rows join the Cindercord category of Discord's settings sidebar
//! ([`crate::settings`] pushes them after its own tabs). A row's click sends
//! `page-opened` to the plugin that added it, which shows the page with
//! `ui.open-page`. `icon` names the Mana icon of the row, the puzzle piece
//! without one. `open` opens Cindercord's settings, on one of its tabs
//! with `tab`, or a plugin page by id.
//! `style-fields` gives fields of the plugin's own settings page looks its
//! `define-page` has no word for, and [`mount_nodes`] keeps the node trees a
//! plugin draws on that page.
//! [`header`] puts buttons beside the settings' close button.
//! The channel settings hooks are not located in this build, so their
//! operations and events answer `not-found-in-this-build`.

pub mod header;

use std::{
   collections::BTreeMap,
   ffi::c_void,
   sync::{
      Mutex,
      PoisonError,
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_runtime::{
   Control,
   PageEvent,
   PageNode,
   Setting,
   Surface,
   SurfaceCall,
   SurfaceError,
   SurfaceListener,
};
use serde::Deserialize;

use crate::{
   gpui::RawAnyElement,
   modal::PageModalSpec,
   surfaces::{
      self,
      unhooked,
   },
};

/// The most plugin pages the sidebar shows, one click callback each.
pub const MAX_PAGES: usize = 8;
/// The longest page title, so a row's label fits the sidebar.
const MAX_TITLE: usize = 21;
const MAX_ID: usize = 64;

const PAGE_OPENED: &str = "page-opened";
const OWN_OPENED: &str = "own-opened";
const OWN_CLOSED: &str = "own-closed";

/// A plugin's settings page row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
   pub plugin: String,
   pub id:     String,
   pub title:  String,
   /// The Mana icon of its row, by name.
   pub icon:   Option<String>,
   /// Whether it goes below the pages that don't ask for it.
   pub last:   bool,
}

impl Page {
   /// The sidebar row's id, unique across plugins.
   pub fn row_id(&self) -> String {
      format!("sunbird-page-{}-{}", self.plugin, self.id)
   }
}

/// Every added page, in the order added.
static PAGES: Mutex<Vec<Page>> = Mutex::new(Vec::new());
/// The pages the sidebar last pushed, by click slot.
static SHOWN: Mutex<Vec<Page>> = Mutex::new(Vec::new());

/// How long after a row's click the plugin's `ui.open-page` still lands in
/// the settings pane: the event runs on the plugin's own worker, so nothing
/// ties the page it opens to the click but the time.
const CLAIM_WINDOW: Duration = Duration::from_secs(5);

/// Equicord's settings tab: its width, and what it has above its first line
/// over the padding Discord's own pane has here.
const INSIDE_WIDTH: f32 = 696.0;
const INSIDE_TOP: f32 = 8.0;
/// The name of a Mana icon is shorter.
const MAX_ICON: usize = 64;

const ALIGN_CENTER: u8 = 4;

/// The row whose click asked for a page, and when.
static WANTED: Mutex<Option<(Page, Instant)>> = Mutex::new(None);

/// The plugin page drawn in the settings pane where Cindercord's own pages
/// go, as Equicord draws a plugin's settings tab, rather than in a modal.
static INSIDE: Mutex<Option<Inside>> = Mutex::new(None);

/// The looks each plugin gave its settings fields, by plugin and key.
static LOOKS: Mutex<BTreeMap<String, BTreeMap<String, FieldLook>>> = Mutex::new(BTreeMap::new());

/// The node trees plugins draw on their settings pages, in the order mounted.
static NODES: Mutex<Vec<Nodes>> = Mutex::new(Vec::new());

/// What a settings field looks like past what its kind says.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
#[expect(clippy::struct_excessive_bools, reason = "independent facts about one field")]
pub struct FieldLook {
   /// A text box over a dropdown's options.
   pub search:      bool,
   /// What such a dropdown shows while nothing is picked, and a text box while
   /// it is empty.
   pub placeholder: Option<String>,
   /// A notice in yellow.
   pub warning:     bool,
   /// Colors offered beside a color field's own, as `#rrggbb`.
   pub presets:     Vec<String>,
   pub off_while:   Option<OffWhile>,
   /// The setting only counts from the next start on.
   pub restart:     bool,
   /// A slider with marks only stops on those.
   pub stick:       bool,
   /// Not on the page, for a setting the plugin has its own nodes for.
   pub hidden:      bool,
}

/// Greys a field out while setting `key` is on `is`, or on one of the values
/// in it when it is a list.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct OffWhile {
   key: String,
   is:  serde_json::Value,
}

impl FieldLook {
   /// The presets that are colors.
   pub fn colors(&self) -> Vec<u32> {
      self
         .presets
         .iter()
         .filter_map(|hex| hex.strip_prefix('#').filter(|digits| digits.len() == 6))
         .filter_map(|digits| u32::from_str_radix(digits, 16).ok())
         .collect()
   }

   /// Whether the field is greyed out with its page on `settings`.
   pub fn off(&self, settings: &[Setting]) -> bool {
      self.off_while.as_ref().is_some_and(|off| {
         settings
            .iter()
            .find(|setting| setting.key == off.key)
            .is_some_and(|setting| {
               let is = |is: &serde_json::Value| match &setting.control {
                  Control::Switch(on) => is.as_bool() == Some(*on),
                  Control::Text(text) | Control::Color(text) | Control::Select { chosen: text, .. } => {
                     is.as_str() == Some(text)
                  },
                  Control::Number(value) | Control::Slider { value, .. } => {
                     is.as_f64() == Some(*value)
                  },
                  _ => false,
               };
               off.is
                  .as_array()
                  .map_or_else(|| is(&off.is), |any| any.iter().any(is))
            })
      })
   }
}

/// Forgets the field looks and header buttons of plugins that no longer run,
/// which a plugin gives anew each time it starts.
pub fn plugins_changed() {
   let looks = !LOOKS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .is_empty();
   if !looks && !header::wanted() {
      return;
   }
   let on = phoenix_runtime::plugins()
      .into_iter()
      .filter(|plugin| plugin.state.is_on())
      .map(|plugin| plugin.name)
      .collect::<Vec<_>>();
   let gone = |plugin: &str| !on.iter().any(|name| name == plugin);
   LOOKS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .retain(|plugin, _| !gone(plugin));
   header::remove_of(gone);
}

/// The look `plugin` gave its field `key`.
pub fn look(plugin: &str, key: &str) -> FieldLook {
   LOOKS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .get(plugin)
      .and_then(|fields| fields.get(key))
      .cloned()
      .unwrap_or_default()
}

/// A node tree on a plugin's settings page.
#[derive(Clone)]
pub struct Nodes {
   pub id:     u64,
   pub plugin: String,
   /// The key of the notice it is drawn in place of.
   pub place:  Option<String>,
   pub root:   PageNode,
}

/// The node trees `plugin` draws on its settings page.
pub fn nodes_of(plugin: &str) -> Vec<Nodes> {
   NODES
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .iter()
      .filter(|nodes| nodes.plugin == plugin)
      .cloned()
      .collect()
}

/// Has `plugin`'s trees show what was typed and dragged on them when its
/// settings page was last open.
pub fn catch_up(plugin: &str) {
   // Held over the read, so an update that lands meanwhile is not undone.
   let mut held = NODES.lock().unwrap_or_else(PoisonError::into_inner);
   for nodes in held.iter_mut().filter(|nodes| nodes.plugin == plugin) {
      if let Some(root) = phoenix_runtime::wasm_page_tree(nodes.id) {
         nodes.root = root;
      }
   }
}

/// Draws `nodes` on their plugin's settings page from here on.
pub fn mount_nodes(nodes: Nodes) {
   let plugin = nodes.plugin.clone();
   NODES
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .push(nodes);
   crate::gpui::plugin_page::refresh_later(&plugin);
}

/// Replaces what tree `id` draws, `false` when no settings page has it.
pub fn update_nodes(id: u64, root: &PageNode) -> bool {
   let plugin = {
      let mut held = NODES.lock().unwrap_or_else(PoisonError::into_inner);
      let Some(nodes) = held.iter_mut().find(|nodes| nodes.id == id) else {
         return false;
      };
      nodes.root = root.clone();
      let plugin = nodes.plugin.clone();
      drop(held);
      plugin
   };
   crate::gpui::plugin_page::refresh_later(&plugin);
   true
}

/// Takes tree `id` off its settings page, `false` when no page has it.
pub fn unmount_nodes(id: u64) -> bool {
   let plugin = {
      let mut held = NODES.lock().unwrap_or_else(PoisonError::into_inner);
      let Some(at) = held.iter().position(|nodes| nodes.id == id) else {
         return false;
      };
      held.remove(at).plugin
   };
   crate::modal::recycle_page_later(None, &[id]);
   crate::gpui::plugin_page::refresh_later(&plugin);
   true
}

struct Inside {
   page: Page,
   id:   u64,
   spec: PageModalSpec,
}

#[derive(Deserialize)]
struct AddPage {
   id:      String,
   title:   String,
   #[serde(default)]
   #[allow(dead_code, reason = "every page joins the Cindercord category")]
   section: Option<String>,
   /// The Mana icon of the row by its name in the running build, like `User`.
   #[serde(default)]
   icon:    Option<String>,
   #[serde(default)]
   last:    bool,
}

#[derive(Deserialize)]
struct RemovePage {
   id: String,
}

#[derive(Deserialize)]
struct StyleFields {
   fields: BTreeMap<String, FieldLook>,
}

#[derive(Deserialize, Default)]
struct Open {
   #[serde(default)]
   page: Option<String>,
   /// One of Cindercord's own tabs to open on, by id (`"sunbird-themes"` or
   /// `"themes"`) or title.
   #[serde(default)]
   tab:  Option<String>,
   /// The calling plugin's own settings instead of either.
   #[serde(default)]
   own:  bool,
   /// One of Discord's own pages by its web settings route, like
   /// `voice_and_video`.
   #[serde(default)]
   discord: Option<String>,
}

/// Runs `call`, answering JSON.
pub fn call(call: &SurfaceCall<'_>) -> Result<String, SurfaceError> {
   match call.op {
      "add-page" => {
         let args: AddPage = parse(call.args)?;
         add_page(call.plugin, &args)?;
      },
      "remove-page" => {
         let args: RemovePage = parse(call.args)?;
         remove_page(call.plugin, &args.id);
      },
      "add-header-button" => header::add(call.plugin, &parse(call.args)?)?,
      "remove-header-button" => {
         let args: RemovePage = parse(call.args)?;
         header::remove(call.plugin, &args.id);
      },
      "style-fields" => {
         let args: StyleFields = parse(call.args)?;
         LOOKS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(call.plugin.to_owned(), args.fields);
         crate::gpui::plugin_page::refresh_later(call.plugin);
      },
      "open" => {
         let args: Open = if call.args.trim() == "null" { Open::default() } else { parse(call.args)? };
         if let Some(route) = &args.discord {
            open_discord(route)?;
         } else if args.own {
            if !crate::gpui::supports_accessories() {
               return Err(SurfaceError::NotFoundInThisBuild);
            }
            crate::plugin_store::open_own(call.plugin)?;
         } else {
            open(call.plugin, args.page.as_deref(), args.tab.as_deref())?;
            if args.page.is_none() {
               // Settings may be closed. A call holds the plugin's engine, and
               // this waits for them to draw.
               open_later(|| {
                  crate::settings::show_cindercord();
               })?;
            }
         }
      },
      "discord-pages" => {
         return serde_json::to_string(&crate::settings::discord_routes())
            .map_err(|_| SurfaceError::Invalid);
      },
      other => return Err(unhooked(Surface::SettingsPages, other)),
   }
   Ok("null".to_owned())
}

/// Opens User Settings on the page of Discord's web settings route `route`.
fn open_discord(route: &str) -> Result<(), SurfaceError> {
   if !crate::settings::is_discord_route(route) {
      return Err(SurfaceError::Invalid);
   }
   let page = crate::settings::discord_page(route).ok_or(SurfaceError::NotFoundInThisBuild)?;
   // A call holds the plugin's engine, and this waits for the main window.
   open_later(move || {
      if !crate::settings::open_page(page) {
         log::warn!("settings pages: Discord's settings did not open");
      }
   })
}

type Opening = Box<dyn FnOnce() + Send>;

/// What plugins asked to open and nothing opened yet.
struct Opener {
   running: bool,
   next:    Option<Opening>,
}

impl Opener {
   /// The next to open, or `None` once there is none, which ends the thread.
   fn take(&mut self) -> Option<Opening> {
      let next = self.next.take();
      self.running = next.is_some();
      next
   }
}

static OPENER: Mutex<Opener> = Mutex::new(Opener {
   running: false,
   next:    None,
});

/// Runs `open`, which waits for a window, off this thread. One runs at a time,
/// and only the last of those asked for meanwhile, whose page would cover the
/// others'.
pub fn open_later(open: impl FnOnce() + Send + 'static) -> Result<(), SurfaceError> {
   let mut opener = OPENER.lock().unwrap_or_else(PoisonError::into_inner);
   opener.next = Some(Box::new(open));
   if opener.running {
      return Ok(());
   }
   let spawned = std::thread::Builder::new()
      .name("sunbird-settings-open".to_owned())
      .spawn(|| {
         let next = || OPENER.lock().unwrap_or_else(PoisonError::into_inner).take();
         while let Some(open) = next() {
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(open)).is_err() {
               log::error!("settings pages: opening one panicked");
            }
         }
      });
   if let Err(err) = spawned {
      log::warn!("settings pages: no thread to open one: {err}");
      opener.next = None;
      return Err(SurfaceError::Failed);
   }
   opener.running = true;
   drop(opener);
   Ok(())
}

/// Tells `plugin` that its own settings page opened, or closed.
pub fn tell_own(plugin: &str, opened: bool) {
   let kind = if opened { OWN_OPENED } else { OWN_CLOSED };
   surfaces::tell(Surface::SettingsPages, kind, plugin, "{}".to_owned());
}

/// Starts `listener`'s events, refusing kinds this build does not hook.
pub fn listened(listener: &SurfaceListener) -> Result<(), SurfaceError> {
   match listener.kind.as_str() {
      PAGE_OPENED if crate::settings::has_sidebar_pages() => Ok(()),
      PAGE_OPENED => Err(SurfaceError::NotFoundInThisBuild),
      OWN_OPENED | OWN_CLOSED => Ok(()),
      header::PRESSED if header::ready() => Ok(()),
      other => Err(unhooked(Surface::SettingsPages, other)),
   }
}

/// Stops what [`listened`] started. Wasm plugins have no unload hook, so a
/// plugin's last `page-opened` listener going away takes its pages with it.
/// The buttons in the settings header go with `header-button-pressed`.
pub fn unlistened(listener: &SurfaceListener) {
   if !matches!(listener.kind.as_str(), PAGE_OPENED | header::PRESSED) {
      return;
   }
   let still_listening = surfaces::of(Surface::SettingsPages, &listener.kind)
      .iter()
      .any(|held| held.plugin == listener.plugin);
   if still_listening {
      return;
   }
   if listener.kind == header::PRESSED {
      header::remove_of(|plugin| plugin == listener.plugin);
      return;
   }
   let removed = {
      let mut pages = PAGES.lock().unwrap_or_else(PoisonError::into_inner);
      let before = pages.len();
      pages.retain(|page| page.plugin != listener.plugin);
      pages.len() != before
   };
   if removed {
      crate::settings::refresh();
   }
}

fn parse<'a, T: Deserialize<'a>>(args: &'a str) -> Result<T, SurfaceError> {
   serde_json::from_str(args).map_err(|err| {
      log::warn!("settings pages: bad arguments: {err}");
      SurfaceError::Invalid
   })
}

/// Checks an id or title: trimmed, not empty, at most `max` characters, no
/// control characters.
fn checked(text: &str, max: usize) -> Result<&str, SurfaceError> {
   let text = text.trim();
   if text.is_empty() || text.chars().count() > max || text.chars().any(char::is_control) {
      return Err(SurfaceError::Invalid);
   }
   Ok(text)
}

fn add_page(plugin: &str, new: &AddPage) -> Result<(), SurfaceError> {
   if !crate::settings::has_sidebar_pages() {
      return Err(SurfaceError::NotFoundInThisBuild);
   }
   let page = Page {
      plugin: plugin.to_owned(),
      id:     checked(&new.id, MAX_ID)?.to_owned(),
      title:  checked(&new.title, MAX_TITLE)?.to_owned(),
      icon:   new
         .icon
         .as_deref()
         .map(|icon| checked(icon, MAX_ICON).map(str::to_owned))
         .transpose()?,
      last:   new.last,
   };
   if let Some(icon) = page.icon.as_deref()
      && crate::context_menu::icon_id(icon).is_none()
   {
      log::warn!("settings pages: {plugin} asks for an icon this build has not, {icon}");
   }
   upsert(&mut PAGES.lock().unwrap_or_else(PoisonError::into_inner), page)?;
   crate::settings::refresh();
   Ok(())
}

/// Replaces the plugin's page with the same id in place, or adds it at its end
/// of the list while there is room.
fn upsert(pages: &mut Vec<Page>, page: Page) -> Result<(), SurfaceError> {
   if let Some(old) = pages
      .iter_mut()
      .find(|old| old.plugin == page.plugin && old.id == page.id)
   {
      *old = page;
      return Ok(());
   }
   if pages.len() >= MAX_PAGES {
      log::warn!("settings pages: {} already has {MAX_PAGES} pages", page.plugin);
      return Err(SurfaceError::Failed);
   }
   let at = if page.last {
      pages.len()
   } else {
      pages.partition_point(|other| !other.last)
   };
   pages.insert(at, page);
   Ok(())
}

fn remove_page(plugin: &str, id: &str) {
   let removed = {
      let mut pages = PAGES.lock().unwrap_or_else(PoisonError::into_inner);
      let before = pages.len();
      pages.retain(|page| !(page.plugin == plugin && page.id == id));
      pages.len() != before
   };
   if removed {
      crate::settings::refresh();
   }
}

/// Opens Cindercord's settings on its tab `tab` (id or title), for the
/// debug shell's `POST /ui/settings`.
pub fn open_tab(tab: &str) -> Result<(), SurfaceError> {
   open("", None, Some(tab))
}

/// Opens Cindercord's settings, on its tab `tab` when given, or on the plugin's
/// page `page`, which it is asked for with `page-opened`.
fn open(plugin: &str, page: Option<&str>, tab: Option<&str>) -> Result<(), SurfaceError> {
   let Some(id) = page else {
      if let Some(tab) = tab {
         let tab = crate::gpui::Tab::ALL
            .into_iter()
            .find(|t| {
               t.id() == tab
                  || t.id().strip_prefix("sunbird-") == Some(tab)
                  || t.title().eq_ignore_ascii_case(tab)
            })
            .ok_or(SurfaceError::Invalid)?;
         crate::gpui::select_tab(tab);
      }
      return if crate::settings::open_cindercord() {
         Ok(())
      } else {
         Err(SurfaceError::NotFoundInThisBuild)
      };
   };
   let page = PAGES
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .iter()
      .find(|page| page.plugin == plugin && page.id == id)
      .cloned()
      .ok_or(SurfaceError::Invalid)?;
   // A call holds the plugin's engine, so the event goes from another thread.
   std::thread::spawn(move || {
      if inside_row().as_deref() == Some(page.row_id().as_str()) {
         return;
      }
      // Without Settings the page opens over the window instead.
      if crate::settings::show_cindercord() {
         want(&page);
      }
      opened(&page);
   });
   Ok(())
}

/// Every page to push, oldest first, remembered by click slot.
pub fn shown() -> Vec<Page> {
   let pages = PAGES.lock().unwrap_or_else(PoisonError::into_inner).clone();
   (*SHOWN.lock().unwrap_or_else(PoisonError::into_inner)).clone_from(&pages);
   pages
}

/// Has the page `page`'s plugin opens next go in the settings pane.
fn want(page: &Page) {
   *WANTED.lock().unwrap_or_else(PoisonError::into_inner) = Some((page.clone(), Instant::now()));
}

/// The click of the row pushed in slot `slot`.
pub fn clicked(slot: usize) {
   let page = SHOWN
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .get(slot)
      .cloned();
   let Some(page) = page else {
      return;
   };
   if inside_row().as_deref() == Some(page.row_id().as_str()) {
      return;
   }
   want(&page);
   // The click runs on Discord's UI thread, which a JS listener may wait on.
   std::thread::spawn(move || opened(&page));
}

/// Takes the page `id` that `plugin` opens into the settings pane when a
/// click on its row asked for it, `false` to leave it to a modal.
pub fn claim(id: u64, plugin: &str, spec: impl FnOnce() -> PageModalSpec) -> bool {
   let wanted = WANTED
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .take_if(|(page, _)| page.plugin == plugin);
   let Some((page, _)) = wanted.filter(|(_, at)| at.elapsed() <= CLAIM_WINDOW) else {
      return false;
   };
   let still_listed = PAGES
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .contains(&page);
   if !still_listed || !crate::settings::open_inside() {
      return false;
   }
   let old = INSIDE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .replace(Inside {
         page,
         id,
         spec: spec(),
      });
   // The plugin opened this page in place of the old one, so the old one
   // goes without a `Dismissed` the plugin would take for the new one's.
   if let Some(old) = old.filter(|old| old.id != id) {
      crate::floating_panels::recycle_wasm(old.id);
   }
   crate::settings::refresh();
   true
}

pub fn holds(id: u64) -> bool {
   INSIDE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .is_some_and(|inside| inside.id == id)
}

/// Replaces what page `id` draws, `false` when the pane does not hold it.
pub fn update(id: u64, spec: impl FnOnce() -> PageModalSpec) -> bool {
   if !holds(id) {
      return false;
   }
   // Built outside the lock, which the settings render takes every frame.
   let spec = spec();
   if let Some(inside) = INSIDE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_mut()
      .filter(|inside| inside.id == id)
   {
      inside.spec = spec;
   }
   crate::settings::refresh();
   true
}

/// The plugin's own close of page `id`, `false` when the pane does not hold
/// it.
pub fn close(id: u64) -> bool {
   let taken = INSIDE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .take_if(|inside| inside.id == id)
      .is_some();
   if taken {
      crate::floating_panels::recycle_wasm(id);
      crate::settings::refresh();
   }
   taken
}

/// The settings pane moved on to another page: the plugin page in it closes
/// as its modal would. The event is queued, so a plugin's own call may end
/// here.
pub fn leave() {
   let taken = INSIDE.lock().unwrap_or_else(PoisonError::into_inner).take();
   if let Some(inside) = taken {
      crate::modal::drop_settings_menu();
      crate::floating_panels::recycle_wasm(inside.id);
      phoenix_runtime::wasm_page_event(inside.id, PageEvent::Dismissed);
   }
}

fn read_inside<T>(f: impl FnOnce(&Inside) -> T) -> Option<T> {
   INSIDE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .map(f)
}

/// The row of the page the pane holds, which the sidebar marks selected.
pub fn inside_row() -> Option<String> {
   read_inside(|inside| inside.page.row_id())
}

/// The sidebar title of the page the pane holds, which the header shows.
pub fn inside_title() -> Option<String> {
   read_inside(|inside| inside.page.title.clone())
}

pub fn inside_id() -> Option<u64> {
   read_inside(|inside| inside.id)
}

/// Runs `f` on the id and spec of the page the pane holds.
pub fn read_spec<R>(f: impl FnOnce(u64, &PageModalSpec) -> R) -> Option<R> {
   read_inside(|inside| f(inside.id, &inside.spec))
}

/// Draws the page the pane holds into `sret`, `false` when it holds none or
/// the page could not be drawn.
///
/// # Safety
///
/// Called during the settings section's render with its live `window` and
/// `app` pointers.
pub unsafe fn draw(sret: *mut RawAnyElement, window: *mut c_void, app: *mut c_void) -> bool {
   let Some((id, spec)) = read_inside(|inside| (inside.id, inside.spec.clone())) else {
      return false;
   };
   crate::modal::begin_panel_actions(id);
   let page = crate::modal::page_outside_modal(id);
   let width = crate::modal::BodyWidth::Fitted(INSIDE_WIDTH);
   // SAFETY: the render's live window and app, as the caller gives them.
   let body = unsafe { crate::modal::draw_page_body(&spec, page, width, window, app) };
   crate::modal::settle_settings_menu(page);
   let (Some(body), Some(mut outer), Some(mut column)) =
      (body, crate::gpui::v_stack(0.0), crate::gpui::v_stack(0.0))
   else {
      return false;
   };
   crate::gpui::style_div(&mut outer, |s| {
      s.length(s.at.size[0], crate::gpui::W_FULL);
      s.set(s.at.align_items, ALIGN_CENTER);
   });
   crate::gpui::style_div(&mut column, |s| {
      s.length(s.at.size[0], crate::gpui::W_FULL);
      s.length(s.at.max_size[0], crate::gpui::gpui_px(INSIDE_WIDTH));
      s.length(s.at.padding[0], crate::gpui::gpui_px(INSIDE_TOP));
   });
   if let Some(title) = crate::modal::page_title(&spec.title) {
      column = crate::gpui::push_div(column, title);
   }
   column = crate::gpui::push_div(column, body);
   outer = crate::gpui::push_div(outer, column);
   crate::gpui::write_any(outer, sret);
   true
}

/// Sends `page-opened` to the listeners of the plugin owning `page`.
fn opened(page: &Page) {
   let payload = serde_json::json!({ "id": page.id }).to_string();
   for listener in surfaces::of(Surface::SettingsPages, PAGE_OPENED) {
      if listener.plugin == page.plugin {
         surfaces::fire_event(&listener, &payload);
      }
   }
}

static NO_ANIMATION: crate::patch_hold::PatchHold =
   crate::patch_hold::PatchHold::new("settings animation");

/// Finds the `no-settings-animation` sites, from [`crate::prepare`]
/// ([`phoenix_sigs::locate::settings_pages::settings_animation`]).
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   header::install(ix);
   NO_ANIMATION.install(crate::located::get(
      "settings_pages::settings_animation",
      || phoenix_sigs::locate::settings_pages::settings_animation(ix),
   ));
}

pub fn acquire() -> bool {
   NO_ANIMATION.acquire()
}

pub fn release() {
   NO_ANIMATION.release();
}

#[cfg(test)]
mod tests {
   use super::*;

   fn page(plugin: &str, id: &str, title: &str) -> Page {
      Page {
         plugin: plugin.to_owned(),
         id:     id.to_owned(),
         title:  title.to_owned(),
         icon:   None,
         last:   false,
      }
   }

   #[test]
   fn pages_open_one_at_a_time_and_only_the_last_that_waited() {
      use std::sync::mpsc;
      let (opened, order) = mpsc::channel();
      let (go, wait) = mpsc::channel::<()>();
      let first = opened.clone();
      open_later(move || {
         first.send(1).unwrap();
         wait.recv().unwrap();
      })
      .unwrap();
      assert_eq!(order.recv(), Ok(1));
      for number in 2..5 {
         let opened = opened.clone();
         open_later(move || opened.send(number).unwrap()).unwrap();
      }
      drop(opened);
      go.send(()).unwrap();
      assert_eq!(order.iter().collect::<Vec<_>>(), [4]);
   }

   #[test]
   fn a_last_page_stays_below_the_others() {
      let last = Page {
         last: true,
         ..page("a", "x", "Updater")
      };
      let mut pages = Vec::new();
      upsert(&mut pages, last.clone()).unwrap();
      upsert(&mut pages, page("b", "x", "One")).unwrap();
      upsert(&mut pages, page("c", "x", "Two")).unwrap();
      assert_eq!(pages, [page("b", "x", "One"), page("c", "x", "Two"), last]);
   }

   #[test]
   fn a_page_names_its_icon_or_none() {
      let old: AddPage = parse(r#"{"id":"a","title":"A"}"#).unwrap();
      assert_eq!(old.icon, None);
      let new: AddPage = parse(r#"{"id":"a","title":"A","icon":"User"}"#).unwrap();
      assert_eq!(new.icon.as_deref(), Some("User"));
   }

   #[test]
   fn a_page_replaces_its_own_id_in_place() {
      let mut pages = vec![page("a", "x", "One"), page("b", "x", "Two")];
      upsert(&mut pages, page("a", "x", "Three")).unwrap();
      assert_eq!(pages, [page("a", "x", "Three"), page("b", "x", "Two")]);
   }

   #[test]
   fn pages_stop_at_the_slots() {
      let mut pages = (0..MAX_PAGES)
         .map(|n| page("a", &n.to_string(), "T"))
         .collect::<Vec<_>>();
      assert!(matches!(upsert(&mut pages, page("a", "new", "T")), Err(SurfaceError::Failed)));
      assert!(upsert(&mut pages, page("a", "0", "U")).is_ok());
   }

   #[test]
   fn titles_must_fit_the_sidebar() {
      assert_eq!(checked("  Blocked  ", MAX_TITLE).ok(), Some("Blocked"));
      assert!(checked("", MAX_TITLE).is_err());
      assert!(checked("a\nb", MAX_TITLE).is_err());
      assert!(checked(&"x".repeat(MAX_TITLE + 1), MAX_TITLE).is_err());
   }

   #[test]
   fn row_ids_keep_plugins_apart() {
      assert_ne!(page("a", "x", "T").row_id(), page("b", "x", "T").row_id());
   }

   #[test]
   fn a_plugin_page_gives_way_to_an_opened_tab() {
      let inside = Inside {
         page: page("a", "x", "T"),
         id:   u64::MAX,
         spec: PageModalSpec {
            title:    String::new(),
            sections: Vec::new(),
            frames:   Vec::new(),
         },
      };
      *INSIDE.lock().unwrap_or_else(PoisonError::into_inner) = Some(inside);
      assert!(inside_row().is_some());
      leave();
      assert_eq!(inside_row(), None);
   }

   fn setting(key: &str, control: Control) -> Setting {
      Setting {
         key: key.to_owned(),
         title: String::new(),
         description: None,
         control,
         multiline: false,
      }
   }

   #[test]
   fn a_field_is_off_while_another_setting_has_the_value() {
      let args = r##"{"fields":{"list":{"off_while":{"key":"always","is":true},
         "presets":["#1E1514","red","#abc","#ad94bb"],"restart":true}}}"##;
      let look = parse::<StyleFields>(args).unwrap().fields["list"].clone();
      assert!(look.off(&[setting("always", Control::Switch(true))]));
      assert!(!look.off(&[setting("always", Control::Switch(false))]));
      assert!(!look.off(&[setting("other", Control::Switch(true))]));
      assert_eq!(look.colors(), [0x1E_1514, 0xAD_94BB]);
      assert!(look.restart && !look.search && !look.warning && !look.hidden);
      assert!(!FieldLook::default().off(&[setting("always", Control::Switch(true))]));

      let by_text = FieldLook {
         off_while: Some(OffWhile {
            key: "mode".to_owned(),
            is:  "none".into(),
         }),
         ..FieldLook::default()
      };
      assert!(by_text.off(&[setting("mode", Control::Text("none".to_owned()))]));
      assert!(!by_text.off(&[setting("mode", Control::Text("some".to_owned()))]));

      let by_any = FieldLook {
         off_while: Some(OffWhile {
            key: "mode".to_owned(),
            is:  serde_json::json!(["hide", "show"]),
         }),
         ..FieldLook::default()
      };
      assert!(by_any.off(&[setting("mode", Control::Text("show".to_owned()))]));
      assert!(!by_any.off(&[setting("mode", Control::Text("collapse".to_owned()))]));
   }
}
