//! A browser-style bar of tabs and bookmarks under the title bar, for the
//! `menus` surface's `tab-bar` and `tab-menu` operations.
//!
//! The plugin owns what is on it and sends the whole bar on each change. This
//! draws it, keeps what only lasts while the pointer is there (hovering,
//! dragging, animations, the search box), and tells the plugin what was
//! pressed. [`placed`] makes room for it: Discord's body moves down by the
//! bar's height and its server rail back up, so the bar starts right of the
//! rail.

use std::{
   collections::HashMap,
   ffi::c_void,
   panic::{
      self,
      AssertUnwindSafe,
   },
   sync::{
      Mutex,
      MutexGuard,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicBool,
         Ordering,
      },
      mpsc,
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_runtime::{
   IconSpec,
   Surface,
   SurfaceError,
};
use serde::Deserialize;

use crate::{
   double_click,
   gpui::{
      self,
      RawAnyElement,
      RawDiv,
      RcFnVtbl,
      gpui_px,
      gpui_rems,
   },
   modal,
   popout::{
      self,
      token,
   },
   server_button::Row,
};

/// The operation that draws, changes or removes the bar, and the event its
/// presses arrive as.
pub const KIND: &str = "tab-bar";
/// The operation that opens a menu where the bar was last pressed.
pub const MENU: &str = "tab-menu";
/// What the bar's menus are named by, so their presses come back here.
const MENU_ID: &str = "tab-bar:";

const MAX_TABS: usize = 100;
const MAX_MARKS: usize = 200;
const MAX_ROWS: usize = 24;
const MAX_LABEL: usize = 100;
const MAX_ICONS: usize = 256;

/// The server rail's width, which the bar starts after.
const RAIL: f32 = 72.0;
const PAD: f32 = 4.0;
/// The row of bookmarks, and the line with its margins above it.
const MARKS: f32 = 30.0;
const LINE: f32 = 9.0;
/// The top line of Discord's own that a tab's row leaves room for.
const ROW_GAP: f32 = 1.0;

const CENTER: u8 = 4;
const WHITE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

const FRAME: Duration = Duration::from_millis(16);
const POLL: Duration = Duration::from_millis(150);
/// From a redraw to the look at the page it drew.
const SETTLE: Duration = Duration::from_millis(40);
/// How long the open page is taken for the same without asking the store.
const STALE: Duration = Duration::from_secs(1);
const ENTER: Duration = Duration::from_millis(300);
const LEAVE: Duration = Duration::from_millis(200);
const SPIN: Duration = Duration::from_millis(200);
const POP: Duration = Duration::from_millis(300);
const EXPAND: Duration = Duration::from_millis(400);
/// Between two swaps of a dragged tab.
const SWAP: Duration = Duration::from_millis(100);
const DRAG_START: f32 = 5.0;
/// An unscaled tab's width in pixels, which a drag of its edge scales.
const BASE_WIDTH: f32 = 192.0;

/// The free space at a tab's sides.
const SIDE: f32 = 6.0;
const DOTS: char = '\u{2026}';
/// How wide Discord's font draws the letters from the space to `~`, in
/// thousandths of its size.
const ADVANCES: [u16; 95] = [
   220, 234, 348, 634, 559, 704, 613, 178, 308, 308, 400, 490, 242, 408, 242, 438, 584, 356, 519,
   546, 556, 536, 535, 458, 528, 535, 242, 242, 490, 490, 490, 477, 905, 644, 612, 636, 658, 560,
   545, 670, 670, 242, 513, 605, 556, 838, 681, 684, 607, 684, 623, 556, 532, 668, 602, 816, 588,
   590, 551, 310, 438, 310, 450, 508, 265, 509, 553, 504, 553, 507, 337, 503, 538, 228, 228, 488,
   253, 812, 528, 530, 553, 553, 377, 452, 383, 528, 472, 702, 458, 470, 438, 347, 240, 347, 490,
];
const CLOSE: &str = "M17.3 18.7a1 1 0 0 0 1.4-1.4L13.42 12l5.3-5.3a1 1 0 0 0-1.42-1.4L12 \
                     10.58l-5.3-5.3a1 1 0 0 0-1.4 1.42L10.58 12l-5.3 5.3a1 1 0 1 0 1.42 1.4L12 \
                     13.42l5.3 5.3Z";
const PLUS: &str =
   "M13 6a1 1 0 1 0-2 0v5H6a1 1 0 1 0 0 2h5v5a1 1 0 1 0 2 0v-5h5a1 1 0 1 0 0-2h-5V6Z";
const FOLDER: &str = "M20 7H12L10.553 5.106C10.214 4.428 9.521 4 8.764 4H3C2.447 4 2 4.447 2 \
                      5V19C2 20.104 2.895 21 4 21H20C21.104 21 22 20.104 22 19V9C22 7.896 21.104 \
                      7 20 7Z";
const STAR: &str = "M10.81 2.86c.38-1.15 2-1.15 2.38 0l1.89 5.83h6.12c1.21 0 1.71 1.54.73 \
                    2.25l-4.95 3.6 1.9 5.82a1.25 1.25 0 0 1-1.93 1.4L12 18.16l-4.95 \
                    3.6c-.98.7-2.3-.25-1.92-1.4l1.89-5.82-4.95-3.6a1.25 1.25 0 0 1 \
                    .73-2.25h6.12l1.9-5.83Z";

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
struct Icon {
   /// A picture's address.
   url:     Option<String>,
   letters: Option<String>,
   /// SVG source, or the name of one of Discord's own icons.
   svg:     Option<String>,
   /// 0xRRGGBB for the SVG.
   color:   Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
struct Badge {
   text:    String,
   #[serde(default)]
   mention: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
struct Tab {
   id:      u32,
   label:   String,
   icon:    Icon,
   /// The channel's kind before its name, as [`Icon::svg`].
   kind:    Option<String>,
   compact: bool,
   number:  Option<u8>,
   badge:   Option<Badge>,
   typing:  bool,
   /// `online`, `idle`, `dnd` or `offline`, on the icon.
   status:  Option<String>,
   /// The tab for the page of running quests.
   quests:  bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
struct Mark {
   id:     u32,
   label:  String,
   icon:   Icon,
   /// Whether a folder is open; none for a bookmark.
   folder: Option<bool>,
   /// Drawn after its open folder.
   inside: bool,
   /// The place the client shows while no tab of its own is there.
   active: bool,
   badge:  Option<Badge>,
}

/// The whole bar as the plugin sends it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default)]
#[expect(
   clippy::struct_excessive_bools,
   reason = "each is a setting of its own"
)]
struct Bar {
   remove:          bool,
   /// Only asks for the names of Discord's icons.
   icons:           bool,
   tabs:            Vec<Tab>,
   selected:        Option<u32>,
   /// None hides the row.
   marks:           Option<Vec<Mark>>,
   /// Whether the open channel is a bookmark.
   starred:         bool,
   number_right:    bool,
   wider:           bool,
   /// Percent.
   width:           u16,
   height:          u16,
   /// The new-tab button right after the tabs, not at the far end.
   follow:          bool,
   handle:          bool,
   expand_selected: bool,
   expand_hover:    bool,
   bottom:          bool,
   /// How many of the number keys pick a tab.
   keys:            u8,
   /// The animations turned off.
   still:           Vec<String>,
}

impl Default for Bar {
   fn default() -> Self {
      Self {
         remove:          false,
         icons:           false,
         tabs:            Vec::new(),
         selected:        None,
         marks:           None,
         starred:         false,
         number_right:    false,
         wider:           false,
         width:           100,
         height:          100,
         follow:          true,
         handle:          true,
         expand_selected: true,
         expand_hover:    true,
         bottom:          false,
         keys:            0,
         still:           Vec::new(),
      }
   }
}

impl Bar {
   fn tall(&self) -> f32 {
      f32::from(self.height.clamp(50, 200)) / 100.0
   }

   fn wide(&self) -> f32 {
      f32::from(self.width.clamp(50, 200)) / 100.0
   }

   /// A tab's height: its content, padding and border.
   /// How wide a full tab's inside is.
   fn tab_rems(&self) -> f32 {
      (if self.wider { 16.0 } else { 12.0 }) * self.wide()
   }

   fn tab_height(&self) -> f32 {
      (38.0f32 + 12.0).mul_add(self.tall(), 2.0)
   }

   fn height(&self) -> f32 {
      let tabs = 2.0f32.mul_add(PAD, self.tab_height() + ROW_GAP);
      tabs
         + if self.marks.is_some() {
            LINE + MARKS
         } else {
            0.0
         }
   }

   fn moves(&self, what: &str) -> bool {
      !self.still.iter().any(|still| still == what)
   }
}

/// What a listener belongs to: the kind in the low byte, its place above.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
   Tab(usize),
   Close(usize),
   Handle(usize),
   Mark(usize),
   New,
   Star,
   Search,
   Marks,
   Bar,
}

impl Target {
   const fn data(self) -> usize {
      let (kind, at) = match self {
         Self::Tab(at) => (1, at),
         Self::Close(at) => (2, at),
         Self::Handle(at) => (3, at),
         Self::Mark(at) => (4, at),
         Self::New => (5, 0),
         Self::Star => (6, 0),
         Self::Search => (7, 0),
         Self::Marks => (8, 0),
         Self::Bar => (9, 0),
      };
      at << 8 | kind
   }

   const fn read(data: usize) -> Option<Self> {
      let at = data >> 8;
      Some(match data & 0xFF {
         1 => Self::Tab(at),
         2 => Self::Close(at),
         3 => Self::Handle(at),
         4 => Self::Mark(at),
         5 => Self::New,
         6 => Self::Star,
         7 => Self::Search,
         8 => Self::Marks,
         9 => Self::Bar,
         _ => return None,
      })
   }
}

/// What is dragged. Places change under a drag, so by its id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Held {
   Tab(u32),
   Mark(u32),
   /// A tab's right edge, which sets how wide all are.
   Edge,
}

/// How long the plugin gets to move a bookmark.
const MOVED: Duration = Duration::from_secs(1);

struct Drag {
   what:    Held,
   grab:    (f32, f32),
   active:  bool,
   swapped: Option<Instant>,
   over:    Option<Target>,
   /// The width setting a drag of a tab's edge began with.
   width:   u16,
   /// Whether the plugin still has to move a bookmark, whose IDs are places.
   waits:   bool,
}

struct Shown {
   plugin:   String,
   bar:      Bar,
   hovered:  Vec<(Target, Instant)>,
   pressed:  (f32, f32),
   drag:     Option<Drag>,
   born:     Vec<(u32, Instant)>,
   /// Tabs that just closed, with the place each had.
   leaving:  Vec<(usize, Tab, Instant)>,
   selected: Instant,
   search:   bool,
}

impl Shown {
   fn since(&self, target: Target) -> Option<Instant> {
      self
         .hovered
         .iter()
         .find(|(held, _)| *held == target)
         .map(|(_, since)| *since)
   }

   fn over(&self, target: Target) -> bool {
      self.since(target).is_some()
   }

   fn dragged(&self) -> Option<Held> {
      self
         .drag
         .as_ref()
         .filter(|drag| drag.active)
         .map(|drag| drag.what)
   }

   fn drops_on(&self, target: Target) -> bool {
      self
         .drag
         .as_ref()
         .is_some_and(|drag| drag.active && drag.over == Some(target))
   }
}

static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);
/// Whether a bar is up, for the paths every div takes.
static UP: AtomicBool = AtomicBool::new(false);
static DRAGGING: AtomicBool = AtomicBool::new(false);
static WATCHING: AtomicBool = AtomicBool::new(false);
/// When the running animations end, while a thread redraws for them.
static MOVING: Mutex<Option<Instant>> = Mutex::new(None);

fn shown() -> MutexGuard<'static, Option<Shown>> {
   SHOWN.lock().unwrap_or_else(PoisonError::into_inner)
}

fn ready() -> bool {
   crate::icons::ready()
      && modal::can_listen()
      && modal::supports_div_id()
      && gpui::supports_push_any()
      && crate::composer::buttons::ids_hooked()
}

/// Whether `plugin` hears the bar's presses.
pub fn heard(plugin: &str) -> bool {
   crate::surfaces::of(Surface::Menus, KIND)
      .iter()
      .any(|listener| listener.plugin == plugin)
}

/// Whether a tab or bookmark is being dragged.
pub fn dragging() -> bool {
   DRAGGING.load(Ordering::Relaxed)
}

/// Whether a bar is up, whose names are cut to the room they have at the
/// size text has now.
pub fn measures() -> bool {
   UP.load(Ordering::Acquire)
}

/// Runs the `tab-bar` operation for `plugin`.
pub fn set(plugin: &str, args: &str) -> Result<String, SurfaceError> {
   let mut bar = serde_json::from_str::<Bar>(args).map_err(|_| SurfaceError::Invalid)?;
   if bar.icons {
      return serde_json::to_string(crate::context_menu::mana_names())
         .map_err(|_| SurfaceError::Failed);
   }
   if bar.remove {
      forget(plugin);
      return Ok("null".to_owned());
   }
   if !ready() {
      return Err(crate::surfaces::unhooked(Surface::Menus, KIND));
   }
   if !heard(plugin) {
      return Err(SurfaceError::Invalid);
   }
   bar.tabs.truncate(MAX_TABS);
   if let Some(marks) = &mut bar.marks {
      marks.truncate(MAX_MARKS);
   }
   let now = Instant::now();
   let mut held = shown();
   // One bar: the first plugin's stays.
   if held.as_ref().is_some_and(|shown| shown.plugin != plugin) {
      return Err(SurfaceError::Refused);
   }
   let lasts = if let Some(shown) = held.as_mut() {
      if shown.bar == bar {
         return Ok("null".to_owned());
      }
      change(shown, bar, now)
   } else {
      *held = Some(Shown {
         plugin: plugin.to_owned(),
         bar,
         hovered: Vec::new(),
         pressed: (0.0, 0.0),
         drag: None,
         born: Vec::new(),
         leaving: Vec::new(),
         selected: now.checked_sub(POP).unwrap_or(now),
         search: false,
      });
      // A new plugin hears what is open at once.
      *open_page() = None;
      None
   };
   drop(held);
   if !UP.swap(true, Ordering::AcqRel) {
      crate::mana_theme::request_apply();
   }
   look();
   if let Some(lasts) = lasts {
      animate(lasts);
   }
   crate::accessories::invalidate_discord_windows();
   Ok("null".to_owned())
}

/// Puts `bar` in place of the one shown and says how long what that starts
/// moves for.
fn change(shown: &mut Shown, bar: Bar, now: Instant) -> Option<Duration> {
   let mut lasts = None;
   let order = |bar: &Bar| {
      let marks = bar.marks.iter().flatten();
      marks.map(|mark| mark.label.clone()).collect::<Vec<_>>()
   };
   // A badge can change before the bookmark moved.
   if let Some(drag) = shown.drag.as_mut()
      && order(&shown.bar) != order(&bar)
   {
      drag.waits = false;
   }
   let had = |tabs: &[Tab], id| tabs.iter().any(|tab| tab.id == id);
   shown.born.retain(|(_, at)| now.duration_since(*at) < ENTER);
   shown
      .leaving
      .retain(|(_, _, at)| now.duration_since(*at) < LEAVE);
   if bar.moves("enter-exit") {
      for tab in &bar.tabs {
         if !had(&shown.bar.tabs, tab.id) {
            shown.born.push((tab.id, now));
            lasts = Some(ENTER);
         }
      }
      for (at, tab) in shown.bar.tabs.iter().enumerate() {
         if !had(&bar.tabs, tab.id) {
            shown.leaving.push((at, tab.clone(), now));
            lasts = lasts.or(Some(LEAVE));
         }
      }
   }
   if bar.selected != shown.bar.selected {
      shown.selected = now;
      if bar.moves("icon-pop") {
         lasts = Some(POP);
      }
   }
   // Places moved, so what the pointer was on is told anew by its next move.
   if bar.tabs.len() != shown.bar.tabs.len() {
      shown.hovered.clear();
   }
   shown.bar = bar;
   lasts
}

/// Takes the bar of `plugin` away.
pub fn forget(plugin: &str) {
   let mut held = shown();
   if held.as_ref().is_none_or(|shown| shown.plugin != plugin) {
      return;
   }
   *held = None;
   UP.store(false, Ordering::Release);
   DRAGGING.store(false, Ordering::Release);
   drop(held);
   crate::mana_theme::request_apply();
   crate::accessories::invalidate_discord_windows();
}

#[derive(Deserialize)]
struct MenuArgs {
   id:   String,
   rows: Vec<Row>,
}

/// Runs the `tab-menu` operation for `plugin`: its menu where the bar was last
/// pressed.
pub fn menu(plugin: &str, args: &str) -> Result<String, SurfaceError> {
   let mut args = serde_json::from_str::<MenuArgs>(args).map_err(|_| SurfaceError::Invalid)?;
   if !popout::ready() {
      return Err(crate::surfaces::unhooked(Surface::Menus, MENU));
   }
   args.rows.truncate(MAX_ROWS);
   if args.rows.is_empty() {
      return Err(SurfaceError::Invalid);
   }
   let at = shown()
      .as_ref()
      .filter(|shown| shown.plugin == plugin)
      .map(|shown| shown.pressed)
      .ok_or(SurfaceError::Invalid)?;
   popout::open_rows(at, plugin, &format!("{MENU_ID}{}", args.id), args.rows);
   Ok("null".to_owned())
}

/// Tells `plugin` a row of its menu `id` was pressed. False when the menu is
/// not the bar's.
pub fn row_pressed(plugin: &str, id: &str, row: &str) -> bool {
   let Some(id) = id.strip_prefix(MENU_ID) else {
      return false;
   };
   tell(
      plugin,
      &serde_json::json!({ "what": "row", "id": id, "row": row }),
   );
   true
}

/// Makes room for the bar and puts it in, as `Div::id` names Discord's `id`.
///
/// # Safety
/// `out` is the live div `Div::id` just returned.
pub unsafe fn placed(id: &[u8], out: *mut RawDiv) {
   if !UP.load(Ordering::Acquire) || !matches!(id, b"app-body" | b"rail-nav") {
      return;
   }
   if id == b"app-body" {
      look();
   }
   let _ = panic::catch_unwind(AssertUnwindSafe(|| {
      let held = shown();
      let Some(shown) = held.as_ref() else { return };
      let height = shown.bar.height();
      let bottom = shown.bar.bottom;
      // With the servers in a row there is no rail beside the bar.
      let row = crate::rail_row::placement().is_some();
      let side = if bottom { 2 } else { 0 };
      if id == b"rail-nav" {
         drop(held);
         if !row {
            // SAFETY: the caller's.
            gpui::style_div(unsafe { &mut *out }, |s| {
               s.length(s.at.margin[side], gpui_px(-height));
            });
         }
         return;
      }
      let left = if row {
         0.0
      } else {
         RAIL + crate::folder_column::published_width()
      };
      let bar = draw(shown, left, height);
      drop(held);
      let Some(bar) = bar else { return };
      let grown = |mut body: RawDiv| {
         gpui::style_div(&mut body, |s| {
            s.length(s.at.padding[side], gpui_px(height));
         });
         gpui::push_div(body, bar)
      };
      // SAFETY: the caller's.
      unsafe { gpui::remake(out.cast(), grown) };
   }));
}

/// How far along something that began at `since` and takes `whole` is, slowing
/// down to its end.
fn eased(since: Instant, whole: Duration) -> f32 {
   let share = (since.elapsed().as_secs_f32() / whole.as_secs_f32()).min(1.0);
   (1.0 - share).mul_add(-(1.0 - share), 1.0)
}

fn draw(shown: &Shown, left: f32, height: f32) -> Option<RawDiv> {
   let bar = &shown.bar;
   let mut whole = gpui::raw_div()?;
   gpui::style_div(&mut whole, |s| {
      s.set(s.at.position, gpui::POSITION_ABSOLUTE);
      let side = if bar.bottom { 2 } else { 0 };
      s.length(s.at.inset[side], gpui_px(0.0));
      s.length(s.at.inset[1], gpui_px(0.0));
      s.length(s.at.inset[3], gpui_px(left));
      s.length(s.at.size[1], gpui_px(height));
      s.set(s.at.overflow_x, gpui::OVERFLOW_HIDDEN);
   });
   modal::set_div_id(&mut whole, "channel-tabs");
   listen(&mut whole, Target::Bar);
   whole = gpui::push_div(whole, tab_row(shown)?);
   if let Some(marks) = &bar.marks {
      let top = PAD + bar.tab_height() + ROW_GAP;
      let mut holder = across(top + PAD, 1.0)?;
      gpui::style_div(&mut holder, |s| {
         s.lengths(&[s.at.padding[1], s.at.padding[3]], gpui_px(0.0));
         s.set(s.at.justify_content, CENTER);
      });
      let mut line = gpui::raw_div()?;
      gpui::style_div(&mut line, |s| {
         s.length(s.at.size[0], gpui::fraction(0.98));
         s.length(s.at.size[1], gpui_px(1.0));
         s.solid_background(token("input-border-default", popout::Colors::now().border));
      });
      modal::set_div_id(&mut line, "channel-tabs-separator");
      whole = gpui::push_div(whole, gpui::push_div(holder, line));
      whole = gpui::push_div(whole, mark_row(shown, marks, top + LINE)?);
   }
   let mut edge = gpui::raw_div()?;
   gpui::style_div(&mut edge, |s| {
      s.set(s.at.position, gpui::POSITION_ABSOLUTE);
      s.lengths(&[s.at.inset[1], s.at.inset[2], s.at.inset[3]], gpui_px(0.0));
      s.length(s.at.size[1], gpui_px(1.0));
      s.solid_background(token("background-base-low", popout::Colors::now().border));
   });
   modal::set_div_id(&mut edge, "channel-tabs-edge");
   Some(gpui::push_div(whole, edge))
}

/// A row across the bar at `top`.
fn across(top: f32, height: f32) -> Option<RawDiv> {
   let mut row = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut row, |s| {
      s.set(s.at.position, gpui::POSITION_ABSOLUTE);
      s.length(s.at.inset[0], gpui_px(top));
      s.length(s.at.inset[1], gpui_px(PAD));
      s.length(s.at.inset[3], gpui_px(PAD));
      s.length(s.at.size[1], gpui_px(height));
      s.lengths(&[s.at.padding[1], s.at.padding[3]], gpui_px(4.0));
      s.set(s.at.align_items, CENTER);
   });
   Some(row)
}

/// A row that scrolls sideways where it runs out of room.
#[cfg_attr(
   not(all(windows, x86_desktop)),
   expect(clippy::unnecessary_wraps, reason = "scrolling can fail on Windows")
)]
fn scroller(row: RawDiv, id: &str) -> Option<RawDiv> {
   #[cfg(all(windows, x86_desktop))]
   {
      modal::scroll_sideways(row, id)
   }
   #[cfg(not(all(windows, x86_desktop)))]
   {
      let mut row = row;
      gpui::style_div(&mut row, |s| s.set(s.at.overflow_x, gpui::OVERFLOW_HIDDEN));
      modal::set_div_id(&mut row, id);
      Some(row)
   }
}

fn tab_row(shown: &Shown) -> Option<RawDiv> {
   let bar = &shown.bar;
   let row = across(PAD, bar.tab_height() + ROW_GAP)?;
   let mut tabs = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut tabs, |s| {
      s.length(s.at.size[1], gpui::W_FULL);
      s.length(s.at.min_size[0], gpui_px(0.0));
      s.set(s.at.align_items, CENTER);
      if !bar.follow {
         s.length(s.at.size[0], gpui::W_FULL);
      }
   });
   for at in 0..=bar.tabs.len() {
      let gone = |since: &Instant| since.elapsed() >= LEAVE;
      for (_, tab, since) in shown
         .leaving
         .iter()
         .filter(|(was, _, since)| *was == at && !gone(since))
      {
         tabs = gpui::push_div(tabs, tab_div(shown, None, tab, Some(*since))?);
      }
      if let Some(tab) = bar.tabs.get(at) {
         tabs = gpui::push_div(tabs, tab_div(shown, Some(at), tab, None)?);
      }
   }
   let row = gpui::push_div(row, scroller(tabs, "channel-tabs-scroller")?);
   let mut row = row;
   gpui::push_any(&mut row, &mut new_button(shown)?);
   Some(row)
}

fn new_button(shown: &Shown) -> Option<RawAnyElement> {
   let since = shown.since(Target::New);
   let mut cell = square(32.0, 36.0, 4.0)?;
   gpui::style_div(&mut cell, |s| {
      s.lengths(&[s.at.margin[1], s.at.margin[3]], gpui_px(4.0));
      let colors = popout::Colors::now();
      s.solid_background(if since.is_some() {
         colors.subtle
      } else {
         token("background-base-low", colors.subtle)
      });
   });
   gpui::style_div(&mut cell, |s| s.length(s.at.padding[2], gpui_px(2.5)));
   let turn = since
      .filter(|_| shown.bar.moves("plus-pulse"))
      .map_or(0.0, |since| 90.0 * eased(since, POP));
   let color = glyph(since.is_some());
   let mut icon = gpui::svg_any(turned(PLUS, turn)?, gpui_px(24.0), color)?;
   gpui::push_any(&mut cell, &mut icon);
   let id = if since.is_some() {
      "channel-tabs-new-hover"
   } else {
      "channel-tabs-new"
   };
   modal::set_div_id(&mut cell, id);
   listen(&mut cell, Target::New);
   gpui::div_any(cell)
}

/// The colour of the bar's own icons.
fn glyph(hovered: bool) -> [f32; 4] {
   let colors = popout::Colors::now();
   if hovered {
      token("interactive-icon-hover", colors.strong)
   } else {
      token("interactive-icon-default", colors.icon)
   }
}

/// A box that keeps its size, with what goes in it in its middle.
fn square(width: f32, height: f32, radius: f32) -> Option<RawDiv> {
   let mut cell = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut cell, |s| {
      s.length(s.at.size[0], gpui_px(width));
      s.length(s.at.size[1], gpui_px(height));
      s.lengths(&s.at.corner_radii, gpui_px(radius));
      s.float(s.at.flex_shrink, 0.0);
      s.set(s.at.justify_content, CENTER);
      s.set(s.at.align_items, CENTER);
   });
   gpui::pointing(&mut cell);
   Some(cell)
}

/// `tab` at place `at`, or one that closed at `gone`.
fn tab_div(shown: &Shown, at: Option<usize>, tab: &Tab, gone: Option<Instant>) -> Option<RawDiv> {
   let bar = &shown.bar;
   let chosen = at.is_some() && bar.selected == Some(tab.id);
   let hovered = at.and_then(|at| shown.since(Target::Tab(at)));
   let dragged = at.is_some() && shown.dragged() == Some(Held::Tab(tab.id));
   let colors = popout::Colors::now();
   let mut cell = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut cell, |s| {
      s.length(s.at.size[1], gpui_px(bar.tab_height()));
      // Room for the lift, which scrolling clips.
      s.length(s.at.margin[0], gpui_px(ROW_GAP));
      s.float(s.at.flex_shrink, 0.0);
      s.set(s.at.align_items, CENTER);
      s.lengths(&[s.at.margin[1], s.at.margin[3]], gpui_px(4.0));
      s.lengths(&[s.at.padding[1], s.at.padding[3]], gpui_px(8.0));
      s.lengths(&s.at.corner_radii, gpui_px(12.0));
      s.lengths(&s.at.border_widths, gpui_px(1.0));
      let lifted =
         chosen && bar.moves("selected-lift") || hovered.is_some() && !chosen && bar.moves("hover");
      if lifted {
         s.length(s.at.inset[0], gpui_px(-1.0));
      }
      if chosen {
         s.solid_background(token("background-base-low", colors.subtle));
         s.hsla(s.at.border_color, token("background-brand", colors.strong));
         s.length(s.at.border_widths[2], gpui_px(2.0));
      } else if hovered.is_some() {
         s.solid_background(token("background-surface-high", colors.hover));
         s.hsla(s.at.border_color, colors.border);
      } else {
         s.hsla(
            s.at.border_color,
            token("background-mod-muted", colors.border),
         );
      }
      let born = shown.born.iter().find(|(id, _)| *id == tab.id);
      if dragged {
         s.float(s.at.opacity, 0.5);
      } else if let Some(gone) = gone {
         s.float(s.at.opacity, 1.0 - eased(gone, LEAVE));
      } else if let Some((_, since)) = born {
         let share = eased(*since, ENTER);
         s.float(s.at.opacity, share);
         s.length(s.at.inset[3], gpui_px(20.0f32.mul_add(share, -20.0)));
      }
   });
   modal::set_div_id(&mut cell, match (chosen, hovered.is_some()) {
      (true, _) => "channel-tab-selected",
      (_, true) => "channel-tab-hover",
      _ => "channel-tab",
   });
   cell = gpui::push_div(cell, tab_inner(shown, at, tab, chosen, gone)?);
   if let Some(at) = at {
      if bar.handle && !tab.compact {
         cell = gpui::push_div(cell, handle(shown, at)?);
      }
      if shown.drops_on(Target::Tab(at)) && !dragged {
         cell = gpui::push_div(cell, drop_line()?);
      }
      gpui::pointing(&mut cell);
      listen(&mut cell, Target::Tab(at));
   }
   Some(cell)
}

/// The icon, name, badges and close button of a tab.
fn tab_inner(
   shown: &Shown,
   at: Option<usize>,
   tab: &Tab,
   chosen: bool,
   gone: Option<Instant>,
) -> Option<RawDiv> {
   let bar = &shown.bar;
   let hovered = at.and_then(|at| shown.since(Target::Tab(at)));
   // How much of a compact tab's name shows.
   let share = if !tab.compact || chosen && bar.expand_selected {
      1.0
   } else {
      hovered.filter(|_| bar.expand_hover).map_or(0.0, |since| {
         if bar.moves("compact") {
            eased(since, EXPAND)
         } else {
            1.0
         }
      })
   };
   let closes = at.is_some() && bar.tabs.len() > 1;
   let mut inner = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut inner, |s| {
      s.lengths(&s.at.gap, gpui_rems(0.5));
      s.set(s.at.align_items, CENTER);
      s.length(s.at.padding[1], gpui_px(right_space(tab, closes)));
      s.length(s.at.padding[3], gpui_px(SIDE));
      if tab.compact {
         s.length(s.at.min_size[0], gpui_rems(3.0 * bar.wide()));
      } else {
         let left = gone.map_or(1.0, |gone| 1.0 - eased(gone, LEAVE));
         s.length(s.at.size[0], gpui_rems(bar.tab_rems() * left));
         s.set(s.at.overflow_x, gpui::OVERFLOW_HIDDEN);
      }
   });
   let number = tab
      .number
      .filter(|_| !chosen && (!tab.compact || hovered.is_some()))
      .map(|number| number.to_string());
   if let Some(number) = number.as_ref().filter(|_| !bar.number_right) {
      inner = gpui::push_div(inner, pill(number, true, "channel-tab-number")?);
   }
   let pop = if chosen && bar.moves("icon-pop") {
      // Up to 15% larger halfway, and back.
      let share = (shown.selected.elapsed().as_secs_f32() / POP.as_secs_f32()).min(1.0);
      (share * std::f32::consts::PI).sin().mul_add(0.15, 1.0)
   } else {
      1.0
   };
   inner = gpui::push_div(inner, tab_icon(tab, pop)?);
   if let Some(kind) = &tab.kind
      && share > 0.0
   {
      let color = if chosen { WHITE } else { glyph(false) };
      let mut icon = gpui::svg_any(registered(kind)?, gpui_px(14.4), color)?;
      let mut cell = square(16.0, 16.0, 0.0)?;
      // A little right of its middle, and above it.
      gpui::style_div(&mut cell, |s| {
         s.length(s.at.padding[2], gpui_px(2.0));
         s.length(s.at.padding[3], gpui_px(2.0));
      });
      gpui::push_any(&mut cell, &mut icon);
      inner = gpui::push_div(inner, cell);
   }
   if share > 0.0 {
      let room = if tab.compact {
         200.0 * share
      } else {
         name_room(
            bar,
            tab,
            closes,
            number.as_deref(),
            crate::elements::at_zoom(16.0),
         )
      };
      inner = gpui::push_div(inner, name(&tab.label, room, tab.compact)?);
   }
   if let Some(badge) = &tab.badge {
      let id = if badge.mention {
         "channel-tab-mention"
      } else {
         "channel-tab-unread"
      };
      inner = gpui::push_div(inner, pill(&badge.text, badge.mention, id)?);
   }
   if tab.typing {
      inner = gpui::push_div(inner, typing()?);
   }
   if let Some(number) = number.as_ref().filter(|_| bar.number_right) {
      inner = gpui::push_div(inner, pill(number, true, "channel-tab-number")?);
   }
   if let Some(at) = at
      && closes
      && (!tab.compact || share > 0.0)
   {
      gpui::push_any(&mut inner, &mut close_button(shown, at, chosen)?);
   }
   Some(inner)
}

/// What stays free right of a tab's name and badges, with the close button in
/// it where the tab `closes`.
const fn right_space(tab: &Tab, closes: bool) -> f32 {
   match (tab.compact, closes) {
      (true, _) => SIDE,
      (false, true) => 54.0,
      (false, false) => 34.0,
   }
}

/// The width a full tab leaves its name, in pixels at `rem` pixels a rem.
fn name_room(bar: &Bar, tab: &Tab, closes: bool, number: Option<&str>, rem: f32) -> f32 {
   let gap = 0.5 * rem;
   let pills = number
      .into_iter()
      .chain(tab.badge.as_ref().map(|badge| badge.text.as_str()))
      .map(|text| (wide(text, 11.0) + 8.0).max(16.0) + gap)
      .sum::<f32>();
   let kind = tab.kind.as_ref().map_or(0.0, |_| 16.0 + gap);
   let dots = if tab.typing { 22.0 + gap } else { 0.0 };
   // The icon, its gap and the name's own margin.
   let icon = 1.625f32.mul_add(rem, gap);
   let taken = SIDE + right_space(tab, closes) + icon + kind + pills + dots;
   bar.tab_rems().mul_add(rem, -taken).max(0.0)
}

/// How wide Discord's font draws `text` at `size`. Letters past ASCII are
/// taken as average ones, and those of square scripts and emoji as squares.
pub fn wide(text: &str, size: f32) -> f32 {
   text
      .chars()
      .map(|letter| {
         let at = (letter as usize).checked_sub(0x20);
         let share = match at.and_then(|at| ADVANCES.get(at)) {
            Some(share) => f32::from(*share),
            None if letter >= '\u{2600}' => 1000.0,
            None if letter == DOTS => 702.0,
            None => 550.0,
         };
         share / 1000.0 * size
      })
      .sum()
}

/// `label` with dots for what does not fit in `room`.
pub fn cut(label: &str, size: f32, room: f32) -> String {
   if wide(label, size) <= room {
      return label.to_owned();
   }
   let mut left = room - wide("\u{2026}", size);
   let mut short = label
      .chars()
      .take_while(|letter| {
         left -= wide(letter.encode_utf8(&mut [0; 4]), size);
         left >= 0.0
      })
      .collect::<String>();
   short.push(DOTS);
   short
}

/// Text that ends in dots where `room` runs out, and is no wider where it is
/// `held` to that.
fn name(label: &str, room: f32, held: bool) -> Option<RawDiv> {
   let label = label.chars().take(MAX_LABEL).collect::<String>();
   let label = cut(&label, 16.0, room);
   let color = popout::Colors::now().muted;
   let mut name = popout::text_in(&label, 16.0, 400.0, color, false, gpui_px)?;
   gpui::style_div(&mut name, |s| {
      s.float(s.at.flex_shrink, 1.0);
      s.length(s.at.min_size[0], gpui_px(0.0));
      s.set(s.at.overflow_x, gpui::OVERFLOW_HIDDEN);
      s.length(s.at.margin[3], gpui_rems(0.125));
      s.length(s.at.padding[0], gpui_px(2.0));
      if held {
         s.length(s.at.max_size[0], gpui_px(room));
      }
   });
   Some(name)
}

/// A count in a round red or accent badge.
fn pill(text: &str, mention: bool, id: &str) -> Option<RawDiv> {
   let mut pill = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut pill, |s| {
      s.length(s.at.min_size[0], gpui_px(16.0));
      s.length(s.at.size[1], gpui_px(16.0));
      s.lengths(&[s.at.padding[1], s.at.padding[3]], gpui_px(4.0));
      s.lengths(&s.at.corner_radii, gpui_px(8.0));
      s.float(s.at.flex_shrink, 0.0);
      s.set(s.at.justify_content, CENTER);
      s.set(s.at.align_items, CENTER);
      let red = gpui::argb_to_hsla(0xFFDA_3E44);
      s.solid_background(if mention {
         token("badge-notification-background", red)
      } else {
         token("background-brand", red)
      });
   });
   modal::set_div_id(&mut pill, id);
   let text = text.chars().take(5).collect::<String>();
   let text = popout::text_in(&text, 11.0, 600.0, WHITE, false, gpui_px)?;
   Some(gpui::push_div(pill, text))
}

/// The three dots of someone typing.
fn typing() -> Option<RawDiv> {
   let mut dots = gpui::h_row(2.0, false)?;
   gpui::style_div(&mut dots, |s| {
      s.float(s.at.flex_shrink, 0.0);
      s.set(s.at.align_items, CENTER);
   });
   let color = popout::Colors::now().strong;
   for opacity in [1.0, 0.7, 0.4] {
      let mut dot = gpui::raw_div()?;
      gpui::style_div(&mut dot, |s| {
         s.lengths(&s.at.size, gpui_px(6.0));
         s.lengths(&s.at.corner_radii, gpui_px(3.0));
         s.solid_background(color);
         s.float(s.at.opacity, opacity);
      });
      dots = gpui::push_div(dots, dot);
   }
   Some(dots)
}

fn tab_icon(tab: &Tab, pop: f32) -> Option<RawDiv> {
   let size = gpui_rems(1.5 * pop);
   let mut cell = icon(&tab.icon, size, gpui_rems(0.75 * pop), 12.0)?;
   if let Some(status) = &tab.status {
      let color = match status.as_str() {
         "online" => token("status-online", gpui::argb_to_hsla(0xFF43_A25A)),
         "idle" => token("status-idle", gpui::argb_to_hsla(0xFFCA_9654)),
         "dnd" => token("status-dnd", gpui::argb_to_hsla(0xFFD8_3A42)),
         _ => token("status-offline", gpui::argb_to_hsla(0xFF82_838B)),
      };
      let mut dot = gpui::raw_div()?;
      gpui::style_div(&mut dot, |s| {
         s.set(s.at.position, gpui::POSITION_ABSOLUTE);
         s.lengths(&[s.at.inset[1], s.at.inset[2]], gpui_px(-1.0));
         s.lengths(&s.at.size, gpui_px(9.0));
         s.lengths(&s.at.corner_radii, gpui_px(4.5));
         s.solid_background(color);
      });
      cell = gpui::push_div(cell, dot);
   }
   Some(cell)
}

/// An icon in a square of `size`.
fn icon(icon: &Icon, size: u64, radius: u64, letters: f32) -> Option<RawDiv> {
   let mut cell = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut cell, |s| {
      s.lengths(&s.at.size, size);
      s.float(s.at.flex_shrink, 0.0);
      s.set(s.at.justify_content, CENTER);
      s.set(s.at.align_items, CENTER);
   });
   if let Some(url) = &icon.url {
      // Layout is handed no app; newer builds make a picture with one.
      let mut picture = gpui::with_app(gpui::known_app(), || {
         gpui::image_sized(url, size, size, radius)
      })?;
      gpui::push_any(&mut cell, &mut picture);
   } else if let Some(svg) = &icon.svg {
      let color = icon
         .color
         .map_or_else(|| glyph(false), |rgb| gpui::argb_to_hsla(0xFF00_0000 | rgb));
      let mut drawn = gpui::svg_any(registered(svg)?, size, color)?;
      gpui::push_any(&mut cell, &mut drawn);
   } else if let Some(text) = &icon.letters {
      let colors = popout::Colors::now();
      gpui::style_div(&mut cell, |s| {
         s.lengths(&s.at.corner_radii, radius);
         s.solid_background(token("background-base-lowest", colors.subtle));
         s.set(s.at.overflow_x, gpui::OVERFLOW_HIDDEN);
      });
      let text = text.chars().take(4).collect::<String>();
      cell = gpui::push_div(
         cell,
         popout::text_in(&text, letters, 600.0, colors.text, false, gpui_px)?,
      );
   }
   Some(cell)
}

/// The asset path of a plugin's SVG or of Discord's own icon of that name.
/// Assets stay for good, so only so many; what no longer fits shows a puzzle
/// piece.
pub fn registered(svg: &str) -> Option<&'static str> {
   own_icon(svg).or_else(|| {
      static TOLD: AtomicBool = AtomicBool::new(false);
      if !TOLD.swap(true, Ordering::Relaxed) {
         log::warn!("an icon of the tab bar can't be drawn");
      }
      crate::icons::path(&IconSpec::Mana("PuzzlePiecePlus".to_owned()))
   })
}

fn own_icon(svg: &str) -> Option<&'static str> {
   static ICONS: Mutex<Option<HashMap<String, &'static str>>> = Mutex::new(None);
   if !svg.trim_start().starts_with('<') {
      return crate::icons::path(&IconSpec::Mana(svg.to_owned()));
   }
   let mut held = ICONS.lock().unwrap_or_else(PoisonError::into_inner);
   let icons = held.get_or_insert_default();
   if let Some(path) = icons.get(svg) {
      return Some(path);
   }
   if icons.len() >= MAX_ICONS {
      return None;
   }
   let path = crate::icons::register(svg)?;
   icons.insert(svg.to_owned(), path);
   drop(held);
   Some(path)
}

/// `path` turned by `degrees`, in steps, as nothing turns a drawn box.
fn turned(path: &str, degrees: f32) -> Option<&'static str> {
   let degrees = (degrees / 10.0).round() * 10.0;
   registered(&format!(
      r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path transform="rotate({degrees} 12 12)" d="{path}"/></svg>"#
   ))
}

fn close_button(shown: &Shown, at: usize, chosen: bool) -> Option<RawAnyElement> {
   let since = shown.since(Target::Close(at));
   let compact = shown.bar.tabs.get(at).is_some_and(|tab| tab.compact);
   let mut cell = square(16.0, 16.0, 8.0)?;
   gpui::style_div(&mut cell, |s| {
      if !compact {
         s.set(s.at.position, gpui::POSITION_ABSOLUTE);
         s.length(s.at.inset[1], gpui_px(6.0));
         s.length(s.at.inset[0], gpui_px(7.0));
      }
      if since.is_some() {
         s.solid_background(if chosen {
            [0.0, 0.0, 1.0, 0.15]
         } else {
            popout::Colors::now().subtle
         });
      }
   });
   let turn = since
      .filter(|_| shown.bar.moves("close-rotation"))
      .map_or(0.0, |since| 90.0 * eased(since, SPIN));
   let color = if chosen { WHITE } else { glyph(false) };
   let mut icon = gpui::svg_any(turned(CLOSE, turn)?, gpui_px(16.0), color)?;
   gpui::push_any(&mut cell, &mut icon);
   modal::set_div_id(&mut cell, "channel-tab-close");
   listen(&mut cell, Target::Close(at));
   gpui::div_any(cell)
}

/// A tab's right edge, seen while the pointer is on the tab.
fn handle(shown: &Shown, at: usize) -> Option<RawDiv> {
   let opacity = if shown.over(Target::Handle(at)) {
      0.7
   } else if shown.over(Target::Tab(at)) {
      0.3
   } else {
      0.0
   };
   let mut edge = gpui::raw_div()?;
   gpui::style_div(&mut edge, |s| {
      s.set(s.at.position, gpui::POSITION_ABSOLUTE);
      s.lengths(&[s.at.inset[0], s.at.inset[1], s.at.inset[2]], gpui_px(0.0));
      s.length(s.at.size[0], gpui_px(6.0));
      s.lengths(&[s.at.corner_radii[1], s.at.corner_radii[2]], gpui_px(11.0));
      s.solid_background(token("background-brand", popout::Colors::now().strong));
      s.float(s.at.opacity, opacity);
   });
   modal::set_div_id(&mut edge, "channel-tab-handle");
   gpui::pointing(&mut edge);
   listen(&mut edge, Target::Handle(at));
   Some(edge)
}

/// The mark before the tab a dragged one goes to.
fn drop_line() -> Option<RawDiv> {
   let mut line = gpui::raw_div()?;
   gpui::style_div(&mut line, |s| {
      s.set(s.at.position, gpui::POSITION_ABSOLUTE);
      s.lengths(&[s.at.inset[0], s.at.inset[2]], gpui_px(0.0));
      s.length(s.at.inset[3], gpui_px(-4.0));
      s.length(s.at.size[0], gpui_px(3.0));
      s.lengths(&s.at.corner_radii, gpui_px(1.5));
      s.solid_background(token("background-brand", popout::Colors::now().strong));
   });
   Some(line)
}

/// The bookmarks, then the search and the star at the far end.
fn mark_row(shown: &Shown, marks: &[Mark], top: f32) -> Option<RawDiv> {
   let mut row = across(top, MARKS)?;
   modal::set_div_id(&mut row, "channel-tabs-bookmarks");
   listen(&mut row, Target::Marks);
   let mut list = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut list, |s| {
      s.length(s.at.size[0], gpui::W_FULL);
      s.length(s.at.size[1], gpui::W_FULL);
      s.length(s.at.min_size[0], gpui_px(0.0));
      s.set(s.at.align_items, CENTER);
   });
   let field = shown.search.then(modal::bookmark_field).flatten();
   let wanted = field
      .as_ref()
      .map_or_default(|field| field.text.trim().to_lowercase());
   if marks.is_empty() {
      let mut none = popout::text_in(
         "You have no bookmarks. You can add an open tab or hide this by right clicking it",
         12.0,
         400.0,
         popout::Colors::now().muted,
         false,
         gpui_px,
      )?;
      gpui::style_div(&mut none, |s| {
         s.length(s.at.margin[3], gpui_px(13.0));
         s.length(s.at.padding[0], gpui_px(7.0));
      });
      list = gpui::push_div(list, none);
   }
   for (at, mark) in marks.iter().enumerate() {
      if wanted.is_empty() || mark.label.to_lowercase().contains(&wanted) {
         list = gpui::push_div(list, mark_div(shown, at, mark)?);
      }
   }
   row = gpui::push_div(row, scroller(list, "channel-tabs-marks-scroller")?);
   if let Some(field) = field {
      row = gpui::push_div(row, search_box(field)?);
   } else {
      gpui::push_any(&mut row, &mut search_button(shown)?);
   }
   gpui::push_any(&mut row, &mut star(shown)?);
   Some(row)
}

fn mark_div(shown: &Shown, at: usize, mark: &Mark) -> Option<RawDiv> {
   let hovered = shown.over(Target::Mark(at));
   let colors = popout::Colors::now();
   let mut cell = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut cell, |s| {
      s.length(
         s.at.max_size[0],
         gpui_rems(if shown.bar.wider { 12.0 } else { 8.0 }),
      );
      s.float(s.at.flex_shrink, 0.0);
      s.set(s.at.align_items, CENTER);
      s.lengths(&[s.at.padding[0], s.at.padding[2]], gpui_px(2.5));
      s.lengths(&[s.at.padding[1], s.at.padding[3]], gpui_px(8.0));
      s.lengths(&s.at.corner_radii, gpui_px(4.0));
      if mark.folder.is_some() {
         s.lengths(&[s.at.margin[1], s.at.margin[3]], gpui_px(4.0));
      }
      if mark.active {
         let brand = token("background-brand", colors.strong);
         s.lengths(&s.at.border_widths, gpui_px(1.0));
         s.hsla(s.at.border_color, brand);
         s.solid_background([brand[0], brand[1], brand[2], brand[3] * 0.15]);
      } else if hovered || shown.drops_on(Target::Mark(at)) {
         s.solid_background(colors.subtle);
      }
      if shown.dragged() == Some(Held::Mark(mark.id)) {
         s.float(s.at.opacity, 0.5);
      }
   });
   modal::set_div_id(
      &mut cell,
      if hovered {
         "channel-bookmark-hover"
      } else {
         "channel-bookmark"
      },
   );
   if mark.inside {
      let mut arrow = gpui::svg_any(turned("M10 17l5-5-5-5z", 0.0)?, gpui_px(12.0), glyph(false))?;
      gpui::push_any(&mut cell, &mut arrow);
   }
   let mut picture = mark.icon.clone();
   if mark.folder.is_some() && picture.svg.is_none() {
      picture.svg = Some(format!(
         r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="{FOLDER}"/></svg>"#
      ));
   }
   cell = gpui::push_div(cell, icon(&picture, gpui_rems(1.0), gpui_rems(0.5), 8.0)?);
   let label = mark.label.chars().take(MAX_LABEL).collect::<String>();
   let mut text = popout::text_in(&label, 14.0, 400.0, colors.muted, false, gpui_px)?;
   gpui::style_div(&mut text, |s| {
      s.float(s.at.flex_shrink, 1.0);
      s.length(s.at.min_size[0], gpui_px(0.0));
      s.set(s.at.overflow_x, gpui::OVERFLOW_HIDDEN);
      s.lengths(&[s.at.margin[1], s.at.margin[3]], gpui_rems(0.25));
   });
   cell = gpui::push_div(cell, text);
   if let Some(badge) = &mark.badge {
      let id = if badge.mention {
         "channel-tab-mention"
      } else {
         "channel-tab-unread"
      };
      cell = gpui::push_div(cell, pill(&badge.text, badge.mention, id)?);
   }
   if let Some(open) = mark.folder {
      let path = if open {
         "M7 10l5 5 5-5z"
      } else {
         "M10 17l5-5-5-5z"
      };
      let mut arrow = gpui::svg_any(turned(path, 0.0)?, gpui_px(12.0), glyph(false))?;
      gpui::push_any(&mut cell, &mut arrow);
   }
   gpui::pointing(&mut cell);
   listen(&mut cell, Target::Mark(at));
   Some(cell)
}

fn search_box(field: modal::PageField) -> Option<RawDiv> {
   let mut shell = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut shell, |s| {
      s.length(s.at.size[0], gpui_px(160.0));
      s.float(s.at.flex_shrink, 0.0);
      s.set(s.at.align_items, CENTER);
      s.length(s.at.margin[1], gpui_px(6.0));
   });
   let mut element = field.element;
   gpui::push_any(&mut shell, &mut element);
   listen(&mut shell, Target::Search);
   Some(shell)
}

fn search_button(shown: &Shown) -> Option<RawAnyElement> {
   const LENS: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2"><circle cx="11" cy="11" r="6.5"/><path d="m16 16 4 4" stroke-linecap="round"/></svg>"##;
   let hovered = shown.over(Target::Search);
   let mut cell = square(28.0, 28.0, 8.0)?;
   gpui::style_div(&mut cell, |s| {
      s.length(s.at.margin[1], gpui_px(6.0));
      if hovered {
         s.solid_background(popout::Colors::now().subtle);
      }
   });
   let color = if hovered {
      glyph(true)
   } else {
      popout::Colors::now().muted
   };
   let mut icon = gpui::svg_any(registered(LENS)?, gpui_px(16.0), color)?;
   gpui::push_any(&mut cell, &mut icon);
   listen(&mut cell, Target::Search);
   tipped(cell, "channel-tabs-search", "Search bookmarks")
}

fn star(shown: &Shown) -> Option<RawAnyElement> {
   let hovered = shown.over(Target::Star);
   let starred = shown.bar.starred;
   let mut cell = square(36.0, 30.0, 4.0)?;
   // It sits a little above the middle.
   gpui::style_div(&mut cell, |s| s.length(s.at.padding[2], gpui_px(2.5)));
   let svg = if starred {
      format!(
         r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="{STAR}"/></svg>"#
      )
   } else {
      format!(
         r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="none" stroke="#fff" stroke-width="1.5" d="{STAR}"/></svg>"##
      )
   };
   let colors = popout::Colors::now();
   let color = if starred {
      token("background-brand", colors.strong)
   } else if hovered {
      glyph(true)
   } else {
      colors.muted
   };
   let mut icon = gpui::svg_any(registered(&svg)?, gpui_px(24.0), color)?;
   gpui::push_any(&mut cell, &mut icon);
   listen(&mut cell, Target::Star);
   let (id, tip) = if starred {
      ("channel-tabs-star-checked", "Remove from Bookmarks")
   } else {
      ("channel-tabs-star", "Add to Bookmarks")
   };
   tipped(cell, id, tip)
}

/// `cell` named `id`, telling what it does on its left.
fn tipped(mut cell: RawDiv, id: &str, tip: &str) -> Option<RawAnyElement> {
   const LEFT: u8 = 2;
   if crate::hover_bar::has_tooltips() {
      return crate::hover_bar::with_tooltip_at(cell, id, tip, LEFT);
   }
   modal::set_div_id(&mut cell, id);
   gpui::div_any(cell)
}

static PRESS_VTBL: RcFnVtbl = RcFnVtbl::zst(press as *const c_void);
static MOVE_VTBL: RcFnVtbl = RcFnVtbl::zst(moved as *const c_void);

/// Hears presses on `div`, and the pointer over it, for `target`.
fn listen(div: &mut RawDiv, target: Target) {
   let data = std::ptr::without_provenance_mut::<u8>(target.data());
   modal::listen_mouse_down(div, data, &PRESS_VTBL);
   if matches!(target, Target::Bar) {
      return;
   }
   let (Some(moves), Some(interactivity)) = (popout::moves(), modal::interactivity(div)) else {
      return;
   };
   // SAFETY: the offset is the listener `Vec` of this div's own interactivity.
   let listeners = unsafe { interactivity.add(moves.listeners) };
   if !gpui::holds_listeners(listeners) {
      return;
   }
   // SAFETY: a live listener `Vec`, and a zero-sized closure whose data
   // pointer GPUI never reads or frees.
   unsafe {
      gpui::push_listener(
         moves.push,
         listeners.cast::<c_void>(),
         data,
         &raw const MOVE_VTBL,
      );
   }
}

/// Rust ABI like the `Fn::call` slot it fills, see `modal::scrim_press`.
unsafe fn press(
   data: *const u8,
   event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   app: *mut u8,
) {
   let _ = panic::catch_unwind(AssertUnwindSafe(|| {
      if phase != modal::PHASE_BUBBLE || !modal::hovered(hitbox, window) {
         return;
      }
      let Some(target) = Target::read(data.addr()) else {
         return;
      };
      let button = if double_click::right_press(event.cast()) {
         Button::Right
      } else if double_click::primary_press(event.cast()) {
         Button::Left
      } else {
         Button::Middle
      };
      let at = double_click::press_position(event.cast()).unwrap_or_default();
      if target == Target::Search && button == Button::Left {
         let open = shown().as_ref().is_some_and(|shown| shown.search);
         if open {
            // The box takes its own presses.
            return;
         }
         // SAFETY: GPUI hands mouse listeners the live window and app.
         if !unsafe { modal::open_bookmark_field(app.cast(), window.cast_mut()) } {
            return;
         }
      }
      // SAFETY: GPUI hands mouse listeners the live `&mut App`.
      unsafe { modal::stop_propagation(app) };
      pressed(target, button, at);
   }));
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Button {
   Left,
   Middle,
   Right,
}

fn pressed(target: Target, button: Button, at: (f32, f32)) {
   let mut held = shown();
   let Some(shown) = held.as_mut() else { return };
   // A drag let go of with no move since ends here.
   let ended = dropped(shown);
   shown.pressed = at;
   let said = said(&shown.bar, target, button);
   if button == Button::Left {
      let what = match target {
         Target::Tab(tab) => shown.bar.tabs.get(tab).map(|tab| Held::Tab(tab.id)),
         Target::Mark(mark) => {
            shown
               .bar
               .marks
               .as_ref()
               .and_then(|marks| marks.get(mark))
               .map(|mark| Held::Mark(mark.id))
         },
         Target::Handle(_) => Some(Held::Edge),
         _ => None,
      };
      shown.drag = what.map(|what| {
         Drag {
            what,
            grab: at,
            active: false,
            swapped: None,
            over: None,
            width: shown.bar.width,
            waits: false,
         }
      });
      if target == Target::Search {
         shown.search = true;
      } else if shown.search && modal::bookmark_field().is_none_or(|field| field.text.is_empty()) {
         shown.search = false;
      }
   }
   let plugin = shown.plugin.clone();
   drop(held);
   for said in ended.into_iter().chain(said) {
      tell(&plugin, &said);
   }
   crate::accessories::invalidate_discord_windows();
}

/// What the plugin is told of a press, if anything.
fn said(bar: &Bar, target: Target, button: Button) -> Option<serde_json::Value> {
   let name = match button {
      Button::Left => "left",
      Button::Middle => "middle",
      Button::Right => "right",
   };
   let tab = |at: usize| bar.tabs.get(at).map(|tab| tab.id);
   Some(match (target, button) {
      (Target::Close(at), Button::Left) => serde_json::json!({ "what": "close", "id": tab(at)? }),
      (Target::Tab(at) | Target::Close(at) | Target::Handle(at), Button::Right)
      | (Target::Tab(at), _) => {
         serde_json::json!({ "what": "tab", "id": tab(at)?, "button": name })
      },
      (Target::Mark(at), _) => {
         let mark = bar.marks.as_ref()?.get(at)?;
         serde_json::json!({ "what": "mark", "id": mark.id, "button": name })
      },
      (Target::New, Button::Left) => serde_json::json!({ "what": "new" }),
      (Target::Star, Button::Left) => serde_json::json!({ "what": "star" }),
      (_, Button::Right) => serde_json::json!({ "what": "bar" }),
      _ => return None,
   })
}

/// Hears the pointer for every target, over it or not. Rust ABI like
/// [`press`].
unsafe fn moved(
   data: *const u8,
   event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   _app: *mut u8,
) {
   let _ = panic::catch_unwind(AssertUnwindSafe(|| {
      if phase != modal::PHASE_CAPTURE {
         return;
      }
      let (Some(target), Some(moves)) = (Target::read(data.addr()), popout::moves()) else {
         return;
      };
      // SAFETY: a live `MouseMoveEvent` and `Hitbox`, read at their offsets.
      let (at, button, bounds) = unsafe {
         (
            event
               .add(moves.position)
               .cast::<[f32; 2]>()
               .read_unaligned(),
            event.add(moves.pressed_button).read(),
            popout::bounds(hitbox),
         )
      };
      let Some(bounds) = bounds else { return };
      let on = modal::hovered(hitbox, window);
      let left = moves.left.is_none_or(|left| left == button);
      follow(target, at.into(), left, on.then_some(bounds));
   }));
}

/// Takes in where the pointer is: `over` holds the target's bounds while it is
/// on it.
fn follow(target: Target, at: (f32, f32), left: bool, over: Option<[f32; 4]>) {
   let now = Instant::now();
   let mut held = shown();
   let Some(shown) = held.as_mut() else { return };
   let mut changed = false;
   let was = shown.over(target);
   if over.is_some() && !was {
      shown.hovered.push((target, now));
      changed = true;
   } else if over.is_none() && was {
      shown.hovered.retain(|(held, _)| *held != target);
      changed = true;
   }
   let mut told = None;
   if shown.drag.is_some() {
      if left {
         let (moved, says) = drag(shown, target, at, over, now);
         changed |= moved;
         told = says;
      } else {
         told = dropped(shown);
         changed = true;
      }
   }
   DRAGGING.store(shown.dragged().is_some(), Ordering::Release);
   let plugin = shown.plugin.clone();
   drop(held);
   if let Some(told) = told {
      tell(&plugin, &told);
   }
   if !changed {
      return;
   }
   if over.is_some() && !was {
      watch();
      if matches!(target, Target::Tab(_) | Target::New | Target::Close(_)) {
         animate(EXPAND);
      }
   }
   modal::force_redraw();
}

/// Carries the drag on with the pointer at `at`: whether it shows, and what
/// the plugin is told.
fn drag(
   shown: &mut Shown,
   target: Target,
   at: (f32, f32),
   over: Option<[f32; 4]>,
   now: Instant,
) -> (bool, Option<serde_json::Value>) {
   let Some(drag) = shown.drag.as_mut() else {
      return (false, None);
   };
   let mut changed = !drag.active;
   if changed {
      if (at.0 - drag.grab.0).hypot(at.1 - drag.grab.1) < DRAG_START {
         return (false, None);
      }
      drag.active = true;
   }
   if drag.what == Held::Edge {
      let width = resized(drag.width, at.0 - drag.grab.0);
      changed |= width != shown.bar.width;
      shown.bar.width = width;
      return (changed, None);
   }
   let Some(bounds) = over else {
      if drag.over == Some(target) {
         drag.over = None;
         changed = true;
      }
      return (changed, None);
   };
   // The row under a bookmark hears the pointer too, and must not take over.
   let covers = target == Target::Marks && matches!(drag.over, Some(Target::Mark(_)));
   if drag.over != Some(target) && !covers && drops(&shown.bar, drag.what, target) {
      drag.over = Some(target);
      changed = true;
   }
   let pause = if drag.waits { MOVED } else { SWAP };
   if drag
      .swapped
      .is_some_and(|last| now.duration_since(last) < pause)
   {
      return (changed, None);
   }
   let what = drag.what;
   let Some((from, to)) = swap(&shown.bar, what, target, at.0, bounds) else {
      return (changed, None);
   };
   drag.swapped = Some(now);
   drag.waits = false;
   let told = match what {
      Held::Tab(id) => {
         let into = shown.bar.tabs[to].id;
         let tab = shown.bar.tabs.remove(from);
         shown.bar.tabs.insert(to, tab);
         serde_json::json!({ "what": "move-tab", "id": id, "to": into })
      },
      Held::Mark(id) => {
         let into = shown
            .bar
            .marks
            .as_ref()
            .and_then(|marks| marks.get(to))
            .map(|mark| mark.id);
         if let Some(into) = into {
            drag.what = Held::Mark(into);
            drag.waits = true;
         }
         serde_json::json!({ "what": "move-mark", "id": id, "to": into })
      },
      Held::Edge => return (changed, None),
   };
   (true, Some(told))
}

/// The width setting after its edge moved by `by`.
fn resized(from: u16, by: f32) -> u16 {
   let percent = (by / BASE_WIDTH).mul_add(100.0, f32::from(from)).round();
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_sign_loss,
      reason = "between 50 and 200"
   )]
   let percent = percent.clamp(50.0, 200.0) as u16;
   percent
}

/// Whether letting go of `what` over `target` does something.
fn drops(bar: &Bar, what: Held, target: Target) -> bool {
   match (what, target) {
      (Held::Tab(_), Target::Tab(_) | Target::Marks) => true,
      (_, Target::Mark(at)) => {
         bar.marks
            .as_ref()
            .and_then(|marks| marks.get(at))
            .is_some_and(|mark| mark.folder.is_some() && what != Held::Mark(mark.id))
      },
      (Held::Mark(id), Target::Marks) => {
         bar.marks
            .iter()
            .flatten()
            .any(|mark| mark.id == id && mark.inside)
      },
      _ => false,
   }
}

/// The places `what` goes from and to with the pointer at `x` over `target`:
/// once past the middle, and a little more so two do not trade back and forth.
fn swap(bar: &Bar, what: Held, target: Target, x: f32, bounds: [f32; 4]) -> Option<(usize, usize)> {
   let (from, to) = match (what, target) {
      (Held::Tab(id), Target::Tab(to)) => {
         let to = (to < bar.tabs.len()).then_some(to)?;
         (bar.tabs.iter().position(|tab| tab.id == id)?, to)
      },
      (Held::Mark(id), Target::Mark(to)) => {
         let marks = bar.marks.as_ref()?;
         let from = marks.iter().position(|mark| mark.id == id)?;
         let over = marks.get(to)?;
         // Into a folder by letting go; out of one the same way.
         let folder = over.folder.is_some() && marks[from].folder.is_none();
         if folder || over.inside || marks[from].inside {
            return None;
         }
         (from, to)
      },
      _ => return None,
   };
   let share = (x - bounds[0]) / bounds[2].max(1.0);
   let past = if to > from {
      share > 0.55
   } else {
      share < 0.45
   };
   (from != to && past).then_some((from, to))
}

/// Ends the drag and says what letting go there does.
fn dropped(shown: &mut Shown) -> Option<serde_json::Value> {
   let drag = shown.drag.take().filter(|drag| drag.active)?;
   let folder = |at: usize| shown.bar.marks.as_ref()?.get(at).map(|mark| mark.id);
   let into = match drag.over {
      Some(Target::Mark(at)) => folder(at),
      _ => None,
   };
   match drag.what {
      Held::Edge => Some(serde_json::json!({ "what": "width", "width": shown.bar.width })),
      Held::Tab(id) if matches!(drag.over, Some(Target::Mark(_) | Target::Marks)) => {
         Some(serde_json::json!({ "what": "tab-to-mark", "id": id, "folder": into }))
      },
      Held::Mark(id) if drag.over.is_some() => {
         Some(serde_json::json!({ "what": "mark-to-folder", "id": id, "folder": into }))
      },
      _ => None,
   }
}

/// Lets go of everything once the pointer leaves the window, which sends no
/// move.
fn watch() {
   // Nothing tells there where the pointer is.
   if cfg!(target_os = "macos") {
      return;
   }
   if WATCHING.swap(true, Ordering::AcqRel) {
      return;
   }
   let spawned = std::thread::Builder::new()
      .name("tab-bar-hover".to_owned())
      .spawn(|| {
         loop {
            std::thread::sleep(POLL);
            let inside = phoenix_ui_desktop::pointer_in_window().is_some();
            let mut held = shown();
            let Some(shown) = held.as_mut() else { break };
            if !inside {
               shown.hovered.clear();
            }
            let idle = shown.hovered.is_empty();
            drop(held);
            if idle {
               break;
            }
         }
         WATCHING.store(false, Ordering::Release);
         modal::force_redraw();
      });
   if spawned.is_err() {
      WATCHING.store(false, Ordering::Release);
   }
}

/// Redraws every frame for `lasts`.
fn animate(lasts: Duration) {
   let moving = || MOVING.lock().unwrap_or_else(PoisonError::into_inner);
   // One more frame, so the last one drawn is the rest.
   let ends = Instant::now() + lasts + FRAME;
   {
      let mut held = moving();
      if let Some(old) = *held {
         *held = Some(old.max(ends));
         return;
      }
      *held = Some(ends);
   }
   let spawned = std::thread::Builder::new()
      .name("tab-bar-animation".to_owned())
      .spawn(move || {
         loop {
            std::thread::sleep(FRAME);
            let mut held = moving();
            let done = held.is_none_or(|ends| Instant::now() >= ends);
            if done {
               *held = None;
            }
            drop(held);
            if done {
               break;
            }
            modal::force_redraw();
         }
         modal::force_redraw();
      });
   if spawned.is_err() {
      *moving() = None;
   }
}

/// What was open when it was last looked at.
struct Page {
   title:   String,
   drawn:   Option<u64>,
   channel: Option<String>,
   guild:   Option<String>,
   me:      Option<String>,
   at:      Instant,
}

fn open_page() -> MutexGuard<'static, Option<Page>> {
   static OPEN: Mutex<Option<Page>> = Mutex::new(None);
   OPEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Discord redrew, so another page may be open: has it looked at soon, on a
/// thread of its own.
fn look() {
   static ASKED: AtomicBool = AtomicBool::new(false);
   static WORKER: OnceLock<Option<mpsc::Sender<()>>> = OnceLock::new();
   if ASKED.swap(true, Ordering::AcqRel) {
      return;
   }
   let worker = WORKER.get_or_init(|| {
      let (sender, waiting) = mpsc::channel::<()>();
      std::thread::Builder::new()
         .name("tab-bar-page".to_owned())
         .spawn(move || {
            for () in waiting {
               std::thread::sleep(SETTLE);
               ASKED.store(false, Ordering::Release);
               see_page();
               // The store can be a moment behind what is drawn.
               std::thread::sleep(SETTLE * 4);
               see_page();
            }
         })
         .ok()
         .map(|_| sender)
   });
   if let Some(worker) = worker {
      let _ = worker.send(());
   }
}

/// Tells the bar's plugin what is open when that changed.
fn see_page() {
   let Some(plugin) = shown().as_ref().map(|shown| shown.plugin.clone()) else {
      return;
   };
   #[cfg(windows)]
   let title = crate::bridge::window::title();
   #[cfg(not(windows))]
   let title = String::new();
   let drawn = crate::composer::input::drawn_channel();
   let fresh = open_page()
      .as_ref()
      .is_some_and(|page| page.title == title && page.drawn == drawn && page.at.elapsed() < STALE);
   if fresh {
      return;
   }
   let Some(here) = phoenix_runtime::platform().map(phoenix_runtime::Platform::here) else {
      return;
   };
   let mut held = open_page();
   let same = held.as_ref().is_some_and(|page| {
      page.title == title
         && page.channel == here.channel
         && page.guild == here.guild
         && page.me == here.me
   });
   let said = serde_json::json!({
      "what": "open",
      "channel": here.channel,
      "guild": here.guild,
      "title": title,
   });
   *held = Some(Page {
      title,
      drawn,
      channel: here.channel,
      guild: here.guild,
      me: here.me,
      at: Instant::now(),
   });
   drop(held);
   if !same {
      tell(&plugin, &said);
   }
}

/// A number key pressed outside a text box, which picks the tab at its place.
/// ARM Windows and Linux go without it: nothing there tells whether a text box
/// has the focus, and the key must still type into one.
#[cfg(any(x86_desktop, target_os = "macos"))]
pub fn digit(key: &str) {
   if !UP.load(Ordering::Acquire) {
      return;
   }
   let Ok(number @ 1..=9) = key.parse::<u8>() else {
      return;
   };
   if crate::gpui_actions::typing() {
      return;
   }
   let held = shown();
   let picked = held
      .as_ref()
      .filter(|shown| number <= shown.bar.keys)
      .and_then(|shown| {
         let tab = shown.bar.tabs.get(usize::from(number) - 1)?;
         Some((shown.plugin.clone(), tab.id))
      });
   drop(held);
   if let Some((plugin, tab)) = picked {
      tell(
         &plugin,
         &serde_json::json!({"what": "tab", "id": tab, "button": "left"}),
      );
   }
}

/// Hands `said` to `plugin`, in order and off this thread.
fn tell(plugin: &str, said: &serde_json::Value) {
   static WORKER: OnceLock<Option<mpsc::Sender<(String, String)>>> = OnceLock::new();
   let worker = WORKER.get_or_init(|| {
      let (sender, waiting) = mpsc::channel::<(String, String)>();
      std::thread::Builder::new()
         .name("tab-bar-events".to_owned())
         .spawn(move || {
            for (plugin, payload) in waiting {
               for listener in crate::surfaces::of(Surface::Menus, KIND) {
                  if listener.plugin == plugin {
                     crate::surfaces::fire_event(&listener, &payload);
                  }
               }
            }
         })
         .ok()
         .map(|_| sender)
   });
   if let Some(worker) = worker {
      let _ = worker.send((plugin.to_owned(), said.to_string()));
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   fn bar(args: &str) -> Bar {
      serde_json::from_str(args).unwrap()
   }

   #[test]
   fn the_bar_is_as_tall_as_in_equicord() {
      let mut bar = bar(r#"{"tabs":[{"id":1,"label":"general"}],"marks":[]}"#);
      assert!((bar.height() - 100.0).abs() < 0.01);
      bar.marks = None;
      assert!((bar.height() - 61.0).abs() < 0.01);
   }

   #[test]
   fn a_target_survives_its_data_pointer() {
      for target in [
         Target::Tab(0),
         Target::Close(7),
         Target::Mark(199),
         Target::Star,
         Target::Bar,
      ] {
         assert_eq!(Target::read(target.data()), Some(target));
         assert_ne!(target.data(), 0);
      }
      assert_eq!(Target::read(0), None);
   }

   #[test]
   fn a_dragged_tab_trades_places_past_the_middle() {
      let bar = bar(r#"{"tabs":[{"id":4},{"id":9},{"id":2}]}"#);
      let bounds = [100.0, 0.0, 200.0, 50.0];
      let over = |x| swap(&bar, Held::Tab(4), Target::Tab(1), x, bounds);
      assert_eq!(over(190.0), None);
      assert_eq!(over(220.0), Some((0, 1)));
      assert_eq!(
         swap(&bar, Held::Tab(2), Target::Tab(1), 180.0, bounds),
         Some((2, 1))
      );
      assert_eq!(
         swap(&bar, Held::Tab(9), Target::Tab(1), 280.0, bounds),
         None
      );
   }

   #[test]
   fn a_bookmark_goes_into_a_folder_and_out_on_the_row() {
      let bar = bar(r#"{"marks":[{"id":1,"folder":true},{"id":2,"inside":true},{"id":3}]}"#);
      assert!(drops(&bar, Held::Mark(3), Target::Mark(0)));
      assert!(!drops(&bar, Held::Mark(1), Target::Mark(0)));
      assert!(drops(&bar, Held::Mark(2), Target::Marks));
      assert!(!drops(&bar, Held::Mark(3), Target::Marks));
      assert_eq!(
         swap(&bar, Held::Mark(3), Target::Mark(0), 0.0, [
            0.0, 0.0, 9.0, 9.0
         ]),
         None
      );
   }

   #[test]
   fn a_long_name_ends_in_dots() {
      assert_eq!(cut("general", 16.0, 200.0), "general");
      assert_eq!(cut("saved-code", 16.0, 60.0), "saved-\u{2026}");
      assert_eq!(cut("saved-code", 16.0, 0.0), "\u{2026}");
      assert!((wide("saved-code", 16.0) - 79.92).abs() < 0.1);
   }

   #[test]
   fn an_edge_sets_the_width_within_its_limits() {
      assert_eq!(resized(100, 96.0), 150);
      assert_eq!(resized(100, -500.0), 50);
      assert_eq!(resized(100, 900.0), 200);
   }
}
