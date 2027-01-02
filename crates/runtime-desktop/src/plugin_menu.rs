//! A plugin's menu at its button, opened by `open-button-menu`:
//! Discord's own popout menu with rows that open more rows beside them while
//! the pointer is over them.
//!
//! A press outside it, Escape, a second press on its button, or a row that
//! does something closes it. A checkbox or a radio row leaves it open.

use std::{
   ffi::c_void,
   hash::{
      Hash as _,
      Hasher as _,
   },
   sync::{
      Arc,
      Mutex,
      MutexGuard,
      PoisonError,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
};

use phoenix_runtime::{
   ButtonStyle,
   PageEvent,
   PageKind,
   PageNode,
};

use crate::{
   gpui::{
      self,
      RawDiv,
      RcFnVtbl,
      gpui_px,
   },
   modal,
   popout::{
      self,
      Colors,
      token,
   },
};

/// As deep as rows inside rows go, and the most rows one level draws: both fit
/// the word a listener carries.
const MAX_DEPTH: usize = 8;
const MAX_ROWS: usize = 1000;
const PADDING: f32 = 8.0;
const ROW: f32 = 34.0;
/// A row with a checkbox, a radio button or an arrow.
const MARKED_ROW: f32 = 36.0;
const RULE: f32 = 17.0;
const SEARCH: f32 = 32.0;
/// How tall Discord's own field is, of which a menu shows the middle.
const FIELD: f32 = 40.0;
const SLIDER: f32 = 48.0;
const MIN_WIDTH: f32 = 180.0;
const SEARCH_WIDTH: f32 = 244.0;
const MAX_WIDTH: f32 = 320.0;
/// The tallest a level beside another is.
const SIDE_HEIGHT: f32 = 360.0;
/// How far a level lies over the one it opened from.
const OVERLAP: f32 = 4.0;
/// Between a menu and the window's edge.
const EDGE: f32 = 8.0;
const LABEL: f32 = 14.0;
const WEIGHT: f32 = 500.0;
const ARROW: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M9.3 5.3a1 1 0 0 0 0 1.4l5.29 5.3-5.3 5.3a1 1 0 1 0 1.42 1.4l6-6a1 1 0 0 0 0-1.4l-6-6a1 1 0 0 0-1.42 0Z"/></svg>"#;

type Sink = Arc<dyn Fn(PageEvent) + Send + Sync>;

static OPEN: Mutex<Option<Open>> = Mutex::new(None);
/// Where each plugin button was when it was last pressed.
static BUTTONS: Mutex<Vec<(u64, [f32; 4])>> = Mutex::new(Vec::new());
/// Whether the press being handled is on one of the open menu's levels.
static ON_CARD: AtomicBool = AtomicBool::new(false);
/// The button whose menu the press being handled closed, which should not open
/// it again.
static CLOSED: Mutex<Option<u64>> = Mutex::new(None);

static CARD_VTBL: RcFnVtbl = RcFnVtbl::zst(card_press as *const c_void);
static AFTER_VTBL: RcFnVtbl = RcFnVtbl::zst(after_press as *const c_void);
static ROW_VTBL: RcFnVtbl = RcFnVtbl::zst(row_press as *const c_void);
static MOVE_VTBL: RcFnVtbl = RcFnVtbl::zst(row_move as *const c_void);

struct Open {
   page:   u64,
   button: u64,
   /// Where the button is, as left, top, width and height.
   under:  [f32; 4],
   rows:   Arc<Vec<Row>>,
   /// The rows whose own rows are shown, from the first level on.
   path:   Vec<Step>,
   /// The level and row the pointer was last over.
   over:   Option<(usize, usize)>,
   /// What was typed in the search field of each level.
   typed:  [String; MAX_DEPTH],
   /// The node of the page whose menu it is, on a page that stays when the
   /// menu closes.
   node:   Option<u32>,
}

#[derive(Clone, Copy, PartialEq)]
struct Step {
   row: usize,
   /// Where the row is.
   at:  [f32; 4],
}

#[derive(Clone)]
enum Row {
   Item {
      key:      u32,
      label:    String,
      danger:   bool,
      disabled: bool,
      rows:     Arc<Vec<Self>>,
   },
   Check {
      key:   u32,
      label: String,
      on:    bool,
   },
   Pick {
      key:   u32,
      value: String,
      label: String,
      on:    bool,
   },
   Heading(String),
   Rule,
   Search(PageNode),
   Slider(PageNode),
}

impl Row {
   fn height(&self) -> f32 {
      match self {
         Self::Item { rows, .. } if rows.is_empty() => ROW,
         Self::Item { .. } | Self::Check { .. } | Self::Pick { .. } => MARKED_ROW,
         Self::Heading(_) => ROW,
         Self::Rule => RULE,
         Self::Search(_) => SEARCH,
         Self::Slider(_) => SLIDER,
      }
   }

   fn width(&self) -> f32 {
      let wide = |label: &str, mark: f32| {
         // Medium weight letters are a little wider than the measured ones.
         crate::tab_bar::wide(label, LABEL).mul_add(1.05, 4.0f32.mul_add(PADDING, mark))
      };
      match self {
         Self::Item { label, rows, .. } if rows.is_empty() => wide(label, 0.0),
         Self::Item { label, .. } | Self::Check { label, .. } | Self::Pick { label, .. } => {
            wide(label, 28.0)
         },
         Self::Heading(label) => wide(label, 0.0),
         Self::Search(_) | Self::Slider(_) => SEARCH_WIDTH,
         Self::Rule => 0.0,
      }
   }

   fn named(&self, query: &str) -> bool {
      match self {
         Self::Item { label, .. } | Self::Check { label, .. } | Self::Pick { label, .. } => {
            label.to_lowercase().contains(query)
         },
         _ => true,
      }
   }

   /// Whether the pointer lights it up.
   const fn lights(&self) -> bool {
      matches!(
         self,
         Self::Item {
            disabled: false,
            ..
         } | Self::Check { .. }
            | Self::Pick { .. }
      )
   }
}

fn open_menu() -> MutexGuard<'static, Option<Open>> {
   OPEN.lock().unwrap_or_else(PoisonError::into_inner)
}

fn buttons() -> MutexGuard<'static, Vec<(u64, [f32; 4])>> {
   BUTTONS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The rows of a level: `nodes` as the menu draws them, anything else left out.
fn rows(nodes: &[PageNode], depth: usize) -> Vec<Row> {
   let mut out = Vec::new();
   for node in nodes {
      match &node.kind {
         PageKind::Button {
            label,
            style,
            disabled,
            ..
         } => {
            out.push(Row::Item {
               key:      node.key,
               label:    label.clone(),
               danger:   matches!(style, ButtonStyle::Danger),
               disabled: *disabled,
               rows:     Arc::default(),
            });
         },
         PageKind::ContextMenu | PageKind::ClickMenu => {
            let Some((
               PageNode {
                  key,
                  kind:
                     PageKind::Button {
                        label,
                        style,
                        disabled,
                        ..
                     },
                  ..
               },
               under,
            )) = node.children.split_first()
            else {
               continue;
            };
            out.push(Row::Item {
               key:      *key,
               label:    label.clone(),
               danger:   matches!(style, ButtonStyle::Danger),
               disabled: *disabled,
               rows:     Arc::new(if depth + 1 < MAX_DEPTH {
                  rows(under, depth + 1)
               } else {
                  Vec::new()
               }),
            });
         },
         PageKind::Checkbox { label, checked } => {
            out.push(Row::Check {
               key:   node.key,
               label: label.clone(),
               on:    *checked,
            });
         },
         PageKind::Radio { entries, selected } => {
            out.extend(entries.iter().map(|entry| {
               Row::Pick {
                  key:   node.key,
                  value: entry.value.clone(),
                  label: entry.label.clone(),
                  on:    selected.as_ref() == Some(&entry.value),
               }
            }));
         },
         PageKind::Text { text, .. } => out.push(Row::Heading(text.clone())),
         PageKind::Divider => out.push(Row::Rule),
         PageKind::Input { .. } => out.push(Row::Search(node.clone())),
         PageKind::Slider { .. } => out.push(Row::Slider(node.clone())),
         PageKind::Column { .. } => out.extend(rows(&node.children, depth)),
         _ => {},
      }
   }
   out.truncate(MAX_ROWS);
   out
}

fn root_rows(root: &PageNode) -> Arc<Vec<Row>> {
   Arc::new(rows(std::slice::from_ref(root), 0))
}

/// Remembers where plugin button `id` was pressed. False when this press
/// closed the button's menu, so it should do nothing more.
///
/// # Safety
/// `hitbox` is the live `&Hitbox` GPUI handed a mouse listener.
pub unsafe fn button_pressed(id: u64, hitbox: *const c_void) -> bool {
   // SAFETY: the caller's contract.
   if let Some(at) = unsafe { popout::bounds(hitbox) } {
      let mut buttons = buttons();
      buttons.retain(|(held, _)| *held != id);
      buttons.push((id, at));
   }
   CLOSED.lock().unwrap_or_else(PoisonError::into_inner).take() != Some(id)
}

/// Whether header button `id`'s menu is open, which draws the button lit and
/// without its tooltip.
pub fn open_under(id: u64) -> bool {
   open_menu().as_ref().is_some_and(|open| open.button == id)
}

/// Opens `root` as wasm page `page` under header button `button`. False when
/// this build can't, or the button was never pressed.
pub fn open(page: u64, button: u64, root: &PageNode) -> bool {
   let under = buttons()
      .iter()
      .find(|(held, _)| *held == button)
      .map(|(_, at)| *at);
   let Some(under) = under.filter(|_| popout::ready()) else {
      return false;
   };
   let old = open_menu().replace(Open {
      page,
      button,
      under,
      rows: root_rows(root),
      path: Vec::new(),
      over: None,
      typed: Default::default(),
      node: None,
   });
   if let Some(old) = old {
      closed(&old);
   }
   modal::refresh_overlays();
   true
}

/// Opens the menu of context menu `node` of wasm page `page` where the pointer
/// was pressed.
pub fn open_at(page: u64, node: &PageNode, (x, y): (f32, f32)) {
   if !popout::ready() {
      return;
   }
   let old = open_menu().replace(Open {
      page,
      button: 0,
      under: [x, y, 0.0, 0.0],
      rows: menu_rows(node),
      path: Vec::new(),
      over: None,
      typed: Default::default(),
      node: Some(node.key),
   });
   if let Some(old) = old {
      closed(&old);
   }
   modal::refresh_overlays();
}

/// The rows of context menu `node`, whose first child is what has the menu.
fn menu_rows(node: &PageNode) -> Arc<Vec<Row>> {
   Arc::new(rows(node.children.get(1..).unwrap_or_default(), 0))
}

/// Draws the menu [`open_at`] opened on page `page` as `root` has it now, or
/// closes it when that no longer does.
pub fn update_from(page: u64, root: Option<&PageNode>) {
   fn find(node: &PageNode, key: u32) -> Option<&PageNode> {
      if node.key == key {
         return Some(node);
      }
      node.children.iter().find_map(|child| find(child, key))
   }
   let mut menu = open_menu();
   let Some(open) = menu.as_mut().filter(|open| open.page == page) else {
      return;
   };
   let Some(key) = open.node else {
      return;
   };
   match root.and_then(|root| find(root, key)) {
      Some(node) => open.rows = menu_rows(node),
      None => *menu = None,
   }
   drop(menu);
   modal::refresh_overlays();
}

/// Draws page `page` from `root` when it is the open menu. False when it isn't.
pub fn update(page: u64, root: &PageNode) -> bool {
   let rows = root_rows(root);
   let found = open_menu()
      .as_mut()
      .filter(|open| open.page == page && open.node.is_none())
      .map(|open| open.rows = rows)
      .is_some();
   if found {
      modal::refresh_overlays();
   }
   found
}

/// Closes page `page` for its plugin. False when it isn't the open menu.
pub fn close_page(page: u64) -> bool {
   let found = open_menu().take_if(|open| open.page == page && open.node.is_none()).is_some();
   if found {
      modal::recycle_page_later(None, &[page]);
      modal::refresh_overlays();
   }
   found
}

/// Closes the menu for the user. False when none is open.
pub fn close() -> bool {
   let old = open_menu().take();
   let Some(old) = old else {
      return false;
   };
   closed(&old);
   modal::refresh_overlays();
   true
}

fn closed(old: &Open) {
   if old.node.is_some() {
      return;
   }
   let page = old.page;
   modal::recycle_page_later(None, &[page]);
   modal::page_work(move || phoenix_runtime::wasm_page_event(page, PageEvent::Dismissed));
}

/// A level as this frame draws it.
struct Level {
   rows:  Arc<Vec<Row>>,
   query: String,
   /// The row whose rows are the next level, or else the one under the pointer.
   lit:   Option<usize>,
   at:    (f32, f32),
   size:  (f32, f32),
   /// Its rows are taller than it.
   long:  bool,
}

impl Level {
   fn shown(&self) -> impl Iterator<Item = (usize, &Row)> {
      shown(&self.rows, &self.query)
   }
}

/// The rows of a level its search field leaves, by their place in it.
fn shown<'rows>(rows: &'rows [Row], query: &str) -> impl Iterator<Item = (usize, &'rows Row)> {
   let query = query.trim().to_lowercase();
   rows
      .iter()
      .enumerate()
      .filter(move |(_, row)| row.named(&query))
}

/// Where the menu's levels go in a `window`.
fn levels(open: &Open, window: (f32, f32)) -> Vec<Level> {
   let mut out = Vec::<Level>::new();
   let mut rows = Arc::clone(&open.rows);
   for depth in 0..MAX_DEPTH {
      let query = open.typed[depth].clone();
      let step = open.path.get(depth).copied();
      let width = rows
         .iter()
         .map(Row::width)
         .fold(MIN_WIDTH, f32::max)
         .min(MAX_WIDTH);
      let full = shown(&rows, &query).fold(2.0 * PADDING, |sum, (_, row)| sum + row.height());
      let tallest = 2.0f32.mul_add(-EDGE, window.1);
      let height = full.min(if depth == 0 {
         tallest
      } else {
         SIDE_HEIGHT.min(tallest)
      });
      let (x, y) = match depth.checked_sub(1).and_then(|above| open.path.get(above)) {
         None => {
            let [left, top, across, down] = open.under;
            let under = top + down;
            if under + height + EDGE > window.1 && top - height >= EDGE {
               // Over a button at the foot of the window, from its left edge.
               (left, top - height)
            } else if across <= 0.0 {
               // At the pointer.
               (left, under)
            } else {
               ((across - width).mul_add(0.5, left), under)
            }
         },
         Some(Step { at, .. }) => {
            let [left, top, across, _] = *at;
            let after = left + across + PADDING - OVERLAP;
            let before = left - PADDING + OVERLAP - width;
            let fits = after + width + EDGE <= window.0 || before < EDGE;
            (if fits { after } else { before }, top - PADDING - 1.0)
         },
      };
      out.push(Level {
         rows: Arc::clone(&rows),
         query,
         lit: step.map(|step| step.row).or_else(|| {
            open
               .over
               .filter(|(level, _)| *level == depth)
               .map(|(_, row)| row)
         }),
         at: (
            x.min(window.0 - width - EDGE).max(EDGE),
            y.min(window.1 - height - EDGE).max(0.0),
         ),
         size: (width, height),
         long: full > height,
      });
      let next = step.and_then(|step| {
         match rows.get(step.row) {
            Some(Row::Item { rows, .. }) if !rows.is_empty() => Some(Arc::clone(rows)),
            _ => None,
         }
      });
      match next {
         Some(next) => rows = next,
         None => break,
      }
   }
   out
}

/// The open menu, over the window.
///
/// # Safety
/// Called during a view's render with its live `window` and `app` pointers.
pub unsafe fn build(window: *mut c_void, app: *mut c_void) -> Option<RawDiv> {
   let room = crate::floating_panels::window_size().unwrap_or((f32::MAX, f32::MAX));
   let (page, levels) = open_menu()
      .as_ref()
      .map(|open| (open.page, levels(open, room)))?;
   modal::register_dismiss("sunbird-menu", window, app);
   let mut stack = gpui::raw_div()?;
   gpui::style_div(&mut stack, |s| {
      s.set(s.at.position, gpui::POSITION_ABSOLUTE);
      s.lengths(&s.at.inset, gpui_px(0.0));
   });
   let colors = Colors::now();
   for (depth, level) in levels.iter().enumerate() {
      let mut frame = gpui::raw_div()?;
      gpui::style_div(&mut frame, |s| {
         s.set(s.at.position, gpui::POSITION_ABSOLUTE);
         s.length(s.at.inset[0], gpui_px(level.at.1));
         s.length(s.at.inset[3], gpui_px(level.at.0));
      });
      let card = card(page, depth, level, &colors, window, app)?;
      stack = gpui::push_div(stack, gpui::push_div(frame, card));
   }
   // The last one drawn hears a press after the cards have.
   let mut after = gpui::raw_div()?;
   gpui::style_div(&mut after, |s| {
      s.set(s.at.position, gpui::POSITION_ABSOLUTE);
      s.lengths(&s.at.size, gpui_px(0.0));
   });
   modal::listen_mouse_down(&mut after, std::ptr::dangling_mut::<u8>(), &AFTER_VTBL);
   Some(gpui::push_div(stack, after))
}

/// What a menu is filled with.
fn surface() -> [f32; 4] {
   let palette = crate::mana_theme::sunbird_palette().bg_surface;
   let mut surface = token(
      "background-surface-higher",
      crate::mana_theme::color_to_hsla(palette, None),
   );
   // Discord's own may be see-through under a theme, over the chat.
   surface[3] = 1.0;
   surface
}

fn card(
   page: u64,
   depth: usize,
   level: &Level,
   colors: &Colors,
   window: *mut c_void,
   app: *mut c_void,
) -> Option<RawDiv> {
   let surface = surface();
   let mut card = gpui::v_stack(0.0)?;
   gpui::style_div(&mut card, |s| {
      s.length(s.at.size[0], gpui_px(level.size.0));
      s.lengths(&s.at.padding, gpui_px(PADDING));
      s.lengths(&s.at.corner_radii, gpui_px(8.0));
      s.lengths(&s.at.border_widths, gpui_px(1.0));
      s.hsla(s.at.border_color, colors.border);
      s.hsla(s.at.text_color, colors.text);
      s.solid_background(surface);
   });
   // The title bar behind it would take a press to move the window.
   crate::toolbar::block_behind(&mut card);
   modal::swallow_presses(&mut card);
   modal::listen_mouse_down(&mut card, std::ptr::dangling_mut::<u8>(), &CARD_VTBL);
   let mut list = gpui::v_stack(0.0)?;
   for (index, row) in level.shown() {
      let under = level.lit == Some(index) && row.lights();
      if let Some(line) = line(
         page,
         (depth, index),
         row,
         under,
         level.size.0,
         colors,
         (window, app),
      ) {
         list = gpui::push_div(list, line);
      }
   }
   if level.long {
      let rows = 2.0f32.mul_add(-PADDING, level.size.1);
      list = modal::scrollable(list, &format!("sunbird-menu-{page}-{depth}"), rows);
   }
   Some(gpui::push_div(card, list))
}

/// A row's level and place in it, and what it was drawn as, as the word its
/// listeners carry.
const fn slot((depth, index): (usize, usize), mark: u32) -> *mut u8 {
   std::ptr::without_provenance_mut((mark as usize) << 32 | (index * MAX_DEPTH + depth + 1))
}

/// The place and the mark [`slot`] put in a word.
fn unslot(data: *const u8) -> Option<((usize, usize), u32)> {
   let word = (data.addr() & 0xFFFF_FFFF).checked_sub(1)?;
   let mark = u32::try_from(data.addr() >> 32).ok()?;
   Some(((word % MAX_DEPTH, word / MAX_DEPTH), mark))
}

/// What tells a row of page `page` from one that takes its place while the
/// pointer is on it.
fn mark(page: u64, row: &Row) -> u32 {
   let mut hash = std::hash::DefaultHasher::new();
   page.hash(&mut hash);
   match row {
      Row::Item { key, label, .. } | Row::Check { key, label, .. } => (key, label).hash(&mut hash),
      Row::Pick {
         key, value, label, ..
      } => (key, value, label).hash(&mut hash),
      Row::Heading(label) => label.hash(&mut hash),
      Row::Rule | Row::Search(_) | Row::Slider(_) => {},
   }
   (hash.finish() >> 32) as u32
}

/// The row a listener's word was made for, and its place, while the open menu
/// still has it there.
fn row_of(open: &Open, data: *const u8) -> Option<((usize, usize), Row)> {
   let (place, drawn) = unslot(data)?;
   let row = row_at(open, place)?;
   (mark(open.page, &row) == drawn).then_some((place, row))
}

fn line(
   page: u64,
   place: (usize, usize),
   row: &Row,
   lit: bool,
   width: f32,
   colors: &Colors,
   (window, app): (*mut c_void, *mut c_void),
) -> Option<RawDiv> {
   let inner = 2.0f32.mul_add(-PADDING, width) - 2.0;
   match row {
      Row::Rule => return popout::parting(colors),
      Row::Search(node) => {
         let depth = place.0;
         let sink: Sink = Arc::new(move |event| {
            if let PageEvent::Typed(_, text) = event {
               typed(page, depth, text);
            }
         });
         return search(
            control(page, node, inner, FIELD, &sink, window, app)?,
            colors,
         );
      },
      Row::Slider(node) => {
         let sink: Sink = Arc::new(move |event| phoenix_runtime::wasm_page_event(page, event));
         return control(page, node, inner, SLIDER, &sink, window, app);
      },
      _ => {},
   }
   let danger = matches!(row, Row::Item { danger: true, .. });
   let (fill, text) = if lit {
      crate::elements::menu_row(danger)
   } else {
      (None, None)
   };
   let mut line = gpui::h_row(8.0, false)?;
   gpui::style_div(&mut line, |s| {
      s.length(s.at.size[0], gpui::W_FULL);
      s.length(s.at.size[1], gpui_px(row.height()));
      s.lengths(&[s.at.padding[1], s.at.padding[3]], gpui_px(PADDING));
      s.lengths(&s.at.corner_radii, gpui_px(4.0));
      // Keeps its height in a menu long enough to scroll.
      s.float(s.at.flex_shrink, 0.0);
      if lit {
         s.solid_background(fill.unwrap_or(colors.hover));
      }
   });
   let (label, mut color) = match row {
      Row::Heading(label) => (label, colors.muted),
      Row::Item {
         label,
         danger: true,
         ..
      } => {
         let danger = crate::mana_theme::sunbird_palette().danger;
         let plain = crate::mana_theme::color_to_hsla(danger, None);
         (
            label,
            text.unwrap_or_else(|| token("text-feedback-critical", plain)),
         )
      },
      Row::Item { label, .. } | Row::Check { label, .. } | Row::Pick { label, .. } if lit => {
         (
            label,
            text.unwrap_or_else(|| token("text-strong", colors.strong)),
         )
      },
      Row::Item { label, .. } | Row::Check { label, .. } | Row::Pick { label, .. } => {
         (label, token("text-default", colors.strong))
      },
      Row::Rule | Row::Search(_) | Row::Slider(_) => return None,
   };
   if matches!(row, Row::Item { disabled: true, .. }) {
      color[3] *= 0.5;
   }
   let slot = slot(place, mark(page, row));
   if let Some(moves) = popout::moves() {
      modal::listen_mouse_move_as(&mut line, moves, slot, &MOVE_VTBL);
   }
   if row.lights() {
      gpui::pointing(&mut line);
      modal::listen_mouse_down(&mut line, slot, &ROW_VTBL);
   }
   line = gpui::push_div(
      line,
      popout::text_in(label, LABEL, WEIGHT, color, true, gpui_px)?,
   );
   match row {
      Row::Check { on, .. } => line = gpui::push_div(line, popout::checkbox(*on, colors)?),
      Row::Pick { on, .. } => line = gpui::push_div(line, radio(*on, colors, gpui_px)?),
      Row::Item { rows, .. } if !rows.is_empty() => {
         if let Some(mut arrow) = crate::tab_bar::registered(ARROW)
            .and_then(|path| gpui::svg_any(path, gpui_px(18.0), color))
         {
            gpui::push_any(&mut line, &mut arrow);
         }
      },
      _ => {},
   }
   Some(line)
}

/// Discord's radio button, a ring that a dot fills once picked,
/// with `px` for its lengths.
pub fn radio(on: bool, colors: &Colors, px: fn(f32) -> u64) -> Option<RawDiv> {
   const CENTER: u8 = 4;
   let brand = token(
      "radio-background-selected-default",
      token("background-brand", colors.strong),
   );
   let mut ring = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut ring, |s| {
      s.lengths(&s.at.size, px(18.0));
      s.lengths(&s.at.corner_radii, px(9.0));
      s.float(s.at.flex_shrink, 0.0);
      s.set(s.at.justify_content, CENTER);
      s.set(s.at.align_items, CENTER);
      if on {
         s.solid_background(brand);
      } else {
         s.lengths(&s.at.border_widths, px(1.0));
         s.hsla(s.at.border_color, colors.icon);
      }
   });
   if !on {
      return Some(ring);
   }
   let mut dot = gpui::raw_div()?;
   gpui::style_div(&mut dot, |s| {
      s.lengths(&s.at.size, px(8.0));
      s.lengths(&s.at.corner_radii, px(4.0));
      s.float(s.at.flex_shrink, 0.0);
      s.solid_background([0.0, 0.0, 1.0, 1.0]);
   });
   Some(gpui::push_div(ring, dot))
}

/// Discord's small search field around its usual `field`, which is taller and
/// has no icon: only its middle shows, past the icon.
fn search(field: RawDiv, colors: &Colors) -> Option<RawDiv> {
   const LENS: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2"><circle cx="10" cy="10" r="7"/><path d="m15.5 15.5 5 5" stroke-linecap="round"/></svg>"##;
   const CENTER: u8 = 4;
   const OVERFLOW_HIDDEN: u8 = 2;
   const FROM: f32 = 18.0;
   let place = |left: f32, top: f32| -> Option<RawDiv> {
      let mut placed = gpui::h_row(0.0, false)?;
      gpui::style_div(&mut placed, |s| {
         s.set(s.at.position, gpui::POSITION_ABSOLUTE);
         s.length(s.at.inset[0], gpui_px(top));
         s.length(s.at.inset[3], gpui_px(left));
      });
      Some(placed)
   };
   let mut frame = gpui::raw_div()?;
   gpui::style_div(&mut frame, |s| {
      s.length(s.at.size[0], gpui::W_FULL);
      s.length(s.at.size[1], gpui_px(SEARCH));
      s.float(s.at.flex_shrink, 0.0);
      s.lengths(&s.at.corner_radii, gpui_px(8.0));
      s.lengths(&s.at.border_widths, gpui_px(1.0));
      s.hsla(
         s.at.border_color,
         token("input-border-default", colors.border),
      );
      s.set(s.at.overflow_x, OVERFLOW_HIDDEN);
      s.set(s.at.overflow_y, OVERFLOW_HIDDEN);
   });
   let mut held = place(FROM, (SEARCH - FIELD) / 2.0 - 1.0)?;
   gpui::style_div(&mut held, |s| s.length(s.at.inset[1], gpui_px(-2.0)));
   frame = gpui::push_div(frame, gpui::push_div(held, field));
   // Over the field's own left edge.
   let surface = surface();
   let mut under = place(0.0, 0.0)?;
   gpui::style_div(&mut under, |s| {
      s.length(s.at.size[0], gpui_px(FROM + 9.0));
      s.length(s.at.size[1], gpui_px(SEARCH - 2.0));
      s.lengths(&[s.at.corner_radii[0], s.at.corner_radii[3]], gpui_px(7.0));
      s.solid_background(surface);
   });
   let mut end = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut end, |s| {
      s.length(s.at.size[0], gpui::W_FULL);
      s.length(s.at.size[1], gpui::W_FULL);
      s.length(s.at.padding[3], gpui_px(7.0));
      s.set(s.at.align_items, CENTER);
      s.solid_background(token("input-background-default", surface));
   });
   if let Some(mut icon) = crate::tab_bar::registered(LENS)
      .and_then(|path| gpui::svg_any(path, gpui_px(16.0), colors.icon))
   {
      gpui::push_any(&mut end, &mut icon);
   }
   Some(gpui::push_div(frame, gpui::push_div(under, end)))
}

/// A search field or a slider, drawn as a page draws it.
fn control(
   page: u64,
   node: &PageNode,
   width: f32,
   height: f32,
   sink: &Sink,
   window: *mut c_void,
   app: *mut c_void,
) -> Option<RawDiv> {
   let mut held = gpui::raw_div()?;
   gpui::style_div(&mut held, |s| {
      s.length(s.at.size[0], gpui::W_FULL);
      s.length(s.at.size[1], gpui_px(height));
      s.float(s.at.flex_shrink, 0.0);
   });
   Some(gpui::push_div(
      held,
      modal::menu_control(page, node, width, sink, window, app)?,
   ))
}

/// Filters level `depth` by `text`, typed in its search field.
fn typed(page: u64, depth: usize, text: String) {
   if let Some(open) = open_menu().as_mut().filter(|open| open.page == page) {
      open.path.truncate(depth);
      open.over = None;
      if let Some(typed) = open.typed.get_mut(depth) {
         *typed = text;
      }
   }
   modal::refresh_overlays();
}

/// Row `index` of level `depth` in the open menu.
fn row_at(open: &Open, (depth, index): (usize, usize)) -> Option<Row> {
   let mut rows = &open.rows;
   for step in open.path.get(..depth)? {
      match rows.get(step.row)? {
         Row::Item { rows: under, .. } => rows = under,
         _ => return None,
      }
   }
   rows.get(index).cloned()
}

/// Lights up the row the pointer is on, and shows its rows.
fn point(open: &mut Open, place: (usize, usize), row: &Row, at: [f32; 4]) -> bool {
   let (depth, index) = place;
   if open.over == Some(place) && open.path.len() <= depth + 1 {
      return false;
   }
   let step = Step { row: index, at };
   let shows = matches!(row, Row::Item { rows, disabled: false, .. } if !rows.is_empty());
   let had = (open.over, open.path.clone());
   // Back on the row from its own rows, which stay as they are.
   if shows && open.path.get(depth).is_some_and(|held| held.row == index) {
      open.path.truncate(depth + 1);
   } else {
      open.path.truncate(depth);
      for typed in open.typed.iter_mut().skip(depth + 1) {
         typed.clear();
      }
      if shows {
         open.path.push(step);
      }
   }
   open.over = Some(place);
   had != (open.over, open.path.clone())
}

/// # Safety
/// Called by GPUI with the Rust ABI of a mouse-move listener.
unsafe fn row_move(
   data: *const u8,
   _event: *const u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   _app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase != modal::PHASE_BUBBLE || !modal::hovered(hitbox, window) {
         return;
      }
      // SAFETY: this listener's live hitbox.
      let Some(at) = (unsafe { popout::bounds(hitbox) }) else {
         return;
      };
      let moved = open_menu().as_mut().is_some_and(|open| {
         row_of(open, data).is_some_and(|(place, row)| point(open, place, &row, at))
      });
      if moved {
         modal::refresh_overlays();
      }
   });
}

/// Does what the pressed row does.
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
      if phase != modal::PHASE_BUBBLE
         || !modal::hovered(hitbox, window)
         || !crate::double_click::primary_press(event.cast())
      {
         return;
      }
      // SAFETY: GPUI hands mouse listeners the live `&mut App`.
      unsafe { modal::stop_propagation(app) };
      let found = open_menu().as_ref().and_then(|open| {
         let (_, row) = row_of(open, data)?;
         Some((open.page, row))
      });
      let Some((page, row)) = found else {
         return;
      };
      let (event, closes) = match row {
         Row::Item {
            key,
            disabled: false,
            ..
         } => (PageEvent::Pressed(key), true),
         Row::Check { key, on, .. } => (PageEvent::Toggled(key, !on), false),
         Row::Pick { key, value, .. } => (PageEvent::Typed(key, value), false),
         _ => return,
      };
      modal::page_work(move || phoenix_runtime::wasm_page_event(page, event));
      if closes {
         close();
      }
   });
}

/// Notes a press on one of the menu's levels.
///
/// # Safety
/// Called by GPUI with the Rust ABI of a mouse-down listener.
unsafe fn card_press(
   _data: *const u8,
   _event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   _app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase == modal::PHASE_CAPTURE && modal::hovered(hitbox, window) {
         ON_CARD.store(true, Ordering::Release);
      }
   });
}

/// Closes the menu on a press none of its levels took. The press still reaches
/// what it landed on.
///
/// # Safety
/// Called by GPUI with the Rust ABI of a mouse-down listener.
unsafe fn after_press(
   _data: *const u8,
   event: *mut u8,
   phase: u8,
   _hitbox: *const c_void,
   _window: *const c_void,
   _app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase != modal::PHASE_CAPTURE || ON_CARD.swap(false, Ordering::AcqRel) {
         return;
      }
      let held = open_menu().as_ref().map(|open| (open.button, open.under));
      let Some((button, under)) = held else {
         return;
      };
      close();
      let again = crate::double_click::press_position(event.cast())
         .is_some_and(|press| popout::inside(under, press));
      *CLOSED.lock().unwrap_or_else(PoisonError::into_inner) = again.then_some(button);
   });
}

#[cfg(test)]
mod tests {
   use super::*;

   fn over(open: &mut Open, place: (usize, usize), at: [f32; 4]) -> bool {
      row_at(open, place).is_some_and(|row| point(open, place, &row, at))
   }

   fn item(label: &str, under: Vec<Row>) -> Row {
      Row::Item {
         key:      1,
         label:    label.to_owned(),
         danger:   false,
         disabled: false,
         rows:     Arc::new(under),
      }
   }

   fn menu() -> Open {
      Open {
         page:   1,
         button: 1,
         under:  [900.0, 4.0, 24.0, 24.0],
         rows:   Arc::new(vec![
            item("Log", Vec::new()),
            item("Themes", vec![item("Edit", vec![item("Deep", Vec::new())])]),
            item("Plugins", vec![
               item("One", Vec::new()),
               item("Two", Vec::new()),
            ]),
         ]),
         path:   Vec::new(),
         over:   None,
         typed:  Default::default(),
         node:   None,
      }
   }

   const WINDOW: (f32, f32) = (1000.0, 800.0);

   #[test]
   fn a_menu_goes_under_its_button_and_its_rows_beside_it() {
      let mut open = menu();
      let first = levels(&open, WINDOW);
      assert_eq!(first.len(), 1);
      assert_eq!(first[0].at.1, 28.0);
      // Centred on the button, unless the window ends first.
      assert_eq!(
         first[0].at.0,
         (912.0 - first[0].size.0 / 2.0).min(992.0 - first[0].size.0)
      );
      let left = first[0].at.0;
      over(&mut open, (0, 1), [left + 8.0, 70.0, 160.0, 36.0]);
      let both = levels(&open, WINDOW);
      assert_eq!(both.len(), 2);
      // No room on the right, so on the left, over the edge a little.
      assert_eq!(both[1].at.0 + both[1].size.0, left + OVERLAP);
      assert_eq!(both[1].at.1, 61.0);
      assert_eq!(both[0].lit, Some(1));
   }

   #[test]
   fn pointing_at_another_row_swaps_what_is_beside_it() {
      let mut open = menu();
      assert!(over(&mut open, (0, 1), [0.0; 4]));
      assert!(over(&mut open, (1, 0), [0.0; 4]));
      assert_eq!(open.path.len(), 2);
      assert!(!over(&mut open, (1, 0), [0.0; 4]));
      // Back on the row it came from, the level after it stays.
      assert!(over(&mut open, (0, 1), [0.0; 4]));
      assert_eq!(open.path.len(), 1);
      assert!(over(&mut open, (0, 0), [0.0; 4]));
      assert!(open.path.is_empty());
      assert!(!over(&mut open, (3, 0), [0.0; 4]));
   }

   #[test]
   fn a_search_leaves_the_rows_it_names() {
      let rows = [
         item("Alpha", Vec::new()),
         Row::Rule,
         item("Beta", Vec::new()),
      ];
      let found: Vec<usize> = shown(&rows, " ALP").map(|(index, _)| index).collect();
      assert_eq!(found, [0, 1]);
   }

   #[test]
   fn a_press_reaches_only_the_row_it_was_drawn_for() {
      let mut open = menu();
      let word = slot((0, 0), mark(open.page, &open.rows[0]));
      assert!(row_of(&open, word).is_some());
      open.rows = Arc::new(vec![item("Another", Vec::new())]);
      assert!(row_of(&open, word).is_none());
   }

   #[test]
   fn a_row_keeps_its_place_in_a_word() {
      for place in [(0, 0), (7, 0), (3, MAX_ROWS - 1)] {
         assert_eq!(unslot(slot(place, u32::MAX)), Some((place, u32::MAX)));
      }
      assert_eq!(unslot(std::ptr::null()), None);
   }
}
