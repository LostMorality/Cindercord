//! Buttons plugins add right under Home that look and act like Discord's own
//! server icons, for the `menus` surface's `server-button` and `server-menu`
//! operations: a rounded square with the plugin's icon, a badge cut into its
//! corner, the marker on the rail's edge, a tooltip, and presses of all three
//! mouse buttons.
//!
//! [`crate::server_list`] draws them with its own buttons. GPUI has no hover
//! event, so a mouse-move listener tells when the pointer is on one, and a
//! short poll notices it leaving the window, where no move arrives.

use std::{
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
   Surface,
   SurfaceError,
};
use serde::Deserialize;

use crate::{
   double_click,
   gpui::{
      self,
      RawDiv,
      RcFnVtbl,
      gpui_px,
   },
   modal,
   popout::{
      self,
      token,
   },
};

/// The operation that adds, changes or removes a button, and the event its
/// presses arrive as.
pub const KIND: &str = "server-button";
/// The operation that opens a menu where a button was last pressed.
pub const MENU: &str = "server-menu";

/// Buttons all plugins share.
const MAX: usize = 4;
const MAX_ROWS: usize = 24;
const MAX_ID: usize = 64;
const MAX_LABEL: usize = 100;
const MAX_BADGE: usize = 5;

/// The rail's width, an icon's size and the plugin icon's inside it.
const RAIL: f32 = 72.0;
const BOX: f32 = 40.0;
const ICON: f32 = 26.0;
/// An entry's width in the server row.
const ROW_ENTRY: f32 = 48.0;
const BADGE: f32 = 16.0;
/// How far the hole around a badge reaches past it.
const CUT: f32 = 2.0;
const MARKER: f32 = 4.0;
const UNREAD: f32 = 8.0;
const HOVERED: f32 = 20.0;
const SELECTED: f32 = 40.0;
const SLIDE: Duration = Duration::from_millis(200);
const FRAME: Duration = Duration::from_millis(16);
const POLL: Duration = Duration::from_millis(150);
const CENTER: u8 = 4;

/// `TooltipPlacement`.
const ABOVE: u8 = 0;
const BELOW: u8 = 1;
const RIGHT: u8 = 3;

/// Discord's own shape for an icon in the rail, 40 by 40.
const SHAPE: &str = "M0 17.4545C0 11.3449 0 8.29005 1.18902 5.95647C2.23491 3.90379 3.90379 \
                     2.23491 5.95647 1.18902C8.29005 0 11.3449 0 17.4545 0H22.5455C28.6551 0 \
                     31.71 0 34.0435 1.18902C36.0962 2.23491 37.7651 3.90379 38.811 \
                     5.95647C40 8.29005 40 11.3449 40 17.4545V22.5455C40 28.6551 40 31.71 \
                     38.811 34.0435C37.7651 36.0962 36.0962 37.7651 34.0435 38.811C31.71 40 \
                     28.6551 40 22.5455 40H17.4545C11.3449 40 8.29005 40 5.95647 \
                     38.811C3.90379 37.7651 2.23491 36.0962 1.18902 34.0435C0 31.71 0 28.6551 \
                     0 22.5455V17.4545Z";

static BUTTONS: Mutex<[Option<Button>; MAX]> = Mutex::new([const { None }; MAX]);
static TICKING: AtomicBool = AtomicBool::new(false);
static WATCHING: AtomicBool = AtomicBool::new(false);

#[expect(
   clippy::struct_excessive_bools,
   reason = "each is one state the button shows"
)]
struct Button {
   plugin:   String,
   id:       String,
   label:    String,
   shape:    &'static str,
   icon:     &'static str,
   unread:   bool,
   selected: bool,
   badge:    Option<Badge>,
   hovered:  bool,
   /// Pressed since the pointer came: its tooltip stays away until it returns.
   quiet:    bool,
   marker:   Marker,
   /// Where it was last pressed, in the window.
   pressed:  (f32, f32),
}

impl Button {
   const fn marker_height(&self) -> f32 {
      if self.selected {
         SELECTED
      } else if self.hovered {
         HOVERED
      } else if self.unread {
         UNREAD
      } else {
         0.0
      }
   }
}

/// The marker's height, on its way between two.
#[derive(Clone, Copy)]
struct Marker {
   from: f32,
   to:   f32,
   at:   Instant,
}

impl Marker {
   /// Its height at `now`, eased out as in Discord.
   fn height(&self, now: Instant) -> f32 {
      let part = now.saturating_duration_since(self.at).as_secs_f32() / SLIDE.as_secs_f32();
      let left = 1.0 - part.min(1.0);
      (self.to - self.from).mul_add(left.mul_add(-left, 1.0), self.from)
   }

   /// Heads for `to` from wherever it is. False when it already does.
   fn aim(&mut self, to: f32, now: Instant) -> bool {
      if (self.to - to).abs() < f32::EPSILON {
         return false;
      }
      *self = Self {
         from: self.height(now),
         to,
         at: now,
      };
      true
   }

   fn moving(&self, now: Instant) -> bool {
      now.saturating_duration_since(self.at) < SLIDE
   }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
struct Badge {
   text:  String,
   /// 0xRRGGBB.
   color: u32,
   /// Dark text, for a light color.
   #[serde(default)]
   dark:  bool,
}

impl Badge {
   /// As wide as Discord's own for one, two or more letters.
   fn width(&self) -> f32 {
      match self.text.chars().count() {
         0 | 1 => 16.0,
         2 => 22.0,
         3 => 30.0,
         more => 7.0f32.mul_add(f32::from(u8::try_from(more - 3).unwrap_or(u8::MAX)), 30.0),
      }
   }
}

#[derive(Deserialize)]
struct Args {
   id:       String,
   #[serde(default)]
   remove:   bool,
   /// The tooltip.
   #[serde(default)]
   label:    String,
   /// SVG source.
   #[serde(default)]
   icon:     String,
   #[serde(default)]
   unread:   bool,
   #[serde(default)]
   selected: bool,
   #[serde(default)]
   badge:    Option<Badge>,
}

#[derive(Deserialize)]
struct MenuArgs {
   id:   String,
   rows: Vec<Row>,
}

/// A row of a button's menu.
#[expect(
   clippy::struct_excessive_bools,
   reason = "the fields a plugin's row has"
)]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Row {
   pub id:       String,
   pub label:    String,
   #[serde(default)]
   pub danger:   bool,
   #[serde(default)]
   pub disabled: bool,
   /// Whether the menu stays open on a press.
   #[serde(default)]
   pub keep:     bool,
   /// SVG source of the picture at the row's end.
   #[serde(default)]
   pub icon:     Option<String>,
   /// A checkbox at the row's end, and whether it is checked.
   #[serde(default)]
   pub checked:  Option<bool>,
   /// Whether a line parts it from the row above.
   #[serde(default)]
   pub line:     bool,
   /// The rows of its submenu, which opens beside it under the pointer. Their
   /// own `children` are left out.
   #[serde(default)]
   pub children: Vec<Self>,
}

fn buttons() -> MutexGuard<'static, [Option<Button>; MAX]> {
   BUTTONS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether these can be drawn and pressed.
fn ready() -> bool {
   crate::server_list::ready()
      && crate::icons::ready()
      && modal::can_listen()
      && gpui::supports_push_any()
}

/// Whether `plugin` hears its buttons' presses. Without that a press would do
/// nothing.
pub fn heard(plugin: &str) -> bool {
   crate::surfaces::of(Surface::Menus, KIND)
      .iter()
      .any(|listener| listener.plugin == plugin)
}

/// Runs the `server-button` operation for `plugin`.
pub fn set(plugin: &str, args: &str) -> Result<String, SurfaceError> {
   let args = serde_json::from_str::<Args>(args).map_err(|_| SurfaceError::Invalid)?;
   if args.id.is_empty() || args.id.len() > MAX_ID {
      return Err(SurfaceError::Invalid);
   }
   if args.remove {
      take_away(|button| button.plugin == plugin && button.id == args.id);
      return Ok("null".to_owned());
   }
   if !ready() {
      return Err(crate::surfaces::unhooked(Surface::Menus, KIND));
   }
   if !heard(plugin) {
      return Err(SurfaceError::Invalid);
   }
   let own = |button: &Button| button.plugin == plugin && button.id == args.id;
   // Every icon registered stays, so a refused button must not add one.
   if !buttons().iter().any(|slot| slot.as_ref().is_none_or(own)) {
      return Err(SurfaceError::Refused);
   }
   let mut badge = args.badge.filter(|badge| !badge.text.is_empty());
   if let Some(badge) = &mut badge {
      badge.text = badge.text.chars().take(MAX_BADGE).collect();
   }
   let cut = badge.as_ref().map(Badge::width);
   let icon = icon_svg(&args.icon, cut).ok_or(SurfaceError::Invalid)?;
   let shape = crate::icons::register(&shape_svg(cut)).ok_or(SurfaceError::Failed)?;
   let icon = crate::icons::register(&icon).ok_or(SurfaceError::Failed)?;
   let now = Instant::now();
   let mut held = buttons();
   let known = held
      .iter()
      .position(|slot| slot.as_ref().is_some_and(own));
   let Some(slot) = known.or_else(|| held.iter().position(Option::is_none)) else {
      return Err(SurfaceError::Refused);
   };
   let was = held[slot].take();
   let mut button = Button {
      plugin: plugin.to_owned(),
      id: args.id,
      label: args.label.chars().take(MAX_LABEL).collect(),
      shape,
      icon,
      unread: args.unread,
      selected: args.selected,
      badge,
      hovered: was.as_ref().is_some_and(|was| was.hovered),
      quiet: was.as_ref().is_some_and(|was| was.quiet),
      marker: was.as_ref().map_or(
         Marker {
            from: 0.0,
            to:   0.0,
            at:   now,
         },
         |was| was.marker,
      ),
      pressed: was.as_ref().map_or((0.0, 0.0), |was| was.pressed),
   };
   let moves = button.marker.aim(button.marker_height(), now);
   held[slot] = Some(button);
   drop(held);
   if was.is_none() {
      crate::server_list::remeasure();
   } else {
      crate::server_list::invalidate();
   }
   if moves {
      tick();
   }
   Ok("null".to_owned())
}

/// Runs the `server-menu` operation for `plugin`: its menu where the button
/// was last pressed, or new rows for the one already open.
pub fn menu(plugin: &str, args: &str) -> Result<String, SurfaceError> {
   let mut args = serde_json::from_str::<MenuArgs>(args).map_err(|_| SurfaceError::Invalid)?;
   if !popout::ready() {
      return Err(crate::surfaces::unhooked(Surface::Menus, MENU));
   }
   let at = buttons()
      .iter()
      .flatten()
      .find(|button| button.plugin == plugin && button.id == args.id)
      .map(|button| button.pressed)
      .ok_or(SurfaceError::Invalid)?;
   args.rows.truncate(MAX_ROWS);
   if args.rows.is_empty() {
      return Err(SurfaceError::Invalid);
   }
   popout::open_rows(at, plugin, &args.id, args.rows);
   Ok("null".to_owned())
}

/// Takes `plugin`'s buttons away, once it no longer hears them.
pub fn forget(plugin: &str) {
   take_away(|button| button.plugin == plugin);
}

fn take_away(gone: impl Fn(&Button) -> bool) {
   let mut held = buttons();
   let mut any = false;
   for slot in held.iter_mut() {
      if slot.as_ref().is_some_and(&gone) {
         *slot = None;
         any = true;
      }
   }
   drop(held);
   if any {
      crate::server_list::remeasure();
   }
}

/// Whether there is any to draw.
pub fn any() -> bool {
   buttons().iter().any(Option::is_some)
}

/// The buttons as drawn now, for the server row or for the rail.
pub fn draw(row: bool) -> Vec<RawDiv> {
   buttons()
      .iter()
      .enumerate()
      .filter_map(|(slot, button)| entry(slot, button.as_ref()?, row))
      .collect()
}

fn entry(slot: usize, button: &Button, row: bool) -> Option<RawDiv> {
   let width = if row { ROW_ENTRY } else { RAIL };
   let mut wrap = gpui::raw_div()?;
   gpui::style_div(&mut wrap, |s| {
      s.length(s.at.size[0], gpui_px(width));
      s.length(s.at.size[1], gpui_px(BOX));
      s.float(s.at.flex_shrink, 0.0);
   });
   let long = button.marker.height(Instant::now());
   if long >= 0.5 {
      wrap = gpui::push_div(wrap, marker(long, width, row)?);
   }
   let mut frame = gpui::raw_div()?;
   gpui::style_div(&mut frame, |s| {
      s.set(s.at.position, gpui::POSITION_ABSOLUTE);
      s.length(s.at.inset[0], gpui_px(0.0));
      s.length(s.at.inset[3], gpui_px((width - BOX) / 2.0));
   });
   let mut tile = tipped(tile(slot, button)?, slot, button, row)?;
   gpui::push_any(&mut frame, &mut tile).then(|| gpui::push_div(wrap, frame))
}

fn tipped(cell: RawDiv, slot: usize, button: &Button, row: bool) -> Option<gpui::RawAnyElement> {
   if button.label.is_empty() || button.quiet || !crate::hover_bar::has_tooltips() {
      return gpui::div_any(cell);
   }
   let place = match (row, crate::rail_row::placement()) {
      (false, _) => RIGHT,
      // The row is along the window's bottom.
      (true, Some((2, _))) => ABOVE,
      (true, _) => BELOW,
   };
   let id = format!("server-button-{slot}");
   crate::hover_bar::with_tooltip_at(cell, &id, &button.label, place)
}

/// The white mark at the rail's edge, along the bottom edge in the row.
fn marker(long: f32, width: f32, row: bool) -> Option<RawDiv> {
   const PILL: f32 = 16.0;
   let mut mark = gpui::raw_div()?;
   gpui::style_div(&mut mark, |s| {
      s.set(s.at.position, gpui::POSITION_ABSOLUTE);
      let (size, top, left) = if row {
         ([long, MARKER], BOX + 8.0, (width - long) / 2.0)
      } else {
         // Mostly past the edge, since GPUI rounds a corner to no more than half
         // the narrow side.
         ([PILL, long], (BOX - long) / 2.0, MARKER - PILL)
      };
      s.length(s.at.size[0], gpui_px(size[0]));
      s.length(s.at.size[1], gpui_px(size[1]));
      s.length(s.at.inset[0], gpui_px(top));
      s.length(s.at.inset[3], gpui_px(left));
      // Round only away from the edge: top left, top right, bottom right,
      // bottom left.
      let round = if row { [0, 1] } else { [1, 2] };
      s.lengths(&round.map(|corner| s.at.corner_radii[corner]), gpui_px(MARKER));
      s.solid_background(token("text-strong", popout::Colors::now().strong));
   });
   Some(mark)
}

/// The square with the icon and badge, which takes the presses.
fn tile(slot: usize, button: &Button) -> Option<RawDiv> {
   const WHITE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
   let colors = popout::Colors::now();
   let lit = button.selected || button.hovered;
   let back = if lit {
      token("background-brand", colors.hover)
   } else if crate::mana_theme::has_gradient() {
      colors.dot
   } else {
      colors.subtle
   };
   let front = if button.selected {
      WHITE
   } else {
      token("text-default", colors.text)
   };
   let mut cell = gpui::raw_div()?;
   gpui::style_div(&mut cell, |s| {
      s.lengths(&s.at.size, gpui_px(BOX));
      s.float(s.at.flex_shrink, 0.0);
   });
   // What a theme names the tile by.
   let state = match (button.selected, button.hovered) {
      (true, _) => "server-button-tile-selected",
      (_, true) => "server-button-tile-hover",
      _ => "server-button-tile",
   };
   for (path, color, id) in [
      (button.shape, back, Some(state)),
      (button.icon, front, None),
   ] {
      let mut layer = gpui::raw_div()?;
      gpui::style_div(&mut layer, |s| {
         s.set(s.at.position, gpui::POSITION_ABSOLUTE);
         s.length(s.at.inset[0], gpui_px(0.0));
         s.length(s.at.inset[3], gpui_px(0.0));
      });
      if let Some(id) = id {
         modal::set_div_id(&mut layer, id);
      }
      let mut svg = gpui::svg_any(path, gpui_px(BOX), color)?;
      gpui::push_any(&mut layer, &mut svg);
      cell = gpui::push_div(cell, layer);
   }
   if let Some(badge) = &button.badge {
      cell = gpui::push_div(cell, badge_div(badge)?);
   }
   gpui::pointing(&mut cell);
   if let Some(moves) = popout::moves() {
      modal::listen_mouse_move(&mut cell, moves, &MOVE_VTBLS[slot]);
   }
   let data = std::ptr::without_provenance_mut::<u8>(slot + 1);
   modal::listen_mouse_down(&mut cell, data, &PRESS_VTBL);
   Some(cell)
}

fn badge_div(badge: &Badge) -> Option<RawDiv> {
   const WHITE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
   const BLACK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
   let width = badge.width();
   let mut pill = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut pill, |s| {
      s.set(s.at.position, gpui::POSITION_ABSOLUTE);
      s.length(s.at.inset[0], gpui_px(BOX - BADGE));
      s.length(s.at.inset[3], gpui_px(BOX - width));
      s.length(s.at.size[0], gpui_px(width));
      s.length(s.at.size[1], gpui_px(BADGE));
      s.lengths(&s.at.corner_radii, gpui_px(BADGE / 2.0));
      s.set(s.at.justify_content, CENTER);
      s.set(s.at.align_items, CENTER);
      s.solid_background(gpui::argb_to_hsla(0xFF00_0000 | (badge.color & 0x00FF_FFFF)));
   });
   modal::set_div_id(&mut pill, "server-button-badge");
   let color = if badge.dark { BLACK } else { WHITE };
   Some(gpui::push_div(
      pill,
      popout::text_in(&badge.text, 12.0, 600.0, color, false, gpui_px)?,
   ))
}

/// What hides the corner a badge as wide as `badge` sits in, as a mask
/// definition, or nothing without one.
fn mask(badge: Option<f32>) -> String {
   badge.map_or_else(String::new, |width| {
      let (left, top) = (BOX - width - CUT, BOX - BADGE - CUT);
      let (wide, high) = (CUT.mul_add(2.0, width), CUT.mul_add(2.0, BADGE));
      format!(
         r##"<defs><mask id="cut" maskUnits="userSpaceOnUse" x="0" y="0" width="40" height="40"><rect width="40" height="40" fill="#fff"/><rect x="{left}" y="{top}" width="{wide}" height="{high}" rx="{}" fill="#000"/></mask></defs>"##,
         high / 2.0
      )
   })
}

fn masked(badge: Option<f32>, inner: &str) -> String {
   let on = if badge.is_some() {
      r#" mask="url(#cut)""#
   } else {
      ""
   };
   format!(
      r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40" viewBox="0 0 40 40">{}<g{on}>{inner}</g></svg>"#,
      mask(badge)
   )
}

fn shape_svg(badge: Option<f32>) -> String {
   masked(badge, &format!(r##"<path fill="#fff" d="{SHAPE}"/>"##))
}

/// `svg` in the middle of the square, less the badge's corner. `None` when it
/// is no SVG.
fn icon_svg(svg: &str, badge: Option<f32>) -> Option<String> {
   let from = svg.find("<svg")?;
   let rest = &svg[from + 4..];
   let (head, body) = rest.split_once('>')?;
   if head.ends_with('/') || !body.contains("</svg") {
      return None;
   }
   let mut head = head.to_owned();
   for name in ["width", "height", "x", "y"] {
      head = without(&head, name);
   }
   let at = (BOX - ICON) / 2.0;
   Some(masked(
      badge,
      &format!(r#"<svg x="{at}" y="{at}" width="{ICON}" height="{ICON}"{head}>{body}"#),
   ))
}

/// A tag's attributes without the one called `name`.
fn without(head: &str, name: &str) -> String {
   for quote in ['"', '\''] {
      let start = format!(" {name}={quote}");
      if let Some((before, rest)) = head.split_once(&start)
         && let Some((_, after)) = rest.split_once(quote)
      {
         return format!("{before}{after}");
      }
   }
   head.to_owned()
}

/// Redraws while a marker moves.
fn tick() {
   if TICKING.swap(true, Ordering::AcqRel) {
      return;
   }
   let spawned = std::thread::Builder::new()
      .name("sunbird-server-marker".to_owned())
      .spawn(|| {
         loop {
            std::thread::sleep(FRAME);
            let now = Instant::now();
            let moving = buttons().iter().flatten().any(|button| button.marker.moving(now));
            if !moving {
               // Before the last redraw, so a marker that starts now gets a
               // thread of its own.
               TICKING.store(false, Ordering::Release);
            }
            crate::server_list::invalidate();
            if !moving {
               return;
            }
         }
      });
   if spawned.is_err() {
      TICKING.store(false, Ordering::Release);
      crate::server_list::invalidate();
   }
}

/// Marks button `slot` as under the pointer or not.
fn hover(slot: usize, on: bool) -> bool {
   let now = Instant::now();
   let mut held = buttons();
   let Some(button) = held.get_mut(slot).and_then(Option::as_mut) else {
      return false;
   };
   if button.hovered == on {
      return false;
   }
   button.hovered = on;
   button.quiet &= on;
   let to = button.marker_height();
   let moves = button.marker.aim(to, now);
   drop(held);
   crate::server_list::invalidate();
   if moves {
      tick();
   }
   true
}

/// Watches the pointer leave button `slot`, at `bounds`, for the window's
/// edge.
fn watch(slot: usize, bounds: [f32; 4]) {
   let on = move || {
      phoenix_ui_desktop::pointer_in_window().is_some_and(|at| popout::inside(bounds, at))
   };
   // Where there is no reader, or the hover is not the real pointer's, only
   // moves tell.
   if !on() || WATCHING.swap(true, Ordering::AcqRel) {
      return;
   }
   let spawned = std::thread::Builder::new()
      .name("sunbird-server-hover".to_owned())
      .spawn(move || {
         while on() {
            std::thread::sleep(POLL);
         }
         WATCHING.store(false, Ordering::Release);
         hover(slot, false);
      });
   if spawned.is_err() {
      WATCHING.store(false, Ordering::Release);
   }
}

static PRESS_VTBL: RcFnVtbl = RcFnVtbl::zst(press as *const c_void);
/// One each: a mouse-move listener carries no data.
static MOVE_VTBLS: [RcFnVtbl; MAX] = [
   RcFnVtbl::zst(moved::<0> as *const c_void),
   RcFnVtbl::zst(moved::<1> as *const c_void),
   RcFnVtbl::zst(moved::<2> as *const c_void),
   RcFnVtbl::zst(moved::<3> as *const c_void),
];

/// # Safety
/// Called by GPUI with the Rust ABI of a mouse-move listener.
unsafe fn moved<const SLOT: usize>(
   _data: *const u8,
   _event: *const u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   _app: *mut u8,
) {
   let _ = panic::catch_unwind(|| {
      if phase != modal::PHASE_BUBBLE {
         return;
      }
      let on = modal::hovered(hitbox, window);
      if hover(SLOT, on)
         && on
         // SAFETY: this listener's live hitbox.
         && let Some(bounds) = unsafe { popout::bounds(hitbox) }
      {
         watch(SLOT, bounds);
      }
   });
}

/// Tells the plugin its button was pressed. `data` is the slot plus one.
///
/// # Safety
/// Called by GPUI with the Rust ABI of a mouse-down listener.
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
      let which = if double_click::right_press(event.cast()) {
         "right"
      } else if double_click::primary_press(event.cast()) {
         "left"
      } else {
         "middle"
      };
      // SAFETY: GPUI hands mouse listeners the live `&mut App`.
      unsafe { modal::stop_propagation(app) };
      let mut held = buttons();
      let Some(button) = data
         .addr()
         .checked_sub(1)
         .and_then(|slot| held.get_mut(slot)?.as_mut())
      else {
         return;
      };
      if let Some(at) = double_click::press_position(event.cast()) {
         button.pressed = at;
      }
      button.quiet = true;
      let (plugin, id) = (button.plugin.clone(), button.id.clone());
      drop(held);
      crate::server_list::invalidate();
      tell(plugin, &serde_json::json!({ "id": id, "button": which }));
   }));
}

/// Tells `plugin` that `row` of the menu of its button `id` was pressed.
pub fn row_pressed(plugin: String, id: &str, row: &str) {
   tell(plugin, &serde_json::json!({ "id": id, "row": row }));
}

/// Sends `payload` to `plugin` off the UI thread, which it may wait on.
fn tell(plugin: String, payload: &serde_json::Value) {
   static WORKER: OnceLock<Option<mpsc::Sender<(String, String)>>> = OnceLock::new();
   let worker = WORKER.get_or_init(|| {
      let (tx, rx) = mpsc::channel::<(String, String)>();
      std::thread::Builder::new()
         .name("sunbird-server-button".to_owned())
         .spawn(move || {
            while let Ok((plugin, payload)) = rx.recv() {
               for listener in crate::surfaces::of(Surface::Menus, KIND) {
                  if listener.plugin == plugin {
                     crate::surfaces::fire_event(&listener, &payload);
                  }
               }
            }
         })
         .inspect_err(|err| log::warn!("server button: no thread for presses: {err}"))
         .ok()
         .map(|_| tx)
   });
   if let Some(worker) = worker {
      let _ = worker.send((plugin, payload.to_string()));
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn an_icon_goes_in_the_middle_with_the_badge_cut_out() {
      let svg = r#"<svg width="24" height="24" viewBox="0 0 24 24"><path stroke-width="2" d="M0 0"/></svg>"#;
      let plain = icon_svg(svg, None).unwrap();
      assert!(plain.contains(
         r#"<g><svg x="7" y="7" width="26" height="26" viewBox="0 0 24 24"><path stroke-width="2""#
      ));
      assert!(!plain.contains("mask"));
      let cut = icon_svg(svg, Some(16.0)).unwrap();
      assert!(cut.contains(r#"<rect x="22" y="22" width="20" height="20" rx="10""#));
      assert!(cut.contains(r#"<g mask="url(#cut)">"#));
      assert!(icon_svg("Quest", None).is_none());
      assert!(icon_svg("<svg/>", None).is_none());
   }

   #[test]
   fn a_badge_grows_with_its_text() {
      let width = |text: &str| {
         Badge {
            text:  text.to_owned(),
            color: 0,
            dark:  false,
         }
         .width()
      };
      assert_eq!(["8", "12", "123", "1234"].map(width), [16.0, 22.0, 30.0, 37.0]);
   }

   #[test]
   fn a_marker_turns_back_from_where_it_is() {
      let start = Instant::now();
      let mut marker = Marker {
         from: 0.0,
         to:   0.0,
         at:   start,
      };
      assert!(marker.aim(20.0, start));
      assert!(!marker.aim(20.0, start));
      assert_eq!(marker.height(start), 0.0);
      let half = start + SLIDE / 2;
      assert!((marker.height(half) - 15.0).abs() < 0.01);
      assert!(marker.aim(0.0, half));
      assert!((marker.height(half) - 15.0).abs() < 0.01);
      assert!(marker.moving(half));
      assert_eq!(marker.height(half + SLIDE), 0.0);
      assert!(!marker.moving(half + SLIDE));
   }
}
