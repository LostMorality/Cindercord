//! What plugins float above the message box: one suggestion popup, whose
//! rows are clicked or picked with the arrows and Tab or Enter, and a line
//! of text per plugin, like a character count.
//!
//! Both sit over the chat bar, the popup on the left and the lines on the
//! right, positioned absolutely so the bar keeps its own layout, and draw
//! only on the channel they were set for.

use std::{
   ffi::c_void,
   panic,
   ptr,
   sync::{
      Mutex,
      PoisonError,
   },
};

use crate::{
   gpui::{
      self,
      RawAnyElement,
      RawDiv,
      RcFnVtbl,
      gpui_px,
      push_any,
      push_div,
      raw_div,
      str_to_any,
      style_div,
      v_stack,
      write_any,
      zoomed,
   },
   mana_theme,
   modal,
};

/// `Position::Absolute`, as `gpui` draws its accent bars.
const POSITION_ABSOLUTE: u8 = 1;
/// Taffy's `AlignItems::FlexStart` and `JustifyContent::Center`, numbered
/// as `gpui::h_row` sets `Center` 4 and `SpaceBetween` 6.
const ALIGN_START: u8 = 2;
const JUSTIFY_END: u8 = 3;
const JUSTIFY_CENTER: u8 = 4;
const WHITE_SPACE_NOWRAP: u8 = 1;
const OVERFLOW_HIDDEN: u8 = 2;
/// How far the box sits inside the element its render returns.
const BOX_INSET: f32 = 8.0;
/// From the box's edge to its text, past the attach button.
const TEXT_INSET: f32 = 51.2;
/// The narrowest and widest chip, the original's 4rem and 11rem.
const CHIP_MIN: f32 = 64.0;
const CHIP_MAX: f32 = 176.0;
/// The most rows a popup shows, as Discord's own suggestion list.
pub const MAX_ROWS: usize = 10;
/// The longest row or line drawn, in characters.
const MAX_CHARS: usize = 200;
const WARNING: u32 = 0xFFF0_B232;
const CAUTION: u32 = 0xFFE6_7E22;
/// How far a line inside the box is from the box's bottom and right edge, as
/// the original character counter.
const INSIDE: (f32, f32) = (4.0, 11.0);
/// The most parts a line has.
pub const MAX_PARTS: usize = 16;
/// The page buttons a pager shows at once, before its gaps.
const PAGER_BUTTONS: usize = 5;
/// The longest page number typed into a pager's gap.
const PAGER_DIGITS: usize = 5;

/// How a plugin's line reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
   Normal,
   Warning,
   /// Orange, between the two.
   Caution,
   Danger,
   Brand,
   /// The plugin's own 0xRRGGBB.
   Color(u32),
}

impl Tone {
   pub fn parse(name: Option<&str>) -> Option<Self> {
      match name {
         None | Some("normal") => Some(Self::Normal),
         Some("warning") => Some(Self::Warning),
         Some("caution") => Some(Self::Caution),
         Some("danger") => Some(Self::Danger),
         Some("brand") => Some(Self::Brand),
         Some(_) => None,
      }
   }
}

impl Tone {
   fn color(self) -> [f32; 4] {
      let palette = mana_theme::sunbird_palette();
      match self {
         Self::Normal => mana_theme::color_to_hsla(palette.text_muted, None),
         Self::Warning => gpui::argb_to_hsla(WARNING),
         Self::Caution => gpui::argb_to_hsla(CAUTION),
         Self::Danger => mana_theme::color_to_hsla(palette.danger, None),
         Self::Brand => mana_theme::color_to_hsla(palette.accent, None),
         Self::Color(rgb) => gpui::argb_to_hsla(0xFF00_0000 | rgb),
      }
   }
}

/// A piece of a plugin's line in a color of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
   pub text: String,
   pub tone: Tone,
}

struct Line {
   plugin:  String,
   channel: u64,
   parts:   Vec<Part>,
   /// Drawn in the box's bottom right corner, with nothing behind it.
   inside:  bool,
}

/// The open suggestion popup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Popup {
   pub plugin:   String,
   pub channel:  u64,
   pub title:    Option<String>,
   pub items:    Vec<String>,
   pub selected: usize,
}

/// What a key does to the open popup.
#[derive(Debug, PartialEq, Eq)]
pub enum Nav {
   /// Not the popup's key, or no popup is open on that channel.
   Pass,
   /// The highlight moved.
   Moved,
   /// The highlighted row was picked: its plugin, index and text.
   Picked(String, usize, String),
   /// Escape closed it, for its plugin.
   Dismissed(String),
}

/// How a strip chip looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChipKind {
   /// A plain suggestion.
   Plain,
   /// The highlighted one, which the accept key takes.
   Primary,
   /// The highlighted fix, which the next space makes.
   Fix,
   /// The word as typed, muted.
   Literal,
   /// Puts back the word the last fix replaced, muted.
   Undo,
}

impl ChipKind {
   pub fn parse(name: Option<&str>) -> Option<Self> {
      match name {
         None | Some("plain") => Some(Self::Plain),
         Some("primary") => Some(Self::Primary),
         Some("fix") => Some(Self::Fix),
         Some("literal") => Some(Self::Literal),
         Some("undo") => Some(Self::Undo),
         Some(_) => None,
      }
   }

   const fn highlighted(self) -> bool {
      matches!(self, Self::Primary | Self::Fix)
   }

   const fn muted(self) -> bool {
      matches!(self, Self::Literal | Self::Undo)
   }
}

/// One chip of a strip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chip {
   pub text: String,
   pub kind: ChipKind,
   /// The key that takes it, drawn as a small key cap.
   pub hint: Option<String>,
   /// What a hover says about it.
   pub tooltip: Option<String>,
}

/// A row of chips over the message box, like a phone keyboard's suggestion
/// bar. Unlike the popup it takes no keys, so typing goes on as usual.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Strip {
   plugin:  String,
   channel: u64,
   chips:   Vec<Chip>,
   place:   Place,
}

/// Where a strip sits along the box.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Place {
   #[default]
   Left,
   Right,
   Center,
   /// The highlighted chip centred over the end of this text, the caret's
   /// line up to the middle of the word being typed.
   Word(String),
}

/// The most chips a strip shows.
pub const MAX_CHIPS: usize = 6;
/// The longest chip text, in characters, as the original's 11rem cap.
const MAX_CHIP_CHARS: usize = 24;

/// A page picker centred over the message box, drawn as Discord's own
/// paginator with a close button after it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Pager {
   plugin:  String,
   channel: u64,
   /// From 1.
   page:    usize,
   pages:   usize,
   /// The gap being typed into and its digits so far.
   typing:  Option<(Gap, String)>,
}

/// Which run of left out pages a gap stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Gap {
   Before,
   After,
}

/// One cell between a pager's Back and Next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PagerCell {
   Page(usize),
   Gap(Gap),
}

/// What a press on the pager does, carried in its listener's data pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PagerPress {
   Page(usize),
   Gap(Gap),
   Close,
   /// The panel around the buttons.
   Panel,
}

impl PagerPress {
   /// Never 0, so the data pointer is never null.
   const fn pack(self) -> usize {
      match self {
         Self::Panel => 1,
         Self::Close => 2,
         Self::Gap(Gap::Before) => 3,
         Self::Gap(Gap::After) => 4,
         Self::Page(page) => 4 + page,
      }
   }

   const fn unpack(data: usize) -> Self {
      match data {
         0 | 1 => Self::Panel,
         2 => Self::Close,
         3 => Self::Gap(Gap::Before),
         4 => Self::Gap(Gap::After),
         page => Self::Page(page - 4),
      }
   }
}

/// The cells Discord's paginator shows on `page` of `pages`, both from 1.
fn pager_cells(page: usize, pages: usize) -> Vec<PagerCell> {
   let ahead = PAGER_BUTTONS.div_ceil(2);
   let behind = PAGER_BUTTONS / 2;
   let (start, end) = if page <= ahead {
      (1, PAGER_BUTTONS)
   } else if page + behind > pages {
      ((pages + 1).saturating_sub(PAGER_BUTTONS), pages)
   } else {
      (page + 1 - ahead, page + behind)
   };
   let (mut start, mut end) = (start.max(1), end.min(pages));
   let mut cells = Vec::with_capacity(PAGER_BUTTONS + 2);
   if start > 1 {
      cells.extend([PagerCell::Page(1), PagerCell::Gap(Gap::Before)]);
      start += 2;
   }
   let more = end < pages;
   if more {
      end -= 2;
   }
   cells.extend((start..=end).map(PagerCell::Page));
   if more {
      cells.extend([PagerCell::Gap(Gap::After), PagerCell::Page(pages)]);
   }
   cells
}

static PAGER: Mutex<Option<Pager>> = Mutex::new(None);
static LINES: Mutex<Vec<Line>> = Mutex::new(Vec::new());
static POPUP: Mutex<Option<Popup>> = Mutex::new(None);
static STRIP: Mutex<Option<Strip>> = Mutex::new(None);

fn clip(text: &str) -> String {
   text.chars().take(MAX_CHARS).collect()
}

/// `parts` cut to [`MAX_CHARS`] in all, without empty ones.
fn clip_parts(parts: Vec<Part>) -> Vec<Part> {
   let mut left = MAX_CHARS;
   parts
      .into_iter()
      .filter_map(|part| {
         let text: String = part.text.chars().take(left).collect();
         left -= text.chars().count();
         (!text.is_empty()).then_some(Part { text, ..part })
      })
      .collect()
}

/// Sets `plugin`'s line on `channel`, or clears it when `parts` hold no text.
pub fn set_line(plugin: &str, channel: u64, parts: Vec<Part>, inside: bool) {
   let parts = clip_parts(parts);
   let mut lines = LINES.lock().unwrap_or_else(PoisonError::into_inner);
   lines.retain(|line| line.plugin != plugin);
   if !parts.is_empty() {
      lines.push(Line {
         plugin: plugin.to_owned(),
         channel,
         parts,
         inside,
      });
   }
   drop(lines);
   super::buttons::invalidate_composers();
}

/// Opens `plugin`'s popup with `items` on `channel`, or closes it when
/// there are none. Another plugin's open popup is replaced.
pub fn set_popup(plugin: &str, channel: u64, title: Option<&str>, items: &[String], selected: usize) {
   let mut popup = POPUP.lock().unwrap_or_else(PoisonError::into_inner);
   if items.is_empty() {
      if popup.as_ref().is_some_and(|open| open.plugin == plugin) {
         *popup = None;
      }
   } else {
      let items: Vec<String> = items.iter().take(MAX_ROWS).map(|item| clip(item)).collect();
      *popup = Some(Popup {
         plugin: plugin.to_owned(),
         channel,
         title: title.filter(|title| !title.is_empty()).map(clip),
         selected: selected.min(items.len() - 1),
         items,
      });
   }
   drop(popup);
   super::buttons::invalidate_composers();
}

/// Sets or, with no chips, clears `plugin`'s strip on `channel`. Another
/// plugin's strip is replaced.
pub fn set_strip(plugin: &str, channel: u64, chips: Vec<Chip>, place: Place) {
   let mut strip = STRIP.lock().unwrap_or_else(PoisonError::into_inner);
   let next = (!chips.is_empty()).then(|| Strip {
      plugin: plugin.to_owned(),
      channel,
      place,
      chips: chips
         .into_iter()
         .take(MAX_CHIPS)
         .map(|chip| {
            let mut text: String = chip.text.chars().take(MAX_CHIP_CHARS).collect();
            if chip.text.chars().count() > MAX_CHIP_CHARS {
               text.push('\u{2026}');
            }
            Chip {
               text,
               hint: chip.hint.map(|hint| hint.chars().take(16).collect()),
               ..chip
            }
         })
         .collect(),
   });
   if next.is_none() && strip.as_ref().is_some_and(|open| open.plugin != plugin) {
      return;
   }
   if *strip == next {
      return;
   }
   *strip = next;
   drop(strip);
   super::buttons::invalidate_composers();
}

/// Opens `plugin`'s pager at `page` of `pages` on `channel`, or closes it
/// when there is only one page. Another plugin's pager is replaced.
pub fn set_pager(plugin: &str, channel: u64, page: usize, pages: usize) {
   let mut slot = PAGER.lock().unwrap_or_else(PoisonError::into_inner);
   if pages > 1 {
      *slot = Some(Pager {
         plugin: plugin.to_owned(),
         channel,
         page: page.clamp(1, pages),
         pages,
         typing: None,
      });
   } else if slot.as_ref().is_some_and(|open| open.plugin == plugin) {
      *slot = None;
   } else {
      return;
   }
   drop(slot);
   super::buttons::invalidate_composers();
}

/// Applies the bare key `key` to the gap being typed into on `channel`:
/// answers whether it was taken.
#[cfg_attr(not(x86_desktop), allow(dead_code, reason = "only the x86 key hook uses it"))]
pub fn pager_key(channel: u64, key: &str) -> bool {
   let mut slot = PAGER.lock().unwrap_or_else(PoisonError::into_inner);
   let Some(pager) = slot.as_mut().filter(|pager| pager.channel == channel) else {
      return false;
   };
   let told = match pager_typed(pager, key) {
      Typed::Ignored => return false,
      Typed::Taken => None,
      Typed::Went(page) => Some((pager.plugin.clone(), page)),
   };
   drop(slot);
   super::buttons::invalidate_composers();
   if let Some((plugin, page)) = told {
      super::surface::paged(&plugin, Some(page));
   }
   true
}

/// What a key did to a pager.
#[derive(Debug, PartialEq, Eq)]
enum Typed {
   /// No gap is being typed into, so the key is the draft's.
   Ignored,
   Taken,
   /// Enter went to this page.
   Went(usize),
}

/// [`pager_key`] on `pager`.
fn pager_typed(pager: &mut Pager, key: &str) -> Typed {
   let Some((_, digits)) = pager.typing.as_mut() else {
      return Typed::Ignored;
   };
   match key {
      "enter" => {
         let page = digits.parse::<usize>().ok().map(|page| page.clamp(1, pager.pages));
         pager.typing = None;
         if let Some(page) = page {
            pager.page = page;
            return Typed::Went(page);
         }
      },
      "escape" => pager.typing = None,
      "backspace" => {
         digits.pop();
      },
      _ if key.len() == 1
         && key.as_bytes()[0].is_ascii_digit()
         && digits.len() < PAGER_DIGITS =>
      {
         digits.push_str(key);
      },
      _ => {},
   }
   Typed::Taken
}

/// Runs `press` on the open pager.
fn pager_pressed(press: PagerPress) {
   let mut slot = PAGER.lock().unwrap_or_else(PoisonError::into_inner);
   let Some(pager) = slot.as_mut() else {
      return;
   };
   let plugin = pager.plugin.clone();
   let told = match press {
      PagerPress::Panel => return,
      PagerPress::Gap(gap) => {
         pager.typing = Some((gap, String::new()));
         None
      },
      PagerPress::Page(page) => {
         pager.page = page.clamp(1, pager.pages);
         pager.typing = None;
         Some(Some(pager.page))
      },
      PagerPress::Close => {
         *slot = None;
         Some(None)
      },
   };
   drop(slot);
   super::buttons::invalidate_composers();
   if let Some(page) = told {
      super::surface::paged(&plugin, page);
   }
}

/// Drops what `plugin` floats, when it stops.
pub fn forget(plugin: &str) {
   #[cfg(x86_desktop)]
   super::mark::forget(plugin);
   let lines = {
      let mut lines = LINES.lock().unwrap_or_else(PoisonError::into_inner);
      let before = lines.len();
      lines.retain(|line| line.plugin != plugin);
      lines.len() != before
   };
   let popup = {
      let mut popup = POPUP.lock().unwrap_or_else(PoisonError::into_inner);
      let open = popup.as_ref().is_some_and(|open| open.plugin == plugin);
      if open {
         *popup = None;
      }
      open
   };
   let strip = {
      let mut strip = STRIP.lock().unwrap_or_else(PoisonError::into_inner);
      let open = strip.as_ref().is_some_and(|open| open.plugin == plugin);
      if open {
         *strip = None;
      }
      open
   };
   let pager = {
      let mut pager = PAGER.lock().unwrap_or_else(PoisonError::into_inner);
      let open = pager.as_ref().is_some_and(|open| open.plugin == plugin);
      if open {
         *pager = None;
      }
      open
   };
   if lines || popup || strip || pager {
      super::buttons::invalidate_composers();
   }
}

/// Whether a popup is open on `channel`.
#[cfg_attr(not(x86_desktop), allow(dead_code, reason = "only the x86 key hook uses it"))]
pub fn open_on(channel: u64) -> bool {
   POPUP
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .is_some_and(|popup| popup.channel == channel)
}

/// Applies the bare key `key` to the popup open on `channel`.
#[cfg_attr(not(x86_desktop), allow(dead_code, reason = "only the x86 key hook uses it"))]
pub fn navigate(channel: u64, key: &str) -> Nav {
   let mut slot = POPUP.lock().unwrap_or_else(PoisonError::into_inner);
   let nav = step(&mut slot, channel, key);
   drop(slot);
   if nav != Nav::Pass {
      super::buttons::invalidate_composers();
   }
   nav
}

/// [`navigate`] on `slot`, separate for its tests.
fn step(slot: &mut Option<Popup>, channel: u64, key: &str) -> Nav {
   let Some(popup) = slot.as_mut().filter(|popup| popup.channel == channel) else {
      return Nav::Pass;
   };
   let count = popup.items.len();
   match key {
      "up" => {
         popup.selected = (popup.selected + count - 1) % count;
         Nav::Moved
      },
      "down" => {
         popup.selected = (popup.selected + 1) % count;
         Nav::Moved
      },
      "tab" | "enter" => {
         let picked = Nav::Picked(
            popup.plugin.clone(),
            popup.selected,
            popup.items[popup.selected].clone(),
         );
         *slot = None;
         picked
      },
      "escape" => {
         let plugin = popup.plugin.clone();
         *slot = None;
         Nav::Dismissed(plugin)
      },
      _ => Nav::Pass,
   }
}

/// Picks row `index` of the popup, from a click.
fn click(index: usize) {
   let picked = {
      let mut slot = POPUP.lock().unwrap_or_else(PoisonError::into_inner);
      let Some(popup) = slot.as_ref().filter(|popup| index < popup.items.len()) else {
         return;
      };
      let picked = (popup.plugin.clone(), index, popup.items[index].clone());
      *slot = None;
      picked
   };
   super::buttons::invalidate_composers();
   super::surface::picked(&picked.0, Some((picked.1, &picked.2)));
}

/// A press on strip chip `index`, with the right button or not.
fn chip_click(index: usize, right: bool) {
   let picked = STRIP
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .filter(|strip| index < strip.chips.len())
      .map(|strip| (strip.plugin.clone(), strip.chips[index].text.clone()));
   let Some(picked) = picked else {
      return;
   };
   super::surface::chip_pressed(&picked.0, index, &picked.1, right);
}

/// Floats the popup and lines set for `channel` above the bar element in
/// `sret`.
pub fn decorate(sret: *mut RawAnyElement, channel: u64) {
   let popup = POPUP
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .clone()
      .filter(|popup| popup.channel == channel);
   let (inside, lines): (Vec<_>, Vec<_>) = LINES
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .iter()
      .filter(|line| line.channel == channel)
      .map(|line| (line.inside, line.parts.clone()))
      .partition(|(inside, _)| *inside);
   let strip = STRIP
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .clone()
      .filter(|strip| strip.channel == channel);
   let pager = PAGER
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .clone()
      .filter(|pager| pager.channel == channel);
   if popup.is_none() && lines.is_empty() && inside.is_empty() && strip.is_none() && pager.is_none() {
      return;
   }
   let pager = pager.and_then(|pager| pager_row(&pager));
   let float = if popup.is_some() || strip.is_some() {
      let Some(float) = floating(popup.as_ref(), strip.as_ref(), Insets::MESSAGE_BOX) else {
         return;
      };
      Some(float)
   } else {
      None
   };
   let side = if lines.is_empty() {
      None
   } else {
      let Some(side) = line_panel(&lines) else {
         return;
      };
      Some(side)
   };
   let corner = if inside.is_empty() {
      None
   } else {
      line_corner(&inside)
   };
   let Some(mut wrap) = raw_div() else { return };
   // Like the bar `buttons::decorate` wraps: as wide as its parent allows.
   style_div(&mut wrap, |s| {
      s.length(s.at.size[0], gpui::W_FULL);
      s.length(s.at.min_size[0], gpui_px(0.0));
      s.float(s.at.flex_shrink, 1.0);
   });
   // SAFETY: moves the rendered element out of `sret`, which gets it back
   // or the wrapper holding it.
   let mut bar = unsafe { ptr::read(sret) };
   if !push_any(&mut wrap, &mut bar) {
      // SAFETY: puts back the element read above, which nothing took.
      unsafe { ptr::write(sret, bar) };
      return;
   }
   for float in [corner, float, side, pager].into_iter().flatten() {
      wrap = push_div(wrap, float);
   }
   write_any(wrap, sret);
}

/// The popup and strip set for the text field `field`, over the box it is in.
#[cfg(x86_desktop)]
pub(super) fn over_field(field: u64) -> Option<RawAnyElement> {
   let popup = POPUP
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .clone()
      .filter(|popup| popup.channel == field);
   let strip = STRIP
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .clone()
      .filter(|strip| strip.channel == field);
   if popup.is_none() && strip.is_none() {
      return None;
   }
   gpui::div_any(floating(popup.as_ref(), strip.as_ref(), Insets::FIELD)?)
}

/// How far a box's edge and its text are inside what the popup hangs from.
#[derive(Clone, Copy)]
struct Insets {
   edge: f32,
   text: f32,
}

impl Insets {
   const MESSAGE_BOX: Self = Self {
      edge: BOX_INSET,
      text: TEXT_INSET,
   };
   /// The box that follows a field's focus holds nothing but its text.
   #[cfg_attr(not(x86_desktop), allow(dead_code, reason = "other fields are read on x86 only"))]
   const FIELD: Self = Self {
      edge: 0.0,
      text: 0.0,
   };
}

/// The absolutely placed column above the bar.
/// Discord's floating surface, as the original strip and menus use, kept
/// near opaque so a see-through theme over a wallpaper can't wash it out.
fn floating_background() -> [f32; 4] {
   let color = ["background-surface-highest", "background-floating"]
      .iter()
      .find_map(|name| mana_theme::read_token(name))
      .unwrap_or_else(|| mana_theme::sunbird_palette().bg_surface);
   let [h, s, l, a] = mana_theme::color_to_hsla(color, None);
   [h, s, l, a.max(0.92)]
}

fn floating(popup: Option<&Popup>, strip: Option<&Strip>, insets: Insets) -> Option<RawDiv> {
   let palette = mana_theme::sunbird_palette();
   let mut column = v_stack(6.0)?;
   style_div(&mut column, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      // 6px clear of the box, as the original strip.
      s.length(s.at.inset[2], gpui::fraction(1.0));
      s.length(s.at.padding[2], zoomed(6.0));
      s.length(s.at.inset[1], gpui_px(insets.edge));
      s.length(s.at.inset[3], gpui_px(insets.edge));
      s.set(s.at.align_items, ALIGN_START);
   });
   if let Some(popup) = popup {
      let mut list = v_stack(0.0)?;
      style_div(&mut list, |s| {
         s.solid_background(floating_background());
         s.lengths(&s.at.corner_radii, zoomed(8.0));
         s.lengths(&s.at.padding, zoomed(4.0));
         s.length(s.at.min_size[0], zoomed(240.0));
      });
      if let Some(title) = &popup.title {
         list = push_div(list, text_div(title, mana_theme::color_to_hsla(palette.text_muted, None), 12.0)?);
      }
      for (index, item) in popup.items.iter().enumerate() {
         let mut row = text_div(item, mana_theme::color_to_hsla(palette.text, None), 14.0)?;
         style_div(&mut row, |s| {
            pad(s, 8.0, 4.0);
            s.lengths(&s.at.corner_radii, zoomed(4.0));
            if index == popup.selected {
               s.solid_background(mana_theme::color_to_hsla(palette.accent, Some(0.35)));
            }
         });
         gpui::pointing(&mut row);
         // Row `index` rides in the data pointer, one past it so it is
         // never null.
         modal::listen_mouse_down(&mut row, ptr::without_provenance_mut(index + 1), &ROW_VTBL);
         list = push_div(list, row);
      }
      column = push_div(column, list);
   }
   if let Some(strip) = strip {
      column = push_div(column, placed(strip, insets.text)?);
   }
   Some(column)
}

/// Padding left and right by `x` and above and below by `y`, at Discord's zoom.
fn pad(s: &gpui::Style, x: f32, y: f32) {
   for (edge, px) in s.at.padding.iter().zip([y, x, y, x]) {
      s.length(*edge, zoomed(px));
   }
}

/// The strip in a row as wide as the box, at its [`Place`].
fn placed(strip: &Strip, text_inset: f32) -> Option<RawDiv> {
   let mut row = gpui::h_row(0.0, false)?;
   let (margin, justify) = match &strip.place {
      Place::Word(_) => (8.0, ALIGN_START),
      Place::Left => (12.0, ALIGN_START),
      Place::Right => (12.0, JUSTIFY_END),
      Place::Center => (12.0, JUSTIFY_CENTER),
   };
   style_div(&mut row, |s| {
      s.length(s.at.size[0], gpui::W_FULL);
      pad(s, margin, 0.0);
      s.set(s.at.justify_content, justify);
   });
   if let Place::Word(text) = &strip.place {
      // The text laid out unseen, so the strip starts where it ends less the
      // highlighted chip's middle. The holder never gets narrower than
      // nothing and gives way first, which keeps the strip inside the box.
      let mut ghost = text_div(text, [0.0; 4], 16.0)?;
      style_div(&mut ghost, |s| {
         s.set(s.at.white_space, WHITE_SPACE_NOWRAP);
         s.float(s.at.flex_shrink, 0.0);
         s.length(s.at.line_height, gpui_px(1.0));
         s.length(s.at.size[1], gpui_px(1.0));
         s.length(s.at.margin[3], zoomed(text_inset - margin));
         s.length(s.at.margin[1], zoomed(-highlight_middle(&strip.chips)));
      });
      let mut holder = gpui::h_row(0.0, false)?;
      style_div(&mut holder, |s| {
         s.length(s.at.min_size[0], gpui_px(0.0));
         s.float(s.at.flex_shrink, 1.0);
         s.set(s.at.overflow_x, OVERFLOW_HIDDEN);
      });
      row = push_div(row, push_div(holder, ghost));
   }
   let mut pill = strip_row(strip)?;
   style_div(&mut pill, |s| s.float(s.at.flex_shrink, 0.0));
   Some(push_div(row, pill))
}

/// About how far into the strip the middle of its highlighted chip is.
fn highlight_middle(chips: &[Chip]) -> f32 {
   /// The average advance of the interface font, in shares of its size.
   const ADVANCE: f32 = 0.54;
   let letters =
      |text: &str| f32::from(u16::try_from(text.chars().count()).unwrap_or(u16::MAX));
   let width = |chip: &Chip| {
      let hint = chip
         .hint
         .as_ref()
         .map_or(0.0, |hint| letters(hint).mul_add(10.0 * ADVANCE, 14.0));
      letters(&chip.text)
         .mul_add(14.0 * ADVANCE, 24.0 + hint)
         .clamp(CHIP_MIN, CHIP_MAX)
   };
   let at = chips.iter().position(|chip| chip.kind.highlighted()).unwrap_or(0);
   let before: f32 = chips.iter().take(at).map(|chip| width(chip) + 2.0).sum();
   4.0 + before + chips.get(at).map_or(0.0, width) / 2.0
}

/// The plugins' lines, like a character count, over the bar's right end where
/// the original draws its counter, clear of the message text on the left.
fn line_panel(lines: &[(bool, Vec<Part>)]) -> Option<RawDiv> {
   let mut column = v_stack(2.0)?;
   style_div(&mut column, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.length(s.at.inset[2], gpui::fraction(1.0));
      s.length(s.at.inset[1], gpui_px(0.0));
      s.length(s.at.padding[2], zoomed(6.0));
   });
   // A panel of its own so the lines stay readable over the messages.
   let mut panel = v_stack(2.0)?;
   style_div(&mut panel, |s| {
      s.solid_background(floating_background());
      s.lengths(&s.at.corner_radii, zoomed(8.0));
      pad(s, 6.0, 4.0);
   });
   for (_, parts) in lines {
      let mut line = line_row(parts)?;
      style_div(&mut line, |s| pad(s, 4.0, 0.0));
      panel = push_div(panel, line);
   }
   Some(push_div(column, panel))
}

/// The lines inside the box, over its bottom right corner. Nothing in it
/// listens, so a click there still reaches the box.
fn line_corner(lines: &[(bool, Vec<Part>)]) -> Option<RawDiv> {
   let (bottom, right) = INSIDE;
   let mut column = v_stack(0.0)?;
   style_div(&mut column, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.length(s.at.inset[2], gpui_px(bottom));
      s.length(s.at.inset[1], gpui_px(BOX_INSET + right));
   });
   for (_, parts) in lines {
      column = push_div(column, line_row(parts)?);
   }
   Some(column)
}

/// A line's parts side by side, each in its color.
fn line_row(parts: &[Part]) -> Option<RawDiv> {
   let mut row = gpui::h_row(0.0, false)?;
   for part in parts {
      let mut text = text_div(&part.text, part.tone.color(), 12.0)?;
      style_div(&mut text, |s| {
         s.set(s.at.white_space, WHITE_SPACE_NOWRAP);
         s.float(s.at.flex_shrink, 0.0);
      });
      row = push_div(row, text);
   }
   Some(row)
}

/// The strip, drawn as the original autocorrect's: a 32px pill with a
/// subtle border, chips split by thin rules, the highlighted chip tinted
/// with a 2px accent line under a fix, and a key cap on the chip the key
/// takes.
fn strip_row(strip: &Strip) -> Option<RawDiv> {
   let palette = mana_theme::sunbird_palette();
   let hsla = |color, alpha| mana_theme::color_to_hsla(color, alpha);
   let mut row = gpui::h_row(2.0, false)?;
   style_div(&mut row, |s| {
      s.length(s.at.size[1], zoomed(32.0));
      s.lengths(&s.at.padding, zoomed(3.0));
      s.lengths(&s.at.border_widths, gpui_px(1.0));
      s.hsla(s.at.border_color, hsla(palette.border, Some(0.6)));
      s.lengths(&s.at.corner_radii, zoomed(8.0));
      s.solid_background(floating_background());
   });
   let hover = gpui::supports_hover_style();
   for (index, chip) in strip.chips.iter().enumerate() {
      // The rule between two chips, left out beside a highlighted one as
      // the original hides it there.
      if index > 0 && !chip.kind.highlighted() && !strip.chips[index - 1].kind.highlighted() {
         let mut rule = raw_div()?;
         style_div(&mut rule, |s| {
            s.length(s.at.size[0], gpui_px(1.0));
            s.length(s.at.size[1], zoomed(16.0));
            s.solid_background(hsla(palette.border, None));
         });
         row = push_div(row, rule);
      }
      let color = if chip.kind.muted() {
         hsla(palette.text_muted, None)
      } else {
         hsla(palette.text, None)
      };
      let mut cell = gpui::h_row(6.0, false)?;
      style_div(&mut cell, |s| {
         s.length(s.at.size[1], gpui::fraction(1.0));
         s.length(s.at.min_size[0], zoomed(CHIP_MIN));
         s.length(s.at.max_size[0], zoomed(CHIP_MAX));
         pad(s, 12.0, 0.0);
         s.set(s.at.justify_content, JUSTIFY_CENTER);
         s.lengths(&s.at.corner_radii, zoomed(5.0));
         match chip.kind {
            ChipKind::Fix => {
               s.solid_background(hsla(palette.accent, Some(0.22)));
               s.length(s.at.border_widths[2], zoomed(2.0));
               s.hsla(s.at.border_color, hsla(palette.accent, None));
            },
            ChipKind::Primary => s.solid_background(hsla(palette.text, Some(0.08))),
            _ => {},
         }
      });
      if hover {
         gpui::hover_style(&mut cell, &format!("phoenix-chip-{index}"), |s| {
            s.solid_background(hsla(palette.text, Some(if chip.kind.highlighted() { 0.14 } else { 0.06 })));
         });
      }
      let mut label = text_div(&chip.text, color, 14.0)?;
      style_div(&mut label, |s| {
         if let Some(field) = s.at.font_weight {
            s.float(field, if chip.kind.highlighted() { 600.0 } else { 500.0 });
         }
         s.length(s.at.line_height, zoomed(18.0));
      });
      cell = push_div(cell, label);
      if let Some(hint) = &chip.hint {
         let mut cap = text_div(hint, hsla(palette.text_muted, None), 10.0)?;
         style_div(&mut cap, |s| {
            s.length(s.at.line_height, zoomed(14.0));
            pad(s, 4.0, 0.0);
            s.lengths(&s.at.corner_radii, zoomed(3.0));
            s.solid_background(hsla(palette.text, Some(0.1)));
         });
         cell = push_div(cell, cap);
      }
      gpui::pointing(&mut cell);
      // Chip `index` rides in the data pointer, one past it so it is never
      // null.
      modal::listen_mouse_down(&mut cell, ptr::without_provenance_mut(index + 1), &CHIP_VTBL);
      let Some(tooltip) = &chip.tooltip else {
         row = push_div(row, cell);
         continue;
      };
      let id = format!("phoenix-strip-{index}");
      push_any(&mut row, &mut super::buttons::with_tooltip(cell, &id, tooltip)?);
   }
   Some(row)
}

/// `name` in the theme, or `fallback` where it has none.
fn token(name: &str, fallback: phoenix_themes::Color) -> phoenix_themes::Color {
   mana_theme::read_token(name).unwrap_or(fallback)
}

/// The pager in a row as wide as the box, sitting right on top of it.
fn pager_row(pager: &Pager) -> Option<RawDiv> {
   let palette = mana_theme::sunbird_palette();
   let hsla = |color| mana_theme::color_to_hsla(color, None);
   let strong = hsla(token("text-strong", palette.text));
   let mut panel = gpui::h_row(10.0, false)?;
   style_div(&mut panel, |s| {
      s.solid_background(hsla(mana_theme::floored(token(
         "background-base-lowest",
         palette.bg_surface,
      ))));
      s.lengths(&s.at.padding, zoomed(10.0));
      s.float(s.at.flex_shrink, 0.0);
   });
   let mut buttons = gpui::h_row(0.0, false)?;
   buttons = push_div(buttons, pager_end(pager, false, strong)?);
   for cell in pager_cells(pager.page, pager.pages) {
      let cell = match cell {
         PagerCell::Page(page) => pager_page(page, page == pager.page, strong)?,
         PagerCell::Gap(gap) => pager_gap(pager, gap)?,
      };
      buttons = push_div(buttons, cell);
   }
   buttons = push_div(buttons, pager_end(pager, true, strong)?);
   panel = push_div(panel, buttons);

   let mut close = gpui::h_row(0.0, false)?;
   if let Some(mut cross) = gpui::svg_any(
      "icons/XLarge.svg",
      zoomed(20.0),
      hsla(token("interactive-text-default", palette.text_muted)),
   ) {
      push_any(&mut close, &mut cross);
   } else {
      close = push_div(close, text_div("\u{d7}", strong, 20.0)?);
   }
   pager_listen(&mut close, PagerPress::Close);
   panel = push_div(panel, close);
   modal::listen_mouse_down(
      &mut panel,
      ptr::without_provenance_mut(PagerPress::Panel.pack()),
      &PAGER_VTBL,
   );

   let mut row = gpui::h_row(0.0, false)?;
   style_div(&mut row, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.length(s.at.inset[2], gpui::fraction(1.0));
      s.length(s.at.inset[1], gpui_px(0.0));
      s.length(s.at.inset[3], gpui_px(0.0));
      s.set(s.at.justify_content, JUSTIFY_CENTER);
   });
   Some(push_div(row, panel))
}

fn pager_listen(div: &mut RawDiv, press: PagerPress) {
   gpui::pointing(div);
   modal::listen_mouse_down(div, ptr::without_provenance_mut(press.pack()), &PAGER_VTBL);
}

/// A pager button's box: 28px, fully round, tinted under the pointer.
fn pager_button(id: &str, color: [f32; 4], plain: bool) -> Option<RawDiv> {
   let mut cell = gpui::h_row(0.0, false)?;
   style_div(&mut cell, |s| {
      s.length(s.at.size[1], zoomed(28.0));
      s.length(s.at.min_size[0], zoomed(28.0));
      s.lengths(&s.at.margin, zoomed(4.0));
      s.lengths(&s.at.corner_radii, zoomed(14.0));
      pad(s, 6.0, 0.0);
      s.set(s.at.justify_content, JUSTIFY_CENTER);
      s.hsla(s.at.text_color, color);
   });
   if plain && gpui::supports_hover_style() {
      let palette = mana_theme::sunbird_palette();
      let tint = mana_theme::read_token("background-mod-normal").map_or_else(
         || mana_theme::color_to_hsla(palette.text, Some(0.08)),
         |tint| mana_theme::color_to_hsla(tint, None),
      );
      gpui::hover_style(&mut cell, id, |s| s.solid_background(tint));
   }
   Some(cell)
}

fn pager_label(text: &str, color: [f32; 4]) -> Option<RawDiv> {
   let mut label = text_div(text, color, 14.0)?;
   style_div(&mut label, |s| {
      if let Some(field) = s.at.font_weight {
         s.float(field, 600.0);
      }
      s.length(s.at.line_height, zoomed(16.0));
      s.set(s.at.white_space, WHITE_SPACE_NOWRAP);
   });
   Some(label)
}

fn pager_page(page: usize, selected: bool, strong: [f32; 4]) -> Option<RawDiv> {
   let color = if selected { [0.0, 0.0, 1.0, 1.0] } else { strong };
   let mut cell = pager_button(&format!("phoenix-pager-{page}"), color, !selected)?;
   if selected {
      let fill = token("background-brand", mana_theme::sunbird_palette().accent);
      style_div(&mut cell, |s| s.solid_background(mana_theme::color_to_hsla(fill, None)));
   }
   cell = push_div(cell, pager_label(&page.to_string(), color)?);
   pager_listen(&mut cell, PagerPress::Page(page));
   Some(cell)
}

/// Back or, when `next`, Next, faded and dead at its end of the pages.
fn pager_end(pager: &Pager, next: bool, strong: [f32; 4]) -> Option<RawDiv> {
   let to = if next {
      (pager.page < pager.pages).then_some(pager.page + 1)
   } else {
      (pager.page > 1).then(|| pager.page - 1)
   };
   let [h, s, l, a] = strong;
   let color = if to.is_some() { strong } else { [h, s, l, a * 0.5] };
   let id = if next { "phoenix-pager-next" } else { "phoenix-pager-back" };
   let mut cell = pager_button(id, color, to.is_some())?;
   style_div(&mut cell, |s| {
      let (right, left) = if next { (8.0, 12.0) } else { (12.0, 8.0) };
      s.length(s.at.padding[1], zoomed(right));
      s.length(s.at.padding[3], zoomed(left));
   });
   let path = if next { "icons/ChevronSmallRight.svg" } else { "icons/ChevronSmallLeft.svg" };
   let mut icon = gpui::svg_any(path, zoomed(14.0), color);
   let mut label = pager_label(if next { "Next" } else { "Back" }, color)?;
   if icon.is_some() {
      style_div(&mut label, |s| s.length(s.at.margin[if next { 1 } else { 3 }], zoomed(4.0)));
   }
   if !next && let Some(icon) = &mut icon {
      push_any(&mut cell, icon);
   }
   cell = push_div(cell, label);
   if next && let Some(icon) = &mut icon {
      push_any(&mut cell, icon);
   }
   if let Some(to) = to {
      pager_listen(&mut cell, PagerPress::Page(to));
   }
   Some(cell)
}

/// The dots of a run of left out pages, or the box a page is typed into.
fn pager_gap(pager: &Pager, gap: Gap) -> Option<RawDiv> {
   let palette = mana_theme::sunbird_palette();
   let color = mana_theme::color_to_hsla(token("text-default", palette.text), None);
   let typed = pager.typing.as_ref().filter(|(at, _)| *at == gap);
   let mut cell = gpui::h_row(0.0, false)?;
   style_div(&mut cell, |s| {
      s.length(s.at.size[0], zoomed(if typed.is_some() { 50.0 } else { 28.0 }));
      s.set(s.at.justify_content, JUSTIFY_CENTER);
      for (edge, px) in s.at.margin.iter().zip([8.0, 4.0, 8.0, 4.0]) {
         s.length(*edge, zoomed(px));
      }
      if typed.is_some() {
         s.length(s.at.size[1], zoomed(28.0));
         s.lengths(&s.at.corner_radii, zoomed(4.0));
         s.lengths(&s.at.border_widths, gpui_px(1.0));
         s.hsla(s.at.border_color, mana_theme::color_to_hsla(palette.accent, None));
      }
   });
   let text = typed.map_or_else(|| "\u{2026}".to_owned(), |(_, digits)| format!("{digits}|"));
   let mut label = pager_label(&text, color)?;
   if typed.is_none() {
      style_div(&mut label, |s| s.length(s.at.font_size, zoomed(12.0)));
   }
   cell = push_div(cell, label);
   pager_listen(&mut cell, PagerPress::Gap(gap));
   Some(cell)
}

fn text_div(text: &str, color: [f32; 4], size: f32) -> Option<RawDiv> {
   let mut div = raw_div()?;
   style_div(&mut div, |s| {
      s.length(s.at.font_size, zoomed(size));
      s.length(s.at.line_height, zoomed(size + 6.0));
      s.hsla(s.at.text_color, color);
   });
   let mut text = str_to_any(text)?;
   push_any(&mut div, &mut text);
   Some(div)
}

/// A click on a popup row, zero-sized like the chat bar buttons' presses.
static ROW_VTBL: RcFnVtbl = RcFnVtbl {
   drop_in_place: noop_drop as *const c_void,
   size:          0,
   align:         1,
   call_once:     row_press as *const c_void,
   call_mut:      row_press as *const c_void,
   call:          row_press as *const c_void,
   extra:         ptr::null(),
};

const unsafe extern "C" fn noop_drop(_data: *mut u8) {}

/// A press on a strip chip.
static CHIP_VTBL: RcFnVtbl = RcFnVtbl {
   drop_in_place: noop_drop as *const c_void,
   size:          0,
   align:         1,
   call_once:     chip_press as *const c_void,
   call_mut:      chip_press as *const c_void,
   call:          chip_press as *const c_void,
   extra:         ptr::null(),
};

/// Rust ABI like the `Fn::call` slot it fills, see `modal::scrim_press`.
unsafe fn chip_press(
   data: *const u8,
   event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   app: *mut u8,
) {
   /// `MouseDownEvent::button`'s byte, as `composer::mouse_press` reads it.
   const BUTTON: usize = 0x10;
   const RIGHT: u8 = 3;
   let _ = panic::catch_unwind(|| {
      if phase == modal::PHASE_BUBBLE && modal::hovered(hitbox, window) {
         // SAFETY: GPUI hands listeners its live MouseDownEvent.
         let right = !event.is_null() && unsafe { event.add(BUTTON).read() } == RIGHT;
         // The strip floats over the messages; keep the press from opening
         // the menu of the message under it too.
         // SAFETY: GPUI hands mouse listeners the live `&mut App`.
         unsafe { modal::stop_propagation(app) };
         let channel = STRIP.lock().unwrap_or_else(PoisonError::into_inner).as_ref().map(|strip| strip.channel);
         if let Some(channel) = channel {
            // SAFETY: GPUI hands mouse listeners the live `&mut Window`.
            unsafe { super::draft::refocus(window, channel) };
         }
         chip_click(data.addr() - 1, right);
      }
   });
}

/// A press on the pager, or in the capture phase anywhere else.
static PAGER_VTBL: RcFnVtbl = RcFnVtbl {
   drop_in_place: noop_drop as *const c_void,
   size:          0,
   align:         1,
   call_once:     pager_press as *const c_void,
   call_mut:      pager_press as *const c_void,
   call:          pager_press as *const c_void,
   extra:         ptr::null(),
};

/// Rust ABI like the `Fn::call` slot it fills, see `modal::scrim_press`.
unsafe fn pager_press(
   data: *const u8,
   _event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   app: *mut u8,
) {
   let _ = panic::catch_unwind(|| {
      let press = PagerPress::unpack(data.addr());
      let inside = modal::hovered(hitbox, window);
      if phase == modal::PHASE_CAPTURE {
         // Like the original, a press anywhere else closes it and still
         // does what it was for.
         if press == PagerPress::Panel && !inside {
            pager_pressed(PagerPress::Close);
         }
         return;
      }
      if phase != modal::PHASE_BUBBLE || !inside {
         return;
      }
      // SAFETY: GPUI hands mouse listeners the live `&mut App`.
      unsafe { modal::stop_propagation(app) };
      if matches!(press, PagerPress::Gap(_)) {
         let channel =
            PAGER.lock().unwrap_or_else(PoisonError::into_inner).as_ref().map(|pager| pager.channel);
         if let Some(channel) = channel {
            // The typed page number arrives through the box's keys.
            // SAFETY: GPUI hands mouse listeners the live `&mut Window`.
            unsafe { super::draft::refocus(window, channel) };
         }
      }
      pager_pressed(press);
   });
}

/// Rust ABI like the `Fn::call` slot it fills, see `modal::scrim_press`.
unsafe fn row_press(
   data: *const u8,
   _event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   app: *mut u8,
) {
   let _ = panic::catch_unwind(|| {
      if phase == modal::PHASE_BUBBLE && modal::hovered(hitbox, window) {
         // SAFETY: GPUI hands mouse listeners the live `&mut App`.
         unsafe { modal::stop_propagation(app) };
         let channel = POPUP.lock().unwrap_or_else(PoisonError::into_inner).as_ref().map(|popup| popup.channel);
         if let Some(channel) = channel {
            // SAFETY: GPUI hands mouse listeners the live `&mut Window`.
            unsafe { super::draft::refocus(window, channel) };
         }
         click(data.addr() - 1);
      }
   });
}

#[cfg(test)]
mod tests {
   use super::*;

   fn open() -> Popup {
      Popup {
         plugin:   "autocorrect".to_owned(),
         channel:  7,
         title:    None,
         items:    vec!["the".to_owned(), "then".to_owned(), "they".to_owned()],
         selected: 0,
      }
   }

   #[test]
   fn arrows_wrap_and_tab_picks() {
      let mut slot = Some(open());
      assert_eq!(step(&mut slot, 8, "down"), Nav::Pass, "another channel");
      assert_eq!(step(&mut slot, 7, "up"), Nav::Moved);
      assert_eq!(slot.as_ref().unwrap().selected, 2);
      assert_eq!(step(&mut slot, 7, "down"), Nav::Moved);
      assert_eq!(step(&mut slot, 7, "down"), Nav::Moved);
      assert_eq!(step(&mut slot, 7, "a"), Nav::Pass);
      assert_eq!(
         step(&mut slot, 7, "tab"),
         Nav::Picked("autocorrect".to_owned(), 1, "then".to_owned())
      );
      assert!(slot.is_none());
   }

   #[test]
   fn escape_dismisses() {
      let mut slot = Some(open());
      assert_eq!(step(&mut slot, 7, "escape"), Nav::Dismissed("autocorrect".to_owned()));
      assert!(slot.is_none());
      assert_eq!(step(&mut slot, 7, "enter"), Nav::Pass);
   }

   #[test]
   fn a_pager_shows_the_pages_discord_does() {
      let text = |page, pages| {
         pager_cells(page, pages)
            .into_iter()
            .map(|cell| {
               match cell {
                  PagerCell::Page(page) => page.to_string(),
                  PagerCell::Gap(_) => "-".to_owned(),
               }
            })
            .collect::<Vec<_>>()
            .join(" ")
      };
      assert_eq!(text(1, 2), "1 2");
      assert_eq!(text(5, 5), "1 2 3 4 5");
      assert_eq!(text(1, 9), "1 2 3 - 9");
      assert_eq!(text(5, 9), "1 - 5 - 9");
      assert_eq!(text(9, 9), "1 - 7 8 9");
      assert_eq!(text(4, 6), "1 - 4 5 6");
   }

   #[test]
   fn a_pager_press_survives_its_pointer() {
      for press in [
         PagerPress::Panel,
         PagerPress::Close,
         PagerPress::Gap(Gap::Before),
         PagerPress::Gap(Gap::After),
         PagerPress::Page(1),
         PagerPress::Page(77),
      ] {
         assert_ne!(press.pack(), 0);
         assert_eq!(PagerPress::unpack(press.pack()), press);
      }
   }

   #[test]
   fn a_page_number_is_typed_into_a_gap() {
      let mut pager = Pager {
         plugin:  "find-reply".to_owned(),
         channel: 7,
         page:    1,
         pages:   30,
         typing:  None,
      };
      assert_eq!(pager_typed(&mut pager, "4"), Typed::Ignored, "keys go to the draft");
      pager.typing = Some((Gap::After, String::new()));
      for key in ["1", "x", "9", "backspace", "2"] {
         assert_eq!(pager_typed(&mut pager, key), Typed::Taken);
      }
      assert_eq!(pager_typed(&mut pager, "enter"), Typed::Went(12));
      assert_eq!((pager.page, pager.typing.is_none()), (12, true));
      pager.typing = Some((Gap::Before, "99".to_owned()));
      assert_eq!(pager_typed(&mut pager, "enter"), Typed::Went(30), "past the last page");
   }

   #[test]
   fn a_line_is_cut_across_its_parts() {
      let part = |text: &str| Part {
         text: text.to_owned(),
         tone: Tone::Normal,
      };
      let long = "x".repeat(MAX_CHARS - 1);
      assert_eq!(clip_parts(vec![part(&long), part(""), part("ab"), part("c")]), [
         part(&long),
         part("a")
      ]);
   }

   #[test]
   fn tones_parse() {
      assert_eq!(Tone::parse(None), Some(Tone::Normal));
      assert_eq!(Tone::parse(Some("danger")), Some(Tone::Danger));
      assert_eq!(Tone::parse(Some("loud")), None);
   }

   #[test]
   fn chip_kinds_parse() {
      assert_eq!(ChipKind::parse(None), Some(ChipKind::Plain));
      assert_eq!(ChipKind::parse(Some("fix")), Some(ChipKind::Fix));
      assert!(ChipKind::Fix.highlighted() && ChipKind::Primary.highlighted());
      assert!(ChipKind::Undo.muted() && !ChipKind::Plain.muted());
      assert_eq!(ChipKind::parse(Some("loud")), None);
   }
}
