//! A small popout beside what was pressed on a profile, opened by the
//! `profile` surface's `popout` operation: a role's members next to its pill,
//! or a member's permissions under the button after the pills.
//!
//! It goes where the last press on a profile's role or roles button was, turns
//! to the other side when it does not fit, and stays inside the window. A
//! press anywhere else, Escape, or a press on one of its members closes it.

use std::{
   ffi::c_void,
   sync::{
      Arc,
      Mutex,
      OnceLock,
      PoisonError,
   },
};

use phoenix_runtime::{
   Surface,
   SurfaceError,
};
use phoenix_sigs::locate::scroll::MouseMove;
use serde::Deserialize;

use crate::{
   elements::at_zoom,
   gpui::{
      self,
      RawAnyElement,
      RawDiv,
      RcFnVtbl,
      zoomed,
   },
};

const MAX_ROWS: usize = 100;
const MAX_PILLS: usize = 80;
const MAX_BUTTONS: usize = 4;
const MAX_TEXT: usize = 100;
const MAX_LIST: f32 = 260.0;
const MAX_HEIGHT: f32 = 350.0;
const PADDING: f32 = 12.0;
const HEADER: f32 = 20.0;
const HEADER_GAP: f32 = 8.0;
const ROW: f32 = 32.0;
const PILL: f32 = 24.0;
const PILL_GAP: f32 = 4.0;
const BUTTON: f32 = 24.0;
const MENU_WIDTH: f32 = 188.0;
const MENU_MAX: f32 = 320.0;
const MENU_PADDING: f32 = 8.0;
const MENU_ROW: f32 = 34.0;
/// The room of a line between groups of rows.
const MENU_LINE: f32 = 17.0;
/// Between a menu and its submenu.
const SUB_GAP: f32 = 4.0;
/// Discord's small chevron, pointing right.
const CARET: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><g transform="rotate(-90 12 12)"><path d="M5.3 9.3a1 1 0 0 1 1.4 0l5.3 5.29 5.3-5.3a1 1 0 1 1 1.4 1.42l-6 6a1 1 0 0 1-1.4 0l-6-6a1 1 0 0 1 0-1.42Z"/></g></svg>"#;
/// Between the popout and what it opened from, and the window's edge.
const GAP: f32 = 8.0;
/// `WhiteSpace::Nowrap` and `Overflow::Hidden`.
const WHITE_SPACE_NOWRAP: u8 = 1;
const OVERFLOW_HIDDEN: u8 = 2;
const MEDIUM: f32 = 500.0;
const SEMIBOLD: f32 = 600.0;

static OPEN: Mutex<Option<Open>> = Mutex::new(None);
static ANCHOR: Mutex<Option<Anchor>> = Mutex::new(None);
/// What the press being handled closed, which keeps a second press on the
/// same pill from opening it again.
static CLOSED: Mutex<Option<[f32; 4]>> = Mutex::new(None);
static MOVES: OnceLock<MouseMove> = OnceLock::new();
/// The card's bounds as the last mouse move measured them.
static CARD: Mutex<Option<[f32; 4]>> = Mutex::new(None);
/// Where the press [`shield_press`] moved was, for [`unshield_press`].
static MOVED: Mutex<Option<(f32, f32)>> = Mutex::new(None);

static OUTSIDE_VTBL: RcFnVtbl = RcFnVtbl::zst(outside_press as *const c_void);
static MEMBER_VTBL: RcFnVtbl = RcFnVtbl::zst(member_press as *const c_void);
static COPY_VTBL: RcFnVtbl = RcFnVtbl::zst(copy_press as *const c_void);
static ROW_VTBL: RcFnVtbl = RcFnVtbl::zst(row_press as *const c_void);
static BUTTON_VTBL: RcFnVtbl = RcFnVtbl::zst(button_press as *const c_void);
static SHIELD_VTBL: RcFnVtbl = RcFnVtbl::zst(shield_press as *const c_void);
static UNSHIELD_VTBL: RcFnVtbl = RcFnVtbl::zst(unshield_press as *const c_void);
static CARD_MOVE_VTBL: RcFnVtbl = RcFnVtbl::zst(card_move as *const c_void);
static ROW_MOVE_VTBL: RcFnVtbl = RcFnVtbl::zst(row_move as *const c_void);
/// Where the pointer was over the open menu's rows.
static POINTER: Mutex<Option<(f32, f32)>> = Mutex::new(None);

/// What was pressed: where it is in the window, as left, top, width and
/// height, and whose profile it is on.
#[derive(Clone, Copy)]
struct Anchor {
   at:   [f32; 4],
   user: u64,
}

struct Open {
   anchor:       Anchor,
   spec:         Spec,
   /// Discord's profile popout draws it over itself, and closes with it.
   over_profile: bool,
}

#[derive(Clone, Deserialize)]
struct Spec {
   id:    String,
   /// Opens it at the last press. Without it, only a popout already open under
   /// `id` changes.
   #[serde(default)]
   open:  bool,
   #[serde(default = "default_width")]
   width: f32,
   #[serde(default)]
   side:  Side,
   title: Title,
   #[serde(default)]
   rows:  Vec<Row>,
   #[serde(default)]
   pills: Vec<Pill>,
   /// A muted line in place of the list, such as "Loading members...".
   #[serde(default)]
   note:  Option<String>,
   /// A muted line under the list, such as "and 12 more".
   #[serde(default)]
   more:  Option<String>,
   /// A right-click menu's rows, in place of everything above.
   #[serde(skip)]
   menu:  Option<Menu>,
}

#[derive(Clone)]
enum Menu {
   /// One row, which copies its value.
   Copy(CopyRow),
   Rows(ButtonMenu),
}

/// The menu of a plugin's button in the server list.
#[derive(Clone)]
struct ButtonMenu {
   plugin: String,
   button: String,
   rows:   Vec<crate::server_button::Row>,
   sub:    Option<Submenu>,
}

/// The open submenu of a menu.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Submenu {
   /// The place of the row it belongs to.
   row: usize,
   /// Where it is drawn.
   at:  [f32; 4],
}

impl ButtonMenu {
   /// Whether a profile's button opened it, so the profile popout draws it.
   fn on_profile(&self) -> bool {
      self.button.starts_with(crate::profile::MENU_ID)
   }

   /// Where the open submenu is drawn.
   fn sub_at(&self) -> Option<[f32; 4]> {
      self.sub.map(|sub| sub.at)
   }
}

#[derive(Clone)]
struct CopyRow {
   label: &'static str,
   value: String,
}

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Side {
   #[default]
   Right,
   Below,
}

#[derive(Clone, Deserialize)]
struct Title {
   text:    String,
   /// 0xRRGGBB, a round dot before the text.
   #[serde(default)]
   dot:     Option<u32>,
   #[serde(default)]
   count:   Option<String>,
   #[serde(default)]
   buttons: Vec<HeaderButton>,
}

#[derive(Clone, Deserialize)]
struct HeaderButton {
   id:      String,
   /// SVG source, a URL or a Mana icon name.
   icon:    String,
   #[serde(default)]
   tooltip: Option<String>,
   /// Whether a press closes the popout.
   #[serde(default)]
   closes:  bool,
}

#[derive(Clone, Deserialize)]
struct Row {
   user:  String,
   image: String,
   label: String,
}

#[derive(Clone, Deserialize)]
struct Pill {
   label:   String,
   #[serde(default)]
   color:   Option<u32>,
   #[serde(default)]
   tooltip: Option<String>,
}

const fn default_width() -> f32 {
   250.0
}

/// Finds where a listener's hitbox keeps its bounds, without which nothing
/// opens, as there is no telling where the press was.
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   match crate::located::get("scroll::mouse_move", || {
      phoenix_sigs::locate::scroll::mouse_move(ix)
   }) {
      Ok(moves) => {
         let _ = MOVES.set(moves);
      },
      Err(err) => log::warn!("profile popouts: {err}"),
   }
}

/// Whether a popout can open on this build.
pub fn ready() -> bool {
   MOVES.get().is_some() && crate::modal::can_listen()
}

/// Remembers the press on `hitbox`, on `user`'s profile, as where the next
/// popout goes. False when this press closed the popout it had opened, so the
/// press should do nothing more.
///
/// # Safety
/// `hitbox` is the live `&Hitbox` GPUI handed a mouse listener.
pub unsafe fn pressed_at(hitbox: *const c_void, user: u64) -> bool {
   // SAFETY: the caller's contract.
   let Some(at) = (unsafe { bounds(hitbox) }) else {
      return true;
   };
   *ANCHOR.lock().unwrap_or_else(PoisonError::into_inner) = Some(Anchor { at, user });
   CLOSED.lock().unwrap_or_else(PoisonError::into_inner).take() != Some(at)
}

/// # Safety
/// `hitbox` is the live `&Hitbox` GPUI handed a mouse listener.
pub unsafe fn bounds(hitbox: *const c_void) -> Option<[f32; 4]> {
   let moves = MOVES.get()?;
   // SAFETY: the hitbox's `bounds` is an origin then a size, two `f32` each,
   // at the offset `sigs` decoded.
   let bounds = unsafe {
      hitbox
         .cast::<u8>()
         .add(moves.hitbox_bounds)
         .cast::<[f32; 4]>()
         .read_unaligned()
   };
   bounds.iter().all(|side| side.is_finite()).then_some(bounds)
}

/// What a mouse-move listener needs, once found.
pub fn moves() -> Option<&'static MouseMove> {
   MOVES.get()
}

/// Runs the `popout` operation.
pub fn call(args: &str) -> Result<String, SurfaceError> {
   let spec = parse(args)?;
   if !ready() {
      return Err(crate::surfaces::unhooked(Surface::Profile, "popout"));
   }
   let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
   if let Some(open) = open.as_mut()
      && open.spec.id == spec.id
   {
      open.spec = spec;
   } else if spec.open {
      let anchor = *ANCHOR.lock().unwrap_or_else(PoisonError::into_inner);
      let Some(anchor) = anchor else {
         return Ok("null".to_owned());
      };
      *open = Some(Open {
         anchor,
         spec,
         over_profile: false,
      });
   } else {
      return Ok("null".to_owned());
   }
   drop(open);
   crate::modal::refresh_overlays();
   Ok("null".to_owned())
}

fn parse(args: &str) -> Result<Spec, SurfaceError> {
   let mut spec = serde_json::from_str::<Spec>(args).map_err(|_| SurfaceError::Invalid)?;
   if spec.id.is_empty() || !spec.width.is_finite() {
      return Err(SurfaceError::Invalid);
   }
   spec.width = spec.width.clamp(120.0, 600.0);
   spec.rows.truncate(MAX_ROWS);
   spec.pills.truncate(MAX_PILLS);
   spec.title.buttons.truncate(MAX_BUTTONS);
   Ok(spec)
}

/// Opens a right-click menu at `at` whose row copies `value`.
pub fn open_menu(at: (f32, f32), label: &'static str, value: &str) {
   let row = CopyRow {
      label,
      value: value.to_owned(),
   };
   show_menu(at, MENU_WIDTH, Menu::Copy(row));
}

/// Opens the menu of `plugin`'s server list button `button` at `at`, or gives
/// the one already open these rows.
pub fn open_rows(at: (f32, f32), plugin: &str, button: &str, rows: Vec<crate::server_button::Row>) {
   let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
   if let Some(Open {
      spec: Spec {
         menu: Some(Menu::Rows(shown)),
         ..
      },
      ..
   }) = open.as_mut()
      && shown.plugin == plugin
      && shown.button == button
   {
      shown.sub = shown
         .sub
         .filter(|sub| rows.get(sub.row).is_some_and(|row| !row.children.is_empty()));
      shown.rows = rows;
      drop(open);
      crate::modal::refresh_overlays();
      return;
   }
   drop(open);
   *POINTER.lock().unwrap_or_else(PoisonError::into_inner) = None;
   let width = rows_width(&rows);
   let menu = ButtonMenu {
      plugin: plugin.to_owned(),
      button: button.to_owned(),
      rows,
      sub: None,
   };
   show_menu(at, width, Menu::Rows(menu));
}

/// How wide a menu of `rows` is.
fn rows_width(rows: &[crate::server_button::Row]) -> f32 {
   // The menu's and the row's own padding, and the gap before an icon.
   let around = 2.0f32.mul_add(MENU_PADDING, 28.0);
   rows
      .iter()
      .map(|row| {
         let marks = u8::from(row.icon.is_some() || row.checked.is_some())
            + u8::from(!row.children.is_empty());
         // Medium weight letters are a little wider than the measured ones.
         crate::tab_bar::wide(&row.label, 14.0)
            .mul_add(1.05, f32::from(marks).mul_add(18.0, around))
      })
      .fold(0.0, f32::max)
      .clamp(MENU_WIDTH, MENU_MAX)
}

/// How tall a menu of `rows` is.
fn rows_height(rows: &[crate::server_button::Row]) -> f32 {
   let count = |count: usize| f32::from(u16::try_from(count).unwrap_or(u16::MAX));
   let lines = rows.iter().skip(1).filter(|row| row.line).count();
   2.0f32.mul_add(MENU_PADDING, count(rows.len()).mul_add(MENU_ROW, count(lines) * MENU_LINE))
}

/// Where the submenu of `rows` goes beside its row at `row`: right of the
/// menu, left of it where the window ends, its first row level with its own.
fn sub_corner(
   [left, top, width, _]: [f32; 4],
   rows: &[crate::server_button::Row],
   window: Option<(f32, f32)>,
) -> [f32; 4] {
   let (wide, mut tall) = (rows_width(rows), rows_height(rows));
   // Past the menu's padding and border, and the gap between the two.
   let out = MENU_PADDING + SUB_GAP;
   let (mut x, mut y) = (left + width + out, top - MENU_PADDING);
   if let Some((right, bottom)) = window {
      let before = left - out - wide;
      if x + wide + GAP > right && before >= GAP {
         x = before;
      }
      tall = tall.min(2.0f32.mul_add(-GAP, bottom));
      x = x.min(right - wide - GAP).max(GAP);
      y = y.min(bottom - tall - GAP).max(GAP);
   }
   [x, y, wide, tall]
}

fn show_menu(at: (f32, f32), width: f32, menu: Menu) {
   *OPEN.lock().unwrap_or_else(PoisonError::into_inner) = Some(Open {
      anchor:       Anchor {
         at:   [at.0, at.1, 0.0, 0.0],
         user: 0,
      },
      spec:         Spec {
         id:    "menu".to_owned(),
         open:  true,
         width,
         side:  Side::Right,
         title: Title {
            text:    String::new(),
            dot:     None,
            count:   None,
            buttons: Vec::new(),
         },
         rows:  Vec::new(),
         pills: Vec::new(),
         note:  None,
         more:  None,
         menu:  Some(menu),
      },
      over_profile: false,
   });
   crate::modal::refresh_overlays();
}

/// Closes the popout. False when none was open.
pub fn close() -> bool {
   let closed = OPEN.lock().unwrap_or_else(PoisonError::into_inner).take();
   *CARD.lock().unwrap_or_else(PoisonError::into_inner) = None;
   if closed.is_some() {
      crate::modal::refresh_overlays();
   }
   closed.is_some()
}

/// Closes the popout drawn over Discord's profile popout, on Escape. False
/// when none is.
pub fn close_over_profile() -> bool {
   let over = OPEN
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .is_some_and(|open| open.over_profile);
   over && close()
}

/// Closes the popout that was drawn over Discord's profile popout, which is
/// gone.
pub fn profile_closed() {
   TIP.lock()
      .unwrap_or_else(PoisonError::into_inner)
      .take_if(|shown| shown.over_profile);
   let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
   if open.as_ref().is_some_and(|open| open.over_profile) {
      *open = None;
   }
}

/// The open popout, over the window, unless Discord's profile popout draws it.
///
/// # Safety
/// Called during a view's render with its live `window` and `app` pointers.
pub unsafe fn build(window: *mut c_void, app: *mut c_void) -> Option<RawDiv> {
   let open = OPEN
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .filter(|open| !open.over_profile && !matches!(open.spec.menu, Some(Menu::Copy(_))))
      .map(|open| (open.anchor, open.spec.clone()));
   let Some((anchor, spec)) = open else {
      return tip_for(false);
   };
   // SAFETY: the caller's contract.
   unsafe { draw(anchor, &spec, window, app) }
}

/// The open right-click menu, for the modal it was opened in to draw over
/// itself, wherever that modal is drawn.
///
/// # Safety
/// As [`build`].
pub unsafe fn build_menu(window: *mut c_void, app: *mut c_void) -> Option<RawDiv> {
   let (anchor, spec) = OPEN
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .filter(|open| matches!(open.spec.menu, Some(Menu::Copy(_))))
      .map(|open| (open.anchor, open.spec.clone()))?;
   // SAFETY: the caller's contract.
   unsafe { draw(anchor, &spec, window, app) }
}

/// The open popout, for Discord's profile popout to draw over itself: what the
/// workspace draws is under that.
///
/// # Safety
/// As [`build`].
pub unsafe fn build_over_profile(window: *mut c_void, app: *mut c_void) -> Option<RawDiv> {
   let open = OPEN
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_mut()
      // The modal a menu was opened in draws it, and the workspace those it
      // was opened from.
      .filter(|open| {
         match &open.spec.menu {
            None => true,
            Some(Menu::Rows(menu)) => menu.on_profile(),
            Some(Menu::Copy(_)) => false,
         }
      })
      .map(|open| {
         open.over_profile = true;
         (open.anchor, open.spec.clone())
      });
   let Some((anchor, spec)) = open else {
      return tip_for(true);
   };
   // SAFETY: the caller's contract.
   unsafe { draw(anchor, &spec, window, app) }
}

/// # Safety
/// As [`build`].
unsafe fn draw(
   anchor: Anchor,
   spec: &Spec,
   window: *mut c_void,
   app: *mut c_void,
) -> Option<RawDiv> {
   crate::modal::register_dismiss("sunbird-popout", window, app);
   let size = if spec.menu.is_some() {
      (spec.width, height(spec).min(menu_room()))
   } else {
      (at_zoom(spec.width), at_zoom(height(spec)))
   };
   let bounds = crate::floating_panels::window_size();
   let (left, top) = if spec.menu.is_some() {
      let [x, y, ..] = anchor.at;
      bounds.map_or((x, y), |(width, height)| {
         (
            x.min(width - size.0 - GAP).max(GAP),
            y.min(height - size.1 - GAP).max(GAP),
         )
      })
   } else {
      corner(anchor.at, size, bounds, spec.side)
   };
   let frame = placed(left, top)?;
   // It spans the window but has no background and takes no press, so only the
   // card is in the way of what is under it.
   let mut stack = gpui::raw_div()?;
   gpui::style_div(&mut stack, |s| {
      s.set(s.at.position, gpui::POSITION_ABSOLUTE);
      s.lengths(&s.at.inset, gpui::gpui_px(0.0));
   });
   stack = gpui::push_div(
      stack,
      gpui::push_div(frame, card(spec, anchor.user, None)?),
   );
   if let Some(Menu::Rows(menu)) = &spec.menu
      && let Some(Submenu {
         row,
         at: [left, top, width, _],
      }) = menu.sub
      && let Some(parent) = menu.rows.get(row)
   {
      let mut nested = spec.clone();
      nested.width = width;
      nested.menu = Some(Menu::Rows(ButtonMenu {
         rows: parent.children.clone(),
         sub: None,
         ..menu.clone()
      }));
      if let Some(card) = card(&nested, anchor.user, Some(row)) {
         stack = gpui::push_div(stack, gpui::push_div(placed(left, top)?, card));
      }
   }
   Some(stack)
}

/// An empty box with its corner there in the window.
fn placed(left: f32, top: f32) -> Option<RawDiv> {
   let mut frame = gpui::raw_div()?;
   gpui::style_div(&mut frame, |s| {
      s.set(s.at.position, gpui::POSITION_ABSOLUTE);
      s.length(s.at.inset[0], gpui::gpui_px(top));
      s.length(s.at.inset[3], gpui::gpui_px(left));
   });
   Some(frame)
}

/// Keeps Discord's profile popout open on a press on what `over` draws over
/// it. The popout closes on any press outside its own bounds, whatever is
/// there, and `over`'s listeners run before and `after`'s run after.
pub fn shield(over: &mut RawDiv) -> Option<RawDiv> {
   let mut after = gpui::raw_div()?;
   gpui::style_div(&mut after, |s| {
      s.set(s.at.position, gpui::POSITION_ABSOLUTE);
      s.lengths(&s.at.size, gpui::gpui_px(0.0));
   });
   let data = std::ptr::dangling_mut::<u8>();
   (crate::modal::listen_mouse_down(&mut after, data, &UNSHIELD_VTBL)
      && crate::modal::listen_mouse_down(over, data, &SHIELD_VTBL))
   .then_some(after)
}

/// The tallest a right-click menu can be in Discord's window.
fn menu_room() -> f32 {
   crate::floating_panels::window_size().map_or(f32::MAX, |(_, height)| 2.0f32.mul_add(-GAP, height))
}

/// The popout's height at 100% zoom, estimated from its lines: where it goes
/// is decided before GPUI lays it out.
fn height(spec: &Spec) -> f32 {
   let count = |count: usize| f32::from(u16::try_from(count).unwrap_or(u16::MAX));
   match &spec.menu {
      Some(Menu::Copy(_)) => return 2.0f32.mul_add(MENU_PADDING, MENU_ROW),
      Some(Menu::Rows(menu)) => return rows_height(&menu.rows),
      None => {},
   }
   let list = if spec.note.is_some() {
      ROW
   } else if spec.rows.is_empty() {
      // Pills wrap by their own width: 7px a letter, the dot and the padding.
      let inner = 2.0f32.mul_add(-PADDING, spec.width);
      let mut lines = 0_u16;
      let mut used = f32::INFINITY;
      for pill in &spec.pills {
         let width = 7.0f32.mul_add(count(pill.label.chars().count()), 34.0);
         if used + width > inner {
            lines = lines.saturating_add(1);
            used = 0.0;
         }
         used += width + PILL_GAP;
      }
      f32::from(lines) * (PILL + PILL_GAP)
   } else {
      (count(spec.rows.len()) * ROW).min(MAX_LIST)
   };
   let more = if spec.more.is_some() { 28.0 } else { 0.0 };
   (2.0f32.mul_add(PADDING, HEADER + HEADER_GAP) + list + more).min(MAX_HEIGHT)
}

/// Where a popout of `size` beside `anchor` goes: on its side, on the other
/// when it does not fit there, and always inside the window.
fn corner(
   [left, top, width, height]: [f32; 4],
   size: (f32, f32),
   window: Option<(f32, f32)>,
   place: Side,
) -> (f32, f32) {
   let middle = |from: f32, span: f32, own: f32| (span - own).mul_add(0.5, from);
   let Some(window) = window else {
      return match place {
         Side::Right => (left + width + GAP, middle(top, height, size.1).max(GAP)),
         Side::Below => (middle(left, width, size.0).max(GAP), top + height + GAP),
      };
   };
   let turn = |from: f32, span: f32, own: f32, edge: f32| {
      let after = from + span + GAP;
      let before = from - GAP - own;
      if after + own + GAP > edge && before >= GAP {
         before
      } else {
         after
      }
   };
   let (x, y) = match place {
      Side::Right => {
         (
            turn(left, width, size.0, window.0),
            middle(top, height, size.1),
         )
      },
      Side::Below => {
         (
            middle(left, width, size.0),
            turn(top, height, size.1, window.1),
         )
      },
   };
   (
      x.min(window.0 - size.0 - GAP).max(GAP),
      y.min(window.1 - size.1 - GAP).max(GAP),
   )
}

pub fn token(name: &str, fallback: [f32; 4]) -> [f32; 4] {
   crate::mana_theme::read_token(name).map_or(fallback, |color| {
      crate::mana_theme::color_to_hsla(color, None)
   })
}

pub struct Colors {
   pub text:   [f32; 4],
   pub strong: [f32; 4],
   pub muted:  [f32; 4],
   pub icon:   [f32; 4],
   pub border: [f32; 4],
   pub hover:  [f32; 4],
   pub subtle: [f32; 4],
   pub dot:    [f32; 4],
}

impl Colors {
   pub fn now() -> Self {
      let palette = crate::mana_theme::sunbird_palette();
      let plain = |color| crate::mana_theme::color_to_hsla(color, None);
      let text = plain(palette.text);
      let faint = |alpha| [text[0], text[1], text[2], alpha];
      Self {
         text,
         strong: token("interactive-text-default", text),
         muted: plain(palette.text_muted),
         icon: token("interactive-icon-default", plain(palette.icon)),
         border: token("border-subtle", plain(palette.border)),
         hover: token("interactive-background-hover", faint(0.08)),
         subtle: token("background-mod-subtle", faint(0.06)),
         dot: token("background-mod-strong", faint(0.2)),
      }
   }
}

/// The popout itself, or the submenu of a menu's row `parent`.
fn card(spec: &Spec, user: u64, parent: Option<usize>) -> Option<RawDiv> {
   let colors = Colors::now();
   let surface = crate::mana_theme::sunbird_palette().bg_surface;
   let mut surface = token(
      "background-surface-highest",
      crate::mana_theme::color_to_hsla(surface, None),
   );
   // Discord's own may be see-through under a theme, over the chat.
   surface[3] = 1.0;
   // Discord's right-click menus keep their size at any zoom.
   let size = if spec.menu.is_some() {
      gpui::gpui_px
   } else {
      zoomed
   };
   let mut card = gpui::v_stack(0.0)?;
   gpui::style_div(&mut card, |s| {
      s.length(s.at.size[0], size(spec.width));
      // A menu shows all the rows its window has room for.
      if spec.menu.is_none() {
         s.length(s.at.max_size[1], zoomed(MAX_HEIGHT));
      }
      let padding = if spec.menu.is_some() {
         MENU_PADDING
      } else {
         PADDING
      };
      s.lengths(&s.at.padding, size(padding));
      s.lengths(&s.at.corner_radii, size(8.0));
      s.lengths(&s.at.border_widths, gpui::gpui_px(1.0));
      s.hsla(s.at.border_color, colors.border);
      s.hsla(s.at.text_color, colors.text);
      s.solid_background(surface);
   });
   crate::modal::swallow_presses(&mut card);
   if parent.is_none() {
      crate::modal::listen_mouse_down(&mut card, std::ptr::dangling_mut::<u8>(), &OUTSIDE_VTBL);
   }
   if let Some(moves) = MOVES.get().filter(|_| parent.is_none()) {
      crate::modal::listen_mouse_move(&mut card, moves, &CARD_MOVE_VTBL);
   }
   match &spec.menu {
      Some(Menu::Copy(row)) => return Some(gpui::push_div(card, menu_row(row, &colors)?)),
      Some(Menu::Rows(menu)) => {
         let room = menu_room();
         let mut list = gpui::v_stack(0.0)?;
         for (index, row) in menu.rows.iter().enumerate() {
            if row.line && index > 0 {
               list = gpui::push_div(list, parting(&colors)?);
            }
            let open = menu.sub.is_some_and(|sub| sub.row == index);
            list = gpui::push_div(list, button_row(index, row, parent, open, &colors)?);
         }
         if height(spec) > room {
            let rows = 2.0f32.mul_add(-MENU_PADDING, room);
            let id = if parent.is_some() {
               "sunbird-popout-submenu"
            } else {
               "sunbird-popout-menu"
            };
            list = crate::modal::scrollable(list, id, rows);
         }
         return Some(gpui::push_div(card, list));
      },
      None => {},
   }
   card = gpui::push_div(card, header(spec, user, &colors)?);
   if let Some(note) = spec.note.as_deref() {
      card = gpui::push_div(card, centred(note, 13.0, 8.0, colors.muted)?);
   } else if !spec.rows.is_empty() {
      let mut list = gpui::v_stack(0.0)?;
      for (index, row) in spec.rows.iter().enumerate() {
         if let Some(line) = member(index, row, &colors) {
            list = gpui::push_div(list, line);
         }
      }
      let id = format!("sunbird-popout-{}", spec.id);
      card = gpui::push_div(card, crate::modal::scrollable(list, &id, at_zoom(MAX_LIST)));
   } else if !spec.pills.is_empty() {
      let mut list = gpui::h_wrap(PILL_GAP)?;
      gpui::style_div(&mut list, |s| {
         s.length(s.at.size[0], gpui::W_FULL);
         s.length(s.at.min_size[0], gpui::gpui_px(0.0));
      });
      for (index, pill) in spec.pills.iter().enumerate() {
         if let Some(mut pill) = role_pill(index, pill, &colors) {
            gpui::push_any(&mut list, &mut pill);
         }
      }
      let id = format!("sunbird-popout-{}", spec.id);
      let inner = 2.0f32.mul_add(-PADDING, MAX_HEIGHT - HEADER - HEADER_GAP);
      card = gpui::push_div(card, crate::modal::scrollable(list, &id, at_zoom(inner)));
   }
   if let Some(more) = spec.more.as_deref() {
      card = gpui::push_div(card, centred(more, 12.0, 6.0, colors.muted)?);
   }
   Some(card)
}

/// An empty row of a right-click menu.
fn menu_line() -> Option<RawDiv> {
   let mut line = gpui::h_row(8.0, false)?;
   gpui::style_div(&mut line, |s| {
      s.length(s.at.size[0], gpui::W_FULL);
      s.length(s.at.size[1], gpui::gpui_px(MENU_ROW));
      s.lengths(&[s.at.padding[1], s.at.padding[3]], gpui::gpui_px(8.0));
      s.lengths(&s.at.corner_radii, gpui::gpui_px(4.0));
      // Keeps its height in a menu long enough to scroll.
      s.float(s.at.flex_shrink, 0.0);
   });
   Some(line)
}

/// The line between two groups of a menu's rows.
pub fn parting(colors: &Colors) -> Option<RawDiv> {
   let mut line = gpui::raw_div()?;
   gpui::style_div(&mut line, |s| {
      s.length(s.at.size[1], gpui::gpui_px(1.0));
      s.lengths(
         &[s.at.margin[0], s.at.margin[2]],
         gpui::gpui_px((MENU_LINE - 1.0) / 2.0),
      );
      s.lengths(&[s.at.margin[1], s.at.margin[3]], gpui::gpui_px(8.0));
      s.float(s.at.flex_shrink, 0.0);
      s.solid_background(colors.border);
   });
   Some(line)
}

/// The box at the end of a menu's row that turns something on or off.
pub fn checkbox(checked: bool, colors: &Colors) -> Option<RawDiv> {
   const TICK: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M21.7 5.3a1 1 0 0 1 0 1.4l-12 12a1 1 0 0 1-1.4 0l-6-6a1 1 0 1 1 1.4-1.4L9 16.58l11.3-11.3a1 1 0 0 1 1.4 0Z"/></svg>"#;
   static PATH: std::sync::OnceLock<Option<&'static str>> = std::sync::OnceLock::new();
   let mut cell = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut cell, |s| {
      s.lengths(&s.at.size, gpui::gpui_px(18.0));
      s.lengths(&s.at.corner_radii, gpui::gpui_px(4.0));
      s.float(s.at.flex_shrink, 0.0);
      s.set(s.at.justify_content, 4);
      s.set(s.at.align_items, 4);
      if checked {
         s.solid_background(token(
            "checkbox-background-selected-default",
            token("background-brand", colors.strong),
         ));
      } else {
         s.lengths(&s.at.border_widths, gpui::gpui_px(1.0));
         s.hsla(s.at.border_color, colors.icon);
      }
   });
   if checked
      && let Some(path) = *PATH.get_or_init(|| crate::icons::register(TICK))
      && let Some(mut tick) = gpui::svg_any(path, gpui::gpui_px(14.0), [0.0, 0.0, 1.0, 1.0])
   {
      gpui::push_any(&mut cell, &mut tick);
   }
   Some(cell)
}

/// Has a menu's row take the colors a row of Discord's menus has under the
/// pointer.
#[cfg(all(windows, x86_desktop))]
fn light_up(line: &mut RawDiv, id: &str, danger: bool, colors: &Colors) {
   let (fill, text) = crate::elements::menu_row(danger);
   gpui::hover_style(line, id, |s| {
      s.solid_background(fill.unwrap_or(colors.hover));
      if let Some(text) = text {
         s.hsla(s.at.text_color, text);
      }
   });
}

/// What the listeners of a menu's row carry: its place plus one, and that of
/// the row whose submenu it is in from the 17th bit up.
fn slot(index: usize, parent: Option<usize>) -> usize {
   (parent.map_or(0, |parent| parent + 1) << 16) | (index + 1)
}

/// The row of `menu` a listener carrying `slot` is on, and whether it is in a
/// submenu.
fn row_at(menu: &ButtonMenu, slot: usize) -> Option<(&crate::server_button::Row, bool)> {
   let index = (slot & 0xFFFF).checked_sub(1)?;
   match (slot >> 16).checked_sub(1) {
      Some(parent) => Some((menu.rows.get(parent)?.children.get(index)?, true)),
      None => Some((menu.rows.get(index)?, false)),
   }
}

/// Row `index` of a server list button's menu, or of the submenu of its row
/// `parent`. `open` says its own submenu is.
fn button_row(
   index: usize,
   row: &crate::server_button::Row,
   parent: Option<usize>,
   open: bool,
   colors: &Colors,
) -> Option<RawDiv> {
   let mut color = if row.danger {
      let danger = crate::mana_theme::sunbird_palette().danger;
      token(
         "text-feedback-critical",
         crate::mana_theme::color_to_hsla(danger, None),
      )
   } else {
      token("text-default", colors.strong)
   };
   let mut line = menu_line()?;
   if row.disabled {
      color[3] *= 0.5;
   } else {
      gpui::pointing(&mut line);
      let id = parent.map_or_else(
         || format!("sunbird-popout-menu-row-{index}"),
         |parent| format!("sunbird-popout-menu-row-{parent}-{index}"),
      );
      #[cfg(all(windows, x86_desktop))]
      light_up(&mut line, &id, row.danger, colors);
      #[cfg(not(all(windows, x86_desktop)))]
      let _ = id;
      let slot = std::ptr::without_provenance_mut::<u8>(slot(index, parent));
      crate::modal::listen_mouse_down(&mut line, slot, &ROW_VTBL);
   }
   if parent.is_none()
      && let Some(moves) = MOVES.get()
   {
      let slot = std::ptr::without_provenance_mut::<u8>(slot(index, None));
      crate::modal::listen_mouse_move_as(&mut line, moves, slot, &ROW_MOVE_VTBL);
   }
   gpui::style_div(&mut line, |s| {
      s.hsla(s.at.text_color, color);
      if open {
         s.solid_background(colors.hover);
      }
   });
   let label = text_in(&row.label, 14.0, MEDIUM, None, true, gpui::gpui_px)?;
   line = gpui::push_div(line, label);
   if let Some(checked) = row.checked {
      line = gpui::push_div(line, checkbox(checked, colors)?);
   } else if let Some(mut icon) = row
      .icon
      .as_deref()
      .and_then(crate::tab_bar::registered)
      .and_then(|path| gpui::svg_any(path, gpui::gpui_px(18.0), color))
   {
      gpui::push_any(&mut line, &mut icon);
   }
   if parent.is_none()
      && !row.children.is_empty()
      && let Some(mut caret) = crate::icons::register(CARET)
         .and_then(|path| gpui::svg_any(path, gpui::gpui_px(18.0), color))
   {
      gpui::push_any(&mut line, &mut caret);
   }
   Some(line)
}

/// A right-click menu's row, drawn like Discord's own.
fn menu_row(row: &CopyRow, colors: &Colors) -> Option<RawDiv> {
   let mut line = menu_line()?;
   gpui::pointing(&mut line);
   gpui::style_div(&mut line, |s| {
      s.hsla(s.at.text_color, token("text-default", colors.strong));
   });
   #[cfg(all(windows, x86_desktop))]
   light_up(&mut line, "sunbird-popout-menu-row", false, colors);
   crate::modal::listen_mouse_down(&mut line, std::ptr::dangling_mut::<u8>(), &COPY_VTBL);
   let label = text_in(
      row.label,
      14.0,
      MEDIUM,
      None,
      true,
      gpui::gpui_px,
   )?;
   line = gpui::push_div(line, label);
   if let Some(mut icon) = crate::icons::path(&crate::profile::icon_spec("Id"))
      .and_then(|path| gpui::svg_any(path, gpui::gpui_px(18.0), colors.icon))
   {
      gpui::push_any(&mut line, &mut icon);
   }
   Some(line)
}

/// The dot and name with the count at the far end, or the title with its
/// buttons there.
fn header(spec: &Spec, user: u64, colors: &Colors) -> Option<RawDiv> {
   let title = &spec.title;
   let mut row = gpui::h_row(6.0, false)?;
   gpui::style_div(&mut row, |s| {
      s.length(s.at.size[0], gpui::W_FULL);
      s.length(s.at.margin[2], zoomed(HEADER_GAP));
      s.float(s.at.flex_shrink, 0.0);
   });
   // With buttons it is a heading, not a role's name.
   if title.buttons.is_empty() {
      row = gpui::push_div(row, dot(title.dot, 12.0, colors.dot)?);
   }
   row = gpui::push_div(row, text(&title.text, 16.0, SEMIBOLD, colors.strong, true)?);
   if let Some(count) = title.count.as_deref() {
      row = gpui::push_div(row, text(count, 12.0, MEDIUM, colors.muted, false)?);
   }
   if !title.buttons.is_empty() {
      let mut buttons = gpui::h_row(8.0, false)?;
      gpui::style_div(&mut buttons, |s| s.float(s.at.flex_shrink, 0.0));
      for (index, button) in title.buttons.iter().enumerate() {
         if let Some(mut button) = header_button(index, button, user, colors) {
            gpui::push_any(&mut buttons, &mut button);
         }
      }
      row = gpui::push_div(row, buttons);
   }
   Some(row)
}

fn header_button(
   index: usize,
   button: &HeaderButton,
   user: u64,
   colors: &Colors,
) -> Option<RawAnyElement> {
   let path = crate::icons::path(&crate::profile::icon_spec(&button.icon))?;
   let mut cell = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut cell, |s| {
      s.lengths(&s.at.size, zoomed(BUTTON));
      s.float(s.at.flex_shrink, 0.0);
   });
   let mut icon = gpui::svg_any(path, zoomed(BUTTON), colors.icon)?;
   gpui::push_any(&mut cell, &mut icon);
   gpui::pointing(&mut cell);
   let slot = std::ptr::without_provenance_mut::<u8>(index + 1);
   crate::modal::listen_mouse_down(&mut cell, slot, &BUTTON_VTBL);
   with_tip(
      cell,
      &format!("sunbird-popout-button-{user}-{index}"),
      button.tooltip.as_deref(),
   )
}

pub fn with_tip(cell: RawDiv, id: &str, tip: Option<&str>) -> Option<RawAnyElement> {
   match tip {
      Some(tip) if crate::hover_bar::has_tooltips() => {
         crate::hover_bar::with_tooltip(cell, id, tip)
      },
      _ => gpui::div_any(cell),
   }
}

/// One line of `text`, cut at its box's edge. `grows` takes the room left in
/// the row.
pub fn text(content: &str, px: f32, weight: f32, color: [f32; 4], grows: bool) -> Option<RawDiv> {
   text_in(content, px, weight, color, grows, zoomed)
}

/// [`text`] with its size in what `size` makes of pixels.
pub fn text_in(
   content: &str,
   px: f32,
   weight: f32,
   color: impl Into<Option<[f32; 4]>>,
   grows: bool,
   size: fn(f32) -> u64,
) -> Option<RawDiv> {
   // None takes the color of what it is put in.
   let color = color.into();
   let shown = content
      .chars()
      .map(|letter| if letter.is_control() { ' ' } else { letter })
      .take(MAX_TEXT)
      .collect::<String>();
   let mut line = gpui::raw_div()?;
   gpui::style_div(&mut line, |s| {
      s.length(s.at.font_size, size(px));
      s.length(s.at.line_height, size(px + 4.0));
      if let Some(color) = color {
         s.hsla(s.at.text_color, color);
      }
      if let Some(field) = s.at.font_weight {
         s.float(field, weight);
      }
      s.set(s.at.white_space, WHITE_SPACE_NOWRAP);
      if grows {
         // The rest of the row does not shrink, so this takes what is left.
         s.length(s.at.size[0], gpui::W_FULL);
         s.length(s.at.min_size[0], gpui::gpui_px(0.0));
         s.set(s.at.overflow_x, OVERFLOW_HIDDEN);
      } else {
         s.float(s.at.flex_shrink, 0.0);
      }
   });
   let mut any = gpui::str_to_any(&shown)?;
   gpui::push_any(&mut line, &mut any).then_some(line)
}

pub fn dot(rgb: Option<u32>, px: f32, none: [f32; 4]) -> Option<RawDiv> {
   let mut dot = gpui::raw_div()?;
   gpui::style_div(&mut dot, |s| {
      s.lengths(&s.at.size, zoomed(px));
      s.lengths(&s.at.corner_radii, zoomed(px / 2.0));
      s.float(s.at.flex_shrink, 0.0);
      s.solid_background(rgb.map_or(none, |rgb| {
         gpui::argb_to_hsla(0xFF00_0000 | (rgb & 0x00FF_FFFF))
      }));
   });
   Some(dot)
}

pub fn centred(content: &str, px: f32, pad: f32, color: [f32; 4]) -> Option<RawDiv> {
   const CENTER: u8 = 4;
   let mut row = gpui::v_stack(0.0)?;
   gpui::style_div(&mut row, |s| {
      s.length(s.at.size[0], gpui::W_FULL);
      s.lengths(&s.at.padding, zoomed(pad));
      s.set(s.at.align_items, CENTER);
      s.float(s.at.flex_shrink, 0.0);
   });
   Some(gpui::push_div(row, text(content, px, 400.0, color, false)?))
}

/// A member's avatar and name, which opens their profile.
fn member(index: usize, row: &Row, colors: &Colors) -> Option<RawDiv> {
   let user = row.user.parse::<usize>().ok().filter(|user| *user != 0)?;
   let mut line = gpui::h_row(8.0, false)?;
   gpui::style_div(&mut line, |s| {
      s.length(s.at.size[0], gpui::W_FULL);
      s.lengths(&[s.at.padding[0], s.at.padding[2]], zoomed(4.0));
      s.lengths(&[s.at.padding[1], s.at.padding[3]], zoomed(6.0));
      s.lengths(&s.at.corner_radii, zoomed(4.0));
      s.float(s.at.flex_shrink, 0.0);
   });
   gpui::pointing(&mut line);
   #[cfg(all(windows, x86_desktop))]
   gpui::hover_background(
      &mut line,
      &format!("sunbird-popout-row-{index}"),
      colors.hover,
   );
   #[cfg(not(all(windows, x86_desktop)))]
   let _ = (index, colors.hover);
   crate::modal::listen_mouse_down(
      &mut line,
      std::ptr::without_provenance_mut::<u8>(user),
      &MEMBER_VTBL,
   );
   if let Some(mut avatar) = gpui::image_sized(&row.image, zoomed(24.0), zoomed(24.0), zoomed(12.0))
   {
      gpui::push_any(&mut line, &mut avatar);
   }
   Some(gpui::push_div(
      line,
      text(&row.label, 14.0, 400.0, colors.text, true)?,
   ))
}

/// A pill drawn like a role's on a profile.
fn role_pill(index: usize, pill: &Pill, colors: &Colors) -> Option<RawAnyElement> {
   let mut cell = gpui::h_row(4.0, false)?;
   gpui::style_div(&mut cell, |s| {
      s.length(s.at.size[1], zoomed(PILL));
      s.lengths(&[s.at.padding[1], s.at.padding[3]], zoomed(8.0));
      s.lengths(&s.at.corner_radii, zoomed(8.0));
      s.lengths(&s.at.border_widths, gpui::gpui_px(1.0));
      s.hsla(s.at.border_color, colors.border);
      s.solid_background(colors.subtle);
      s.float(s.at.flex_shrink, 0.0);
   });
   cell = gpui::push_div(cell, dot(pill.color, 12.0, colors.dot)?);
   cell = gpui::push_div(cell, text(&pill.label, 12.0, MEDIUM, colors.text, false)?);
   with_tip(
      cell,
      &format!("sunbird-popout-pill-{index}"),
      pill.tooltip.as_deref(),
   )
}

/// Closes the popout on a press outside its card. The press still reaches what
/// it landed on.
///
/// # Safety
/// Called by GPUI with the Rust ABI of a mouse-down listener.
unsafe fn outside_press(
   _data: *const u8,
   event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   _app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase != crate::modal::PHASE_CAPTURE
         || crate::modal::hovered(hitbox, window)
         || crate::double_click::press_position(event.cast()).is_some_and(on_submenu)
      {
         return;
      }
      let closed = OPEN
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .take()
         .map(|open| open.anchor.at);
      if closed.is_some() {
         crate::modal::refresh_overlays();
      }
      // Only a press on what opened it is the one that should not reopen it.
      let closed = closed.filter(|at| {
         crate::double_click::press_position(event.cast()).is_some_and(|press| inside(*at, press))
      });
      *CLOSED.lock().unwrap_or_else(PoisonError::into_inner) = closed;
   });
}

/// Remembers where the card is.
///
/// # Safety
/// Called by GPUI with the Rust ABI of a mouse-move listener.
unsafe fn card_move(
   _data: *const u8,
   _event: *const u8,
   _phase: u8,
   hitbox: *const c_void,
   _window: *const c_void,
   _app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      // SAFETY: this listener's live hitbox.
      if let Some(at) = unsafe { bounds(hitbox) } {
         *CARD.lock().unwrap_or_else(PoisonError::into_inner) = Some(at);
      }
   });
}

/// Whether `at` is on the open submenu.
fn on_submenu(at: (f32, f32)) -> bool {
   match OPEN
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .and_then(|open| open.spec.menu.as_ref())
   {
      Some(Menu::Rows(menu)) => menu.sub_at().is_some_and(|sub| inside(sub, at)),
      _ => false,
   }
}

/// Whether going from `was` to `now` heads for the submenu at `sub`, across
/// the rows on the way to it.
fn heads_for([left, _, width, _]: [f32; 4], was: (f32, f32), now: (f32, f32)) -> bool {
   let across = if left > now.0 {
      now.0 - was.0
   } else if left + width < now.0 {
      was.0 - now.0
   } else {
      return true;
   };
   across > 0.0 && across * 3.0 >= (now.1 - was.1).abs()
}

/// Where a mouse-move event says the pointer is.
///
/// # Safety
/// `event` is null or the live event GPUI handed a mouse-move listener.
unsafe fn moved_to(event: *const u8) -> Option<(f32, f32)> {
   let moves = MOVES.get().filter(|_| !event.is_null())?;
   // SAFETY: the caller's live event, at the offset `sigs` decoded.
   let at = unsafe {
      event
         .add(moves.position)
         .cast::<[f32; 2]>()
         .read_unaligned()
   };
   at.iter().all(|side| side.is_finite()).then_some(at.into())
}

/// A tooltip with pictures after its text, which Discord's own cannot have.
#[derive(Debug, PartialEq, Eq)]
pub struct Tip {
   pub text:  String,
   pub marks: Vec<Mark>,
}

/// A picture in a [`Tip`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
   /// Discord's mark of a verified connection.
   Verified,
   /// The path of an icon in the color of the text.
   Icon(&'static str),
}

/// The tooltip on screen.
#[derive(Clone)]
struct ShownTip {
   /// What it is of.
   of:           u64,
   at:           [f32; 4],
   tip:          Arc<Tip>,
   /// As [`Open::over_profile`].
   over_profile: bool,
}

static TIP: Mutex<Option<ShownTip>> = Mutex::new(None);
static TIP_MOVE_VTBL: RcFnVtbl = RcFnVtbl::zst(tip_move as *const c_void);
const TIP_MARK: f32 = 16.0;
/// `.25em` of the tooltip's text.
const TIP_GAP: f32 = 3.5;
const TIP_PADDING: f32 = 8.0;
const TIP_LINE: f32 = 18.0;

/// Shows what `tip` answers over the box `at`, which `of` names, until the
/// pointer leaves it.
#[cfg_attr(not(x86_desktop), allow(dead_code, reason = "only x86 draws icons under a name"))]
pub fn show_tip(of: u64, at: [f32; 4], tip: impl FnOnce() -> Option<Arc<Tip>>) {
   let mut shown = TIP.lock().unwrap_or_else(PoisonError::into_inner);
   if shown.as_ref().is_some_and(|shown| shown.of == of) {
      return;
   }
   *shown = tip().map(|tip| {
      ShownTip {
         of,
         at,
         tip,
         over_profile: false,
      }
   });
   drop(shown);
   crate::modal::refresh_overlays();
}

/// Takes the tooltip away once the pointer left what it is of.
///
/// # Safety
/// Called by GPUI with the Rust ABI of a mouse-move listener.
unsafe fn tip_move(
   _data: *const u8,
   event: *const u8,
   _phase: u8,
   _hitbox: *const c_void,
   _window: *const c_void,
   _app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      // SAFETY: GPUI hands the listener its live event.
      let Some(now) = (unsafe { moved_to(event) }) else {
         return;
      };
      let gone = TIP
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .take_if(|shown| !inside(shown.at, now))
         .is_some();
      if gone {
         crate::modal::refresh_overlays();
      }
   });
}

/// Where the middle of a tooltip `wide` pixels wide over the box from `left`
/// is, inside a window of that width.
fn tip_middle(left: f32, width: f32, wide: f32, window: Option<f32>) -> f32 {
   let middle = width.mul_add(0.5, left);
   let half = wide.mul_add(0.5, GAP);
   window.map_or(middle, |window| middle.min(window - half).max(half))
}

/// The tooltip on screen, drawn as Discord draws its own.
fn draw_tip(shown: &ShownTip) -> Option<RawDiv> {
   /// Wider than any tooltip: centering in it centers over the box.
   const REACH: f32 = 400.0;
   const JUSTIFY_CENTER: u8 = 4;
   let colors = Colors::now();
   let Tip { text, marks } = &*shown.tip;
   let count = f32::from(u8::try_from(marks.len()).unwrap_or(u8::MAX));
   let wide = 1.05f32.mul_add(
      crate::tab_bar::wide(text, 14.0),
      2.0f32.mul_add(TIP_PADDING, count * (TIP_MARK + TIP_GAP)),
   );
   let mut card = gpui::h_row(TIP_GAP, false)?;
   gpui::style_div(&mut card, |s| {
      s.solid_background(token("background-surface-highest", [0.0, 0.0, 0.12, 1.0]));
      s.lengths(&s.at.corner_radii, zoomed(8.0));
      s.lengths(&s.at.padding, zoomed(TIP_PADDING));
      s.length(s.at.font_size, zoomed(14.0));
      s.length(s.at.line_height, zoomed(TIP_LINE));
      if let Some(weight) = s.at.font_weight {
         s.float(weight, MEDIUM);
      }
      s.set(s.at.white_space, WHITE_SPACE_NOWRAP);
      s.float(s.at.flex_shrink, 0.0);
      s.hsla(s.at.text_color, colors.strong);
   });
   gpui::push_any(&mut card, &mut gpui::str_to_any(gpui::intern_str(text))?);
   for mark in marks {
      let drawn = match *mark {
         Mark::Icon(path) => gpui::svg_any(path, zoomed(TIP_MARK), colors.strong),
         Mark::Verified => verified(&colors),
      };
      if let Some(mut drawn) = drawn {
         gpui::push_any(&mut card, &mut drawn);
      }
   }
   let [left, top, width, _] = shown.at;
   let window = crate::floating_panels::window_size().map(|(width, _)| width);
   let middle = tip_middle(left, width, at_zoom(wide), window);
   let tall = at_zoom(2.0f32.mul_add(TIP_PADDING, TIP_LINE));
   let mut row = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut row, |s| {
      s.set(s.at.position, gpui::POSITION_ABSOLUTE);
      s.length(s.at.inset[0], gpui::gpui_px((top - GAP - tall).max(0.0)));
      s.length(s.at.inset[3], gpui::gpui_px(REACH.mul_add(-0.5, middle)));
      s.length(s.at.size[0], gpui::gpui_px(REACH));
      s.set(s.at.justify_content, JUSTIFY_CENTER);
   });
   let mut watch = gpui::raw_div()?;
   gpui::style_div(&mut watch, |s| {
      s.set(s.at.position, gpui::POSITION_ABSOLUTE);
      s.lengths(&s.at.size, gpui::gpui_px(0.0));
   });
   crate::modal::listen_mouse_move(&mut watch, MOVES.get()?, &TIP_MOVE_VTBL);
   let mut stack = gpui::raw_div()?;
   gpui::style_div(&mut stack, |s| {
      s.set(s.at.position, gpui::POSITION_ABSOLUTE);
      s.lengths(&s.at.inset, gpui::gpui_px(0.0));
   });
   stack = gpui::push_div(stack, gpui::push_div(row, card));
   Some(gpui::push_div(stack, watch))
}

/// Discord's mark of a verified connection: its star with the check on it.
fn verified(colors: &Colors) -> Option<RawAnyElement> {
   let mut star = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut star, |s| {
      s.lengths(&s.at.size, zoomed(TIP_MARK));
      s.float(s.at.flex_shrink, 0.0);
   });
   let layers = [
      ("mana/flower-star.svg", "interactive-muted", colors.muted),
      ("icons/CheckmarkSmallBold.svg", "interactive-icon-active", colors.strong),
   ];
   for (path, name, fallback) in layers {
      let mut layer = gpui::raw_div()?;
      gpui::style_div(&mut layer, |s| {
         s.set(s.at.position, gpui::POSITION_ABSOLUTE);
         s.length(s.at.inset[0], gpui::gpui_px(0.0));
         s.length(s.at.inset[3], gpui::gpui_px(0.0));
      });
      gpui::push_any(
         &mut layer,
         &mut gpui::svg_any(path, zoomed(TIP_MARK), token(name, fallback))?,
      );
      star = gpui::push_div(star, layer);
   }
   gpui::div_any(star)
}

/// The tooltip for whoever draws it: Discord's profile popout, or the
/// workspace where that did not take it.
fn tip_for(profile: bool) -> Option<RawDiv> {
   let mut shown = TIP.lock().unwrap_or_else(PoisonError::into_inner);
   let tip = shown.as_mut()?;
   tip.over_profile |= profile;
   if tip.over_profile != profile {
      return None;
   }
   let tip = tip.clone();
   drop(shown);
   draw_tip(&tip)
}

/// Opens the submenu of the row under the pointer and closes that of another.
/// `data` is what [`slot`] says of the row.
///
/// # Safety
/// Called by GPUI with the Rust ABI of a mouse-move listener.
unsafe fn row_move(
   data: *const u8,
   event: *const u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   _app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase != crate::modal::PHASE_BUBBLE || !crate::modal::hovered(hitbox, window) {
         return;
      }
      let Some(row) = data.addr().checked_sub(1) else {
         return;
      };
      // SAFETY: GPUI hands the listener its live event.
      let now = unsafe { moved_to(event) };
      let was = std::mem::replace(
         &mut *POINTER.lock().unwrap_or_else(PoisonError::into_inner),
         now,
      );
      // SAFETY: this listener's live hitbox.
      let Some(at) = (unsafe { bounds(hitbox) }) else {
         return;
      };
      let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
      let Some(Menu::Rows(menu)) = open.as_mut().and_then(|open| open.spec.menu.as_mut()) else {
         return;
      };
      if menu.sub.is_some_and(|sub| {
         sub.row == row
            || was
               .zip(now)
               .is_some_and(|(was, now)| heads_for(sub.at, was, now))
      }) {
         return;
      }
      let sub = menu
         .rows
         .get(row)
         .filter(|row| !row.children.is_empty() && !row.disabled)
         .map(|parent| {
            Submenu {
               row,
               at: sub_corner(at, &parent.children, crate::floating_panels::window_size()),
            }
         });
      if menu.sub == sub {
         return;
      }
      menu.sub = sub;
      drop(open);
      crate::modal::refresh_overlays();
   });
}

pub fn inside([left, top, width, height]: [f32; 4], (x, y): (f32, f32)) -> bool {
   x >= left && y >= top && x < left + width && y < top + height
}

/// Tells the profile popout that a press on something drawn over it is on what
/// opened the card, which is in the profile.
///
/// # Safety
/// Called by GPUI with the Rust ABI of a mouse-down listener.
unsafe fn shield_press(
   _data: *const u8,
   event: *mut c_void,
   phase: u8,
   _hitbox: *const c_void,
   _window: *mut c_void,
   _app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase != crate::modal::PHASE_CAPTURE {
         return;
      }
      let Some(at) = crate::double_click::press_position(event) else {
         return;
      };
      let over = OPEN
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .as_ref()
         .is_some_and(|open| open.over_profile);
      let on_card = over
         && (on_submenu(at)
            || CARD
               .lock()
               .unwrap_or_else(PoisonError::into_inner)
               .is_some_and(|card| inside(card, at)));
      if !on_card && !crate::modal::over_profile() {
         return;
      }
      let Some(anchor) = *ANCHOR.lock().unwrap_or_else(PoisonError::into_inner) else {
         return;
      };
      let [left, top, width, height] = anchor.at;
      *MOVED.lock().unwrap_or_else(PoisonError::into_inner) = Some(at);
      // SAFETY: the live event, not null, whose position comes first.
      unsafe {
         event
            .cast::<[f32; 2]>()
            .write_unaligned([width.mul_add(0.5, left), height.mul_add(0.5, top)]);
      }
   });
}

/// Puts back the press [`shield_press`] moved.
///
/// # Safety
/// Called by GPUI with the Rust ABI of a mouse-down listener.
unsafe fn unshield_press(
   _data: *const u8,
   event: *mut c_void,
   _phase: u8,
   _hitbox: *const c_void,
   _window: *mut c_void,
   _app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      let was = MOVED.lock().unwrap_or_else(PoisonError::into_inner).take();
      if let Some(was) = was
         && !event.is_null()
      {
         // SAFETY: as in `shield_press`.
         unsafe { event.cast::<[f32; 2]>().write_unaligned(was.into()) };
      }
   });
}

/// Copies what the open menu's row holds.
///
/// # Safety
/// Called by GPUI with the Rust ABI of a mouse-down listener.
unsafe fn copy_press(
   _data: *const u8,
   event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase != crate::modal::PHASE_BUBBLE
         || !crate::modal::hovered(hitbox, window)
         || !crate::double_click::primary_press(event.cast())
      {
         return;
      }
      // SAFETY: GPUI hands mouse listeners the live `&mut App`.
      unsafe { crate::modal::stop_propagation(app) };
      let row = OPEN
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .as_ref()
         .and_then(|open| open.spec.menu.clone());
      close();
      if let Some(Menu::Copy(row)) = row
         && let Err(err) = phoenix_ui_desktop::copy(&row.value)
      {
         log::warn!("popout: copy: {err}");
      }
   });
}

/// Tells a plugin which row of its button's menu was pressed. `data` is what
/// [`slot`] says of the row.
///
/// # Safety
/// Called by GPUI with the Rust ABI of a mouse-down listener.
unsafe fn row_press(
   data: *const u8,
   event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase != crate::modal::PHASE_BUBBLE
         || !crate::modal::hovered(hitbox, window)
         || !crate::double_click::primary_press(event.cast())
      {
         return;
      }
      // SAFETY: GPUI hands mouse listeners the live `&mut App`.
      unsafe { crate::modal::stop_propagation(app) };
      let menu = OPEN
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .as_ref()
         .and_then(|open| open.spec.menu.clone());
      let Some(Menu::Rows(menu)) = menu else {
         return;
      };
      let Some(row) = row_at(&menu, data.addr()).map(|(row, _)| row.clone()) else {
         return;
      };
      if !row.keep {
         close();
      }
      if !crate::tab_bar::row_pressed(&menu.plugin, &menu.button, &row.id)
         && !crate::pins::row_pressed(&menu.plugin, &menu.button, &row.id)
         && !crate::profile::row_pressed(&menu.plugin, &menu.button, &row.id)
      {
         crate::server_button::row_pressed(menu.plugin, &menu.button, &row.id);
      }
   });
}

/// Opens the pressed member's profile. `data` is their ID.
///
/// # Safety
/// Called by GPUI with the Rust ABI of a mouse-down listener.
unsafe fn member_press(
   data: *const u8,
   event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase != crate::modal::PHASE_BUBBLE
         || !crate::modal::hovered(hitbox, window)
         || !crate::double_click::primary_press(event.cast())
      {
         return;
      }
      // SAFETY: GPUI hands mouse listeners the live `&mut App`.
      unsafe { crate::modal::stop_propagation(app) };
      close();
      crate::open_profile(data.addr() as u64);
   });
}

/// Tells the plugins a header button was pressed. `data` is its place plus
/// one.
///
/// # Safety
/// Called by GPUI with the Rust ABI of a mouse-down listener.
unsafe fn button_press(
   data: *const u8,
   event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase != crate::modal::PHASE_BUBBLE
         || !crate::modal::hovered(hitbox, window)
         || !crate::double_click::primary_press(event.cast())
      {
         return;
      }
      // SAFETY: GPUI hands mouse listeners the live `&mut App`.
      unsafe { crate::modal::stop_propagation(app) };
      let pressed = OPEN
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .as_ref()
         .and_then(|open| {
            let button = open.spec.title.buttons.get(data.addr().checked_sub(1)?)?;
            Some((button.id.clone(), open.anchor.user, button.closes))
         });
      if let Some((id, user, closes)) = pressed {
         if closes {
            close();
         }
         crate::profile::emit_pressed("popout", &id, user);
      }
   });
}

#[cfg(test)]
mod tests {
   use super::*;

   const WINDOW: Option<(f32, f32)> = Some((1000.0, 800.0));

   #[test]
   fn goes_beside_the_press_and_turns_at_the_edge() {
      let size = (250.0, 200.0);
      let at = |left, top| corner([left, top, 80.0, 24.0], size, WINDOW, Side::Right);
      assert_eq!(at(100.0, 400.0), (188.0, 312.0));
      assert_eq!(at(900.0, 400.0), (642.0, 312.0));
      // Near the top and the bottom it moves back inside.
      assert_eq!(at(100.0, 10.0).1, GAP);
      assert_eq!(at(100.0, 780.0).1, 592.0);
   }

   fn menu_rows(rows: &str) -> Vec<crate::server_button::Row> {
      serde_json::from_str(rows).unwrap()
   }

   #[test]
   fn a_submenu_goes_beside_its_row_and_turns_at_the_edge() {
      let rows = menu_rows(r#"[{"id":"a","label":"Copy Link"},{"id":"b","label":"Open"}]"#);
      let at = |left, top| sub_corner([left, top, 172.0, MENU_ROW], &rows, WINDOW);
      assert_eq!(at(100.0, 400.0), [284.0, 392.0, MENU_WIDTH, 84.0]);
      assert_eq!(at(800.0, 400.0)[0], 600.0);
      assert_eq!(at(100.0, 780.0)[1], 708.0);
   }

   #[test]
   fn a_tooltip_stays_inside_the_window() {
      let at = |left| tip_middle(left, 32.0, 100.0, Some(1000.0));
      assert_eq!([at(400.0), at(4.0), at(980.0)], [416.0, 58.0, 942.0]);
   }

   #[test]
   fn a_submenu_waits_for_a_pointer_on_its_way_there() {
      let right = [300.0, 100.0, 188.0, 84.0];
      assert!(heads_for(right, (200.0, 110.0), (210.0, 130.0)));
      assert!(!heads_for(right, (200.0, 110.0), (200.0, 130.0)));
      assert!(!heads_for(right, (210.0, 110.0), (200.0, 112.0)));
      let left = [10.0, 100.0, 188.0, 84.0];
      assert!(heads_for(left, (210.0, 110.0), (200.0, 112.0)));
   }

   #[test]
   fn a_press_finds_its_row_in_the_menu_or_a_submenu() {
      let menu = ButtonMenu {
         plugin: "test".to_owned(),
         button: "b".to_owned(),
         rows:   menu_rows(
            r#"[{"id":"a","label":"A"},{"id":"b","label":"B","children":[{"id":"c","label":"C"}]}]"#,
         ),
         sub:    None,
      };
      let at = |slot| row_at(&menu, slot).map(|(row, nested)| (row.id.as_str(), nested));
      assert_eq!(at(slot(1, None)), Some(("b", false)));
      assert_eq!(at(slot(0, Some(1))), Some(("c", true)));
      assert_eq!(at(slot(0, Some(0))), None);
      assert_eq!(at(0), None);
   }

   #[test]
   fn goes_under_the_press_and_turns_at_the_bottom() {
      let size = (500.0, 200.0);
      let at = |left, top| corner([left, top, 24.0, 24.0], size, WINDOW, Side::Below);
      assert_eq!(at(400.0, 100.0), (162.0, 132.0));
      assert_eq!(at(900.0, 700.0), (492.0, 492.0));
   }

   #[test]
   fn args_need_an_id_and_a_title() {
      let spec = parse(r#"{"id":"role-1","open":true,"title":{"text":"Mods"}}"#).unwrap();
      assert!(spec.open && spec.side == Side::Right);
      assert_eq!(spec.width, 250.0);
      assert!(parse(r#"{"id":"","title":{"text":"Mods"}}"#).is_err());
      assert!(parse(r#"{"id":"role-1"}"#).is_err());
      assert!(parse("null").is_err());
      let wide = parse(r#"{"id":"a","width":9000,"title":{"text":""}}"#).unwrap();
      assert_eq!(wide.width, 600.0);
   }

   #[test]
   fn height_follows_the_list_to_its_cap() {
      let with = |rows: usize| {
         let row = r#"{"user":"1","image":"","label":"x"}"#;
         let rows = vec![row; rows].join(",");
         height(
            &parse(&format!(
               r#"{{"id":"a","title":{{"text":""}},"rows":[{rows}]}}"#
            ))
            .unwrap(),
         )
      };
      assert_eq!(with(2), 116.0);
      assert_eq!(with(60), 312.0);
   }
}
