//! Panels plugins add to the user area above the account row
//! (`phoenix.ui.addUserPanel`, and `ui.add-user-panel` for wasm plugins): an
//! image beside a title over a subtitle, a progress bar and a row of buttons.
//!
//! The detour on the user panel render only marks the thread while the render
//! runs. The render names its panel stack `user-panels` through `Div::id` (from
//! 2.0.101321 the div around it, `user-panels-host`), and
//! the composer's `Div::id` detour hands that div to [`join`], which puts a
//! spacer per panel first in it. The account area's background is a later
//! child that paints over the whole stack, so the panels themselves go in at
//! the render's last call, which wraps the finished stack: [`wrap_detour`]
//! appends them there, laid over their spacers.
//!
//! [`nodes`] has the trees of nodes plugins mount among them, and [`activity`]
//! the panels that go under Discord's row with your game or stream.

pub mod activity;
pub mod nodes;

use std::{
   cell::{
      Cell,
      RefCell,
   },
   ffi::c_void,
   panic::{
      self,
      AssertUnwindSafe,
   },
   ptr,
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
      mpsc,
   },
};

use phoenix_hook::image::Image;
use phoenix_runtime::PanelPlace;
use phoenix_sigs::locate::user_panel::{
   Anchor,
   MOST_ARGS,
};

use crate::{
   accessories,
   gpui::{
      RawDiv,
      RcFnVtbl,
      W_FULL,
      gpui_px,
      h_row,
      image_any,
      push_any,
      push_div,
      raw_div,
      restyle,
      str_to_any,
      style_div,
      svg_any,
      text_block,
      text_line,
      v_stack,
   },
   headers::chrome_px,
   js,
   mana_theme,
   modal,
};

/// The id of the div the plugin panels join, set with the hook.
static ANCHOR: OnceLock<Anchor> = OnceLock::new();
/// Where among the render's arguments `&mut App` is, its last.
static APP_ARG: OnceLock<usize> = OnceLock::new();

/// A button on a plugin panel: its icon, else its label.
pub struct Button {
   pub id:     u64,
   pub label:  String,
   /// The SVG the plugin passed as its icon, registered for drawing.
   pub icon:   Option<&'static str>,
   /// A URL drawn round in place of the icon.
   pub avatar: Option<String>,
   /// Drawn in the theme's accent color, like a toggle that is on.
   pub active: bool,
}

impl Button {
   /// What it draws without an icon: the label's first line.
   fn text(&self) -> &str {
      self.label.lines().next().unwrap_or_default()
   }

   /// The name of who a picture shows, or the lines after a label's first.
   fn tooltip(&self) -> Option<&str> {
      let tip = if self.avatar.is_some() {
         &self.label
      } else {
         self.label.split_once('\n')?.1
      };
      (!tip.trim().is_empty()).then_some(tip)
   }
}

/// A bar filled to `value` (0 to 1), with `start` and `end` under its ends.
pub struct Progress {
   pub value: f32,
   pub start: String,
   pub end:   String,
}

/// A plugin panel as the render draws it.
pub struct Panel {
   pub id:       u64,
   /// A URL drawn square before the title and subtitle, as tall as both.
   pub image:    Option<String>,
   pub title:    String,
   pub subtitle: String,
   pub progress: Option<Progress>,
   pub buttons:  Vec<Button>,
   /// A card of its own here, or under the row [`activity`] draws.
   pub place:    PanelPlace,
}

static PANELS: Mutex<Vec<Panel>> = Mutex::new(Vec::new());

/// The render with as many arguments as it may take. Forwarding more than it
/// reads only fills registers and stack slots it ignores.
type RenderFn =
   unsafe extern "C" fn(usize, usize, usize, usize, usize, usize, usize, usize) -> usize;

static ORIG: OnceLock<RenderFn> = OnceLock::new();

/// The wrap call's target: the return slot, the finished stack `Div`, and an
/// `Rc` it clones.
type WrapFn = unsafe extern "C" fn(usize, *mut u8, usize) -> usize;

static WRAP: OnceLock<WrapFn> = OnceLock::new();
/// Where the wrap call returns to, which tells it from the wrapper's other
/// callers on arm64.
#[cfg(arm64_desktop)]
static WRAP_RETURN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

thread_local! {
   /// Whether this thread is inside the user panel render.
   static IN_PANEL: Cell<bool> = const { Cell::new(false) };
   /// The panels [`join`] made room for in this render, which [`wrap_detour`]
   /// appends once Discord's children are in.
   static CARDS: RefCell<Vec<RawDiv>> = const { RefCell::new(Vec::new()) };
}

/// Button icons are as wide as the chat bar's.
const ICON_PX: f32 = 20.0;
/// `CursorStyle::PointingHand`.
const CURSOR_POINTING_HAND: u8 = 5;
/// `AlignItems::Center`.
const ALIGN_CENTER: u8 = 4;
const POSITION_ABSOLUTE: u8 = 1;
const OVERFLOW_HIDDEN: u8 = 2;
const DISPLAY_NONE: u8 = 3;
const WHITE_SPACE_NOWRAP: u8 = 1;
const WHITE_SPACE_NORMAL: u8 = 0;
/// A panel's padding and line, its title over its subtitle, and the gap before
/// each part after them. Spacers hold this much room, so the parts have fixed
/// heights. All of them are px at 100% zoom, drawn through [`scaled`].
const FRAME_PX: f32 = 17.0;
const TEXT_PX: f32 = 38.0;
/// What each line after the first adds to the title and to the subtitle (a
/// plugin breaks long text with `\n`, which GPUI's text layout honors).
const TITLE_LINE_PX: f32 = 20.0;
const TITLE_PX: f32 = 16.0;
const SUBTITLE_LINE_PX: f32 = 18.0;
const GAP_PX: f32 = 6.0;
const PROGRESS_PX: f32 = 24.0;
const BAR_PX: f32 = 4.0;
const BUTTONS_PX: f32 = 28.0;
/// A picture among the buttons, as large as Discord's in a row of people.
const AVATAR_PX: f32 = 24.0;
/// The ring around it, which cuts it out of the one before it, and how far it
/// goes over that one.
const CELL_PX: f32 = 2.0;
const OVERLAP_PX: f32 = 4.0;
/// The text of how many more people there are, in a pill as high as a picture.
const MORE_PX: f32 = 12.0;
const MORE_PAD_PX: f32 = 6.0;
/// The image is as tall as the title and subtitle, with a little room and
/// rounding.
const IMAGE_GAP_PX: f32 = 8.0;
const IMAGE_RADIUS_PX: f32 = 4.0;
/// The gap under each card and its rounding, matching Discord's own cards
/// in the floating user area.
const CARD_GAP_PX: f32 = 8.0;
const CARD_RADIUS_PX: f32 = 8.0;

/// `px` at Discord's zoom, as its own account row is drawn.
fn scaled(px: f32) -> u64 {
   gpui_px(chrome_px(px))
}

/// What is on a card.
enum Shows<'a> {
   Panel(&'a Panel),
   Nodes(&'a nodes::Shown),
}

/// The lines over and under the nodes on a card.
const NODES_FRAME_PX: f32 = 2.0;

/// A card with the nodes of `tree`, which fill it to its frame.
fn nodes_card(tree: &nodes::Shown, top: f32, px: f32) -> Option<RawDiv> {
   let mut card = v_stack(0.0)?;
   frame(&mut card, top, px);
   style_div(&mut card, |s| s.set(s.at.white_space, WHITE_SPACE_NORMAL));
   Some(push_div(card, nodes::draw(tree, crate::gpui::known_app())?))
}

/// How tall `panel` draws.
fn height(panel: &Panel) -> f32 {
   let extra =
      |text: &str| f32::from(u16::try_from(text.matches('\n').count()).unwrap_or(u16::MAX));
   let mut px = extra(&panel.subtitle).mul_add(
      SUBTITLE_LINE_PX,
      extra(&panel.title).mul_add(TITLE_LINE_PX, FRAME_PX + TEXT_PX),
   );
   if panel.progress.is_some() {
      px += GAP_PX + PROGRESS_PX;
   }
   if !panel.buttons.is_empty() {
      px += GAP_PX + BUTTONS_PX;
      // The buttons then go right under the title, but not over an image,
      // which is as tall as both lines.
      if panel.subtitle.is_empty() && panel.image.is_none() {
         px -= SUBTITLE_LINE_PX;
      }
   }
   px
}

/// Hooks the user panel render from [`crate::prepare`], after the composer
/// buttons hooked `Div::id`.
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   if !crate::composer::buttons::ids_hooked() {
      log::warn!("user panel: Div::id is not hooked, plugin panels stay off");
      return;
   }
   // Without it the times, labels and icons never join their parents.
   if !crate::gpui::supports_push_any() {
      log::warn!("user panel: Div::child for elements was not found, plugin panels stay off");
      return;
   }
   let found = match crate::located::get("user_panel::user_panels", || {
      phoenix_sigs::locate::user_panel::user_panels(ix)
   }) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("user panel: {err}, plugin panels stay off");
         return;
      },
   };
   if found.args > MOST_ARGS {
      log::warn!(
         "user panel: the render takes {} arguments, plugin panels stay off",
         found.args
      );
      return;
   }
   crate::headers::locate_chrome_scale(ix);
   let _ = ANCHOR.set(found.anchor);
   let _ = APP_ARG.set(found.args - 1);
   // SAFETY: runs from `prepare` before Discord's threads, and `wrap_detour`
   // takes the wrap call's three arguments and returns its return slot.
   #[cfg(not(arm64_desktop))]
   let wrap = unsafe { image.hook_call(found.wrap, &[], wrap_detour as *const () as usize) };
   // SAFETY: as above, with the return address after the three arguments.
   #[cfg(arm64_desktop)]
   let wrap =
      unsafe { image.hook_sret_entry(found.wrapper, wrap_detour as *const () as usize, Some(3)) };
   let wrap = match wrap {
      Ok(target) => target,
      Err(err) => {
         log::warn!("user panel: wrap call: {err}, plugin panels stay off");
         return;
      },
   };
   #[cfg(arm64_desktop)]
   WRAP_RETURN.store(found.wrap + 4, std::sync::atomic::Ordering::Release);
   // SAFETY: the hook returned the wrapper's original entry, which has
   // `WrapFn`'s signature.
   let _ = WRAP.set(unsafe { std::mem::transmute::<usize, WrapFn>(wrap) });
   // SAFETY: runs from `prepare` before Discord's threads, and `detour` takes
   // at least the render's arguments and returns its return slot.
   let Some(orig) = (unsafe {
      crate::hook_sret::<RenderFn>(
         image,
         found.render,
         detour as *const () as usize,
         "user panel",
      )
   }) else {
      return;
   };
   let _ = ORIG.set(orig);
   log::info!("user panel: hooked the render @ {:#x}", found.render);
}

unsafe extern "C" fn detour(
   a0: usize,
   a1: usize,
   a2: usize,
   a3: usize,
   a4: usize,
   a5: usize,
   a6: usize,
   a7: usize,
) -> usize {
   let orig = *ORIG.get().expect("the detour only runs once ORIG is set");
   let app = [a0, a1, a2, a3, a4, a5, a6, a7][*APP_ARG.get().expect("set before the hook")];
   let outer = IN_PANEL.replace(true);
   let cards = CARDS.take();
   // The render's last argument is `&mut App`, which `img` takes on newer
   // builds; keep it on this thread while the render and panel cards build.
   // SAFETY: forwards every argument to the render.
   let out = crate::gpui::with_app(ptr::with_exposed_provenance_mut(app), || unsafe {
      orig(a0, a1, a2, a3, a4, a5, a6, a7)
   });
   IN_PANEL.set(outer);
   if !CARDS.replace(cards).is_empty() {
      // A `Div` has no drop of its own here, so cards the wrap call never took leak.
      log::warn!("user panel: the render returned before its wrap call");
   }
   out
}

/// On arm64 the wrapper itself is hooked, and only its call from the render,
/// returning to `ret`, takes the panels.
unsafe extern "C" fn wrap_detour(slot: usize, stack: *mut u8, rc: usize, ret: usize) -> usize {
   let wrap = *WRAP.get().expect("the detour only runs once WRAP is set");
   #[cfg(arm64_desktop)]
   let ours = ret == WRAP_RETURN.load(std::sync::atomic::Ordering::Acquire);
   #[cfg(not(arm64_desktop))]
   let ours = {
      let _ = ret;
      true
   };
   if ours && crate::sidebar::collapsed() && !stack.is_null() {
      // Discord sizes the panel from the sidebar's width and never lays its
      // row out narrower than the 264 px the resize handle allows, so at the
      // rail's width the mic, headset and gear spill over the message box.
      // SAFETY: as below, `stack` is the render's finished stack `Div`.
      unsafe { restyle(stack, |s| s.set(s.at.display, DISPLAY_NONE)) };
   }
   let cards = if ours { CARDS.take() } else { Vec::new() };
   if !cards.is_empty() && !stack.is_null() {
      // SAFETY: `stack` is the render's finished stack `Div`, which the locator
      // checked the wrap call takes, and gets back the div it becomes. Appended
      // after Discord's children, the panels paint over the account area's
      // background.
      unsafe { crate::gpui::remake(stack, |div| cards.into_iter().fold(div, push_div)) };
   }
   // SAFETY: forwards the wrap call's own arguments.
   unsafe { wrap(slot, stack, rc) }
}

/// Whether the user panel render is hooked, so panels draw.
pub fn hooked() -> bool {
   ORIG.get().is_some()
}

/// Whether this thread is inside the user panel render.
pub fn inside() -> bool {
   IN_PANEL.get()
}

/// Whether the panels join the host div, which from 2.0.101321 floats over
/// the server rail and the channel list. Those scroll on under it, so a panel
/// there is a card of its own, as Discord's voice and account cards are,
/// rather than a see-through row.
fn floating() -> bool {
   ANCHOR.get() == Some(&Anchor::Host)
}

/// Whether `id` names the div the plugin panels join.
pub fn is_anchor(id: &[u8]) -> bool {
   ANCHOR.get().is_some_and(|anchor| anchor.id() == id)
}

/// Adds or replaces the panel with `panel.id` and redraws. Panels stay in id
/// order (the order they were added), so one hidden and shown again keeps its
/// place.
pub fn set(panel: Panel) {
   let mut panels = PANELS.lock().unwrap_or_else(PoisonError::into_inner);
   match panels.binary_search_by_key(&panel.id, |known| known.id) {
      Ok(at) => panels[at] = panel,
      Err(at) => panels.insert(at, panel),
   }
   drop(panels);
   accessories::invalidate_discord_windows();
}

pub fn remove(ids: &[u64]) {
   let mut panels = PANELS.lock().unwrap_or_else(PoisonError::into_inner);
   let before = panels.len();
   panels.retain(|panel| !ids.contains(&panel.id));
   if panels.len() != before {
      drop(panels);
      accessories::invalidate_discord_windows();
   }
}

/// Makes room for the plugin panels at the top of the panel stack `stack`
/// holds, a spacer per panel, and builds the panels to lay over them, which
/// [`wrap_detour`] appends once Discord's children are in.
pub fn join(stack: *mut RawDiv) {
   let _ = panic::catch_unwind(AssertUnwindSafe(|| {
      let panels = PANELS.lock().unwrap_or_else(PoisonError::into_inner);
      let trees = nodes::shown();
      let mut all = panels
         .iter()
         .filter(|panel| panel.place == PanelPlace::Card)
         .map(|panel| (panel.id, height(panel), Shows::Panel(panel)))
         .chain(
            trees
               .iter()
               .map(|tree| (tree.id, tree.height + NODES_FRAME_PX, Shows::Nodes(tree))),
         )
         .collect::<Vec<_>>();
      all.sort_by_key(|(id, ..)| *id);
      let mut top = 0.0;
      let mut room = Vec::new();
      let mut cards = Vec::new();
      for (_, px, shows) in all {
         let card = match shows {
            Shows::Panel(panel) => card(panel, top, px),
            Shows::Nodes(tree) => nodes_card(tree, top, px),
         };
         if let Some(card) = card {
            let px = if floating() { px + CARD_GAP_PX } else { px };
            room.push(px);
            cards.push(card);
            top += px;
         }
      }
      drop(panels);
      if cards.is_empty() {
         return;
      }
      let spaced = |div| room.into_iter().filter_map(spacer).fold(div, push_div);
      // SAFETY: `stack` holds the div `Div::id` just returned.
      unsafe { crate::gpui::remake(stack.cast(), spaced) };
      CARDS.with_borrow_mut(|held| held.extend(cards));
   }));
}

/// Leaves room under the end of the server rail (`rail`) and of the channel
/// list (`channels`) for the plugin panels floating over them, since Discord
/// keeps those clear of its own cards only. Discord pads `channels` itself
/// after naming it, so that one takes a margin.
pub fn clear_under(id: &[u8], div: *mut RawDiv) {
   if id != b"rail" && id != b"channels" || !floating() {
      return;
   }
   let _ = panic::catch_unwind(AssertUnwindSafe(|| {
      let panels = PANELS.lock().unwrap_or_else(PoisonError::into_inner);
      let room: f32 = panels
         .iter()
         .filter(|panel| panel.place == PanelPlace::Card)
         .map(height)
         .chain(nodes::heights().into_iter().map(|height| height + NODES_FRAME_PX))
         .map(|height| height + CARD_GAP_PX)
         .sum();
      drop(panels);
      if room > 0.0 {
         // SAFETY: `div` holds the div `Div::id` just returned.
         style_div(unsafe { &mut *div }, |s| {
            let field = if id == b"rail" {
               s.at.padding[2]
            } else {
               s.at.margin[2]
            };
            s.length(field, scaled(room));
         });
      }
   }));
}

/// The room one panel takes in the stack.
fn spacer(px: f32) -> Option<RawDiv> {
   let mut spacer = raw_div()?;
   style_div(&mut spacer, |s| {
      s.length(s.at.size[0], W_FULL);
      s.length(s.at.size[1], scaled(px));
      s.float(s.at.flex_shrink, 0.0);
   });
   Some(spacer)
}

/// Panel `index`: its title over its subtitle, then its buttons spread across
/// the width. Over the floating user area it is a card of its own, and
/// otherwise a row set off from what follows by a line in the theme's border
/// color. The stack spans the server list as well as the channel list, and
/// only the account row paints a background there, so the row fills itself
/// with the theme's surface color like Discord's own cards in the stack;
/// see-through, the server icons and their badges show through its text.
fn card(panel: &Panel, top: f32, px: f32) -> Option<RawDiv> {
   let palette = mana_theme::sunbird_palette();
   let line = mana_theme::color_to_hsla(palette.border, None);
   let accent = mana_theme::color_to_hsla(palette.accent, None);
   let muted = mana_theme::color_to_hsla(palette.text_muted, None);
   let mut card = v_stack(chrome_px(GAP_PX))?;
   frame(&mut card, top, px);
   style_div(&mut card, |s| s.lengths(&s.at.padding, scaled(8.0)));
   card = push_div(card, heading(panel)?);
   if let Some(progress) = &panel.progress {
      card = push_div(card, progress_bar(progress, line, accent, muted)?);
   }
   if !panel.buttons.is_empty() {
      card = push_div(card, button_row(&panel.buttons)?);
   }
   Some(card)
}

/// `buttons` side by side, across the whole width.
fn button_row(buttons: &[Button]) -> Option<RawDiv> {
   let palette = mana_theme::sunbird_palette();
   let icon = mana_theme::color_to_hsla(palette.icon, None);
   let accent = mana_theme::color_to_hsla(palette.accent, None);
   let text = mana_theme::color_to_hsla(palette.text, None);
   // People stand next to each other, where controls spread out.
   let people = buttons.iter().any(|button| button.avatar.is_some());
   let mut row = h_row(0.0, !people)?;
   style_div(&mut row, |s| {
      s.length(s.at.size[0], W_FULL);
      s.set(s.at.align_items, ALIGN_CENTER);
   });
   let surface = mana_theme::gradient_tinted(palette.bg_surface);
   let mut surface = mana_theme::color_to_hsla(surface, None);
   // See-through, the ring would show the picture it cuts out.
   surface[3] = 1.0;
   for (at, button) in buttons.iter().enumerate() {
      let color = if button.active { accent } else { icon };
      let cell = if people && button.avatar.is_none() && button.icon.is_none() {
         more_cell(button, if button.active { accent } else { text })
      } else {
         button_cell(button, color)
      };
      let Some(mut cell) = cell else {
         continue;
      };
      if people && at > 0 {
         // As Discord's rows of people, each over the edge of the last.
         style_div(&mut cell, |s| {
            s.length(s.at.margin[3], scaled(CELL_PX.mul_add(-2.0, -OVERLAP_PX)));
            s.solid_background(surface);
            s.lengths(&s.at.corner_radii, scaled(AVATAR_PX.mul_add(0.5, CELL_PX)));
         });
      }
      match button.tooltip() {
         Some(tip) => {
            let id = format!("sunbird-panel-{}", button.id);
            let mut tipped = crate::composer::buttons::with_tooltip(cell, &id, tip)?;
            push_any(&mut row, &mut tipped);
         },
         None => row = push_div(row, cell),
      }
   }
   Some(row)
}

/// Lays `card`, `px` high, over its room, `top` from the top of the stack.
fn frame(card: &mut RawDiv, top: f32, px: f32) {
   let palette = mana_theme::sunbird_palette();
   // Near opaque, as the composer's floating strip, so a see-through theme
   // can't wash it out.
   let surface = {
      let [h, s, l, a] = mana_theme::color_to_hsla(palette.bg_surface, None);
      [h, s, l, a.max(0.92)]
   };
   let line = mana_theme::color_to_hsla(palette.border, None);
   style_div(card, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.length(s.at.inset[0], scaled(top));
      s.length(s.at.inset[1], gpui_px(0.0));
      s.length(s.at.inset[3], gpui_px(0.0));
      s.length(s.at.size[1], scaled(px));
      s.set(s.at.overflow_x, OVERFLOW_HIDDEN);
      s.set(s.at.white_space, WHITE_SPACE_NOWRAP);
      if floating() {
         s.solid_background(mana_theme::color_to_hsla(
            mana_theme::gradient_tinted(palette.bg_surface),
            None,
         ));
         s.lengths(&s.at.corner_radii, gpui_px(CARD_RADIUS_PX));
         s.lengths(&s.at.border_widths, gpui_px(1.0));
      } else {
         s.length(s.at.border_widths[2], gpui_px(1.0));
         s.solid_background(surface);
      }
      s.hsla(s.at.border_color, line);
   });
}

/// The panel's title over its subtitle, after its image when it has one.
fn heading(panel: &Panel) -> Option<RawDiv> {
   if panel.subtitle.is_empty() && panel.image.is_none() {
      // Discord's text block keeps the subtitle's line even without one, which
      // would push the buttons past the room [`height`] gives the panel.
      let text = mana_theme::color_to_hsla(mana_theme::sunbird_palette().text, None);
      return lines(&panel.title, text, chrome_px(TITLE_PX), Some(600.0));
   }
   let text = text_block(&panel.title, &panel.subtitle)?;
   let Some(url) = &panel.image else {
      return Some(text);
   };
   let mut row = h_row(chrome_px(IMAGE_GAP_PX), false)?;
   style_div(&mut row, |s| s.length(s.at.size[0], W_FULL));
   let side = chrome_px(TEXT_PX);
   if let Some(mut image) = image_any(url, side, side, 0.0) {
      let mut frame = raw_div()?;
      style_div(&mut frame, |s| {
         s.length(s.at.size[0], gpui_px(side));
         s.length(s.at.size[1], gpui_px(side));
         s.float(s.at.flex_shrink, 0.0);
         s.set(s.at.overflow_x, OVERFLOW_HIDDEN);
         s.lengths(&s.at.corner_radii, gpui_px(IMAGE_RADIUS_PX));
      });
      push_any(&mut frame, &mut image);
      row = push_div(row, frame);
   }
   Some(push_div(row, text))
}

/// `text` with a line of its own for each of its lines.
fn lines(text: &str, color: [f32; 4], px: f32, weight: Option<f32>) -> Option<RawDiv> {
   let mut stack = v_stack(0.0)?;
   for line in text.lines() {
      stack = push_div(stack, text_line(line, color, px, weight)?);
   }
   Some(stack)
}

/// A bar in the theme's border color filled in its accent color, over a row
/// with the start and end labels in its muted text color.
fn progress_bar(
   progress: &Progress,
   track: [f32; 4],
   fill: [f32; 4],
   muted: [f32; 4],
) -> Option<RawDiv> {
   let mut part = v_stack(chrome_px(4.0))?;
   style_div(&mut part, |s| {
      s.length(s.at.size[0], W_FULL);
      s.length(s.at.size[1], scaled(PROGRESS_PX));
   });
   let mut bar = raw_div()?;
   style_div(&mut bar, |s| {
      s.length(s.at.size[0], W_FULL);
      s.length(s.at.size[1], scaled(BAR_PX));
      s.lengths(&s.at.corner_radii, scaled(BAR_PX / 2.0));
      s.solid_background(track);
   });
   let mut filled = raw_div()?;
   style_div(&mut filled, |s| {
      s.length(
         s.at.size[0],
         crate::gpui::fraction(progress.value.clamp(0.0, 1.0)),
      );
      s.length(s.at.size[1], scaled(BAR_PX));
      s.lengths(&s.at.corner_radii, scaled(BAR_PX / 2.0));
      s.solid_background(fill);
   });
   bar = push_div(bar, filled);
   part = push_div(part, bar);
   let mut times = h_row(0.0, true)?;
   style_div(&mut times, |s| s.length(s.at.size[0], W_FULL));
   for text in [&progress.start, &progress.end] {
      let mut label = raw_div()?;
      style_div(&mut label, |s| {
         s.length(s.at.font_size, scaled(12.0));
         s.length(s.at.line_height, scaled(16.0));
         s.hsla(s.at.text_color, muted);
      });
      let mut text = str_to_any(text)?;
      push_any(&mut label, &mut text);
      times = push_div(times, label);
   }
   Some(push_div(part, times))
}

/// How many more people there are than the pictures before it.
fn more_cell(button: &Button, color: [f32; 4]) -> Option<RawDiv> {
   let palette = mana_theme::sunbird_palette();
   let border = mana_theme::color_to_hsla(palette.border, None);
   let mut pill = h_row(0.0, false)?;
   style_div(&mut pill, |s| {
      s.length(s.at.size[1], scaled(AVATAR_PX));
      s.set(s.at.align_items, ALIGN_CENTER);
      s.length(s.at.padding[1], scaled(MORE_PAD_PX));
      s.length(s.at.padding[3], scaled(MORE_PAD_PX));
      s.lengths(&s.at.corner_radii, scaled(AVATAR_PX / 2.0));
      s.solid_background(crate::popout::token("background-mod-strong", border));
   });
   pill = push_div(
      pill,
      text_line(button.text(), color, chrome_px(MORE_PX), Some(500.0))?,
   );
   let mut cell = h_row(0.0, false)?;
   style_div(&mut cell, |s| {
      s.set(s.at.mouse_cursor, CURSOR_POINTING_HAND);
      s.lengths(&s.at.padding, scaled(CELL_PX));
   });
   cell = push_div(cell, pill);
   // The id is never 0, so the data pointer is never null.
   modal::listen_mouse_down(&mut cell, button.id as *mut u8, &MOUSE_VTBL);
   Some(cell)
}

/// A button drawn like the chat bar's: its icon in Discord's interactive icon
/// color, or its label in that color without one.
fn button_cell(button: &Button, color: [f32; 4]) -> Option<RawDiv> {
   let mut cell = h_row(0.0, false)?;
   style_div(&mut cell, |s| {
      s.set(s.at.mouse_cursor, CURSOR_POINTING_HAND);
      s.lengths(
         &s.at.padding,
         scaled(if button.avatar.is_some() { CELL_PX } else { 4.0 }),
      );
   });
   let side = chrome_px(AVATAR_PX);
   if let Some(mut picture) = button
      .avatar
      .as_deref()
      .and_then(|url| image_any(url, side, side, side / 2.0))
   {
      push_any(&mut cell, &mut picture);
   } else if let Some(mut icon) = button
      .icon
      .and_then(|path| svg_any(path, scaled(ICON_PX), color))
   {
      push_any(&mut cell, &mut icon);
   } else {
      let mut label = raw_div()?;
      style_div(&mut label, |s| {
         s.length(s.at.font_size, scaled(13.0));
         s.length(s.at.line_height, scaled(18.0));
         s.hsla(s.at.text_color, color);
      });
      let mut text = str_to_any(button.text())?;
      push_any(&mut label, &mut text);
      cell = push_div(cell, label);
   }
   // The id is never 0, so the data pointer is never null.
   modal::listen_mouse_down(&mut cell, button.id as *mut u8, &MOUSE_VTBL);
   Some(cell)
}

/// A press on a panel button. It is zero-sized, so the button's id rides in its
/// data pointer, which GPUI never reads or frees.
static MOUSE_VTBL: RcFnVtbl = RcFnVtbl {
   drop_in_place: noop_drop as *const c_void,
   size:          0,
   align:         1,
   call_once:     mouse_press as *const c_void,
   call_mut:      mouse_press as *const c_void,
   call:          mouse_press as *const c_void,
   extra:         ptr::null(),
};

const unsafe extern "C" fn noop_drop(_data: *mut u8) {}

/// Rust ABI like the `Fn::call` slot it fills, see `modal::scrim_press`.
unsafe fn mouse_press(
   data: *const u8,
   _event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   _app: *mut u8,
) {
   let _ = panic::catch_unwind(|| {
      if phase == modal::PHASE_BUBBLE && modal::hovered(hitbox, window) {
         press(data as u64);
      }
   });
}

/// Hands button `id`'s press to the one worker that calls into the plugins.
fn press(id: u64) {
   static WORKER: OnceLock<mpsc::Sender<u64>> = OnceLock::new();
   let worker = WORKER.get_or_init(|| {
      let (tx, rx) = mpsc::channel::<u64>();
      let _ = std::thread::Builder::new()
         .name("sunbird-user-panel".to_owned())
         .spawn(move || {
            while let Ok(id) = rx.recv() {
               if id & phoenix_runtime::wasm::OWNED != 0 {
                  phoenix_runtime::wasm_button_pressed(id);
               } else if let Some(engine) = phoenix_runtime::engine() {
                  js::ui::press_user_panel_button(&engine, id);
               }
            }
         });
      tx
   });
   let _ = worker.send(id);
}

#[cfg(test)]
mod tests {
   use super::*;

   fn button(label: &str, avatar: Option<&str>) -> Button {
      Button {
         id:     1,
         label:  label.to_owned(),
         icon:   None,
         avatar: avatar.map(str::to_owned),
         active: false,
      }
   }

   #[test]
   fn a_label_draws_its_first_line_and_keeps_the_rest_for_the_tooltip() {
      let more = button("+2\nana\nbo", None);
      assert_eq!((more.text(), more.tooltip()), ("+2", Some("ana\nbo")));
      let plain = button("Play", None);
      assert_eq!((plain.text(), plain.tooltip()), ("Play", None));
      assert_eq!(button("ana", Some("https://a.png")).tooltip(), Some("ana"));
      assert_eq!(button("", Some("https://a.png")).tooltip(), None);
   }
}
