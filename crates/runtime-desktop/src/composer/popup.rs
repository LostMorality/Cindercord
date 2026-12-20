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

/// How a plugin's line reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
   Normal,
   Warning,
   Danger,
}

impl Tone {
   pub fn parse(name: Option<&str>) -> Option<Self> {
      match name {
         None | Some("normal") => Some(Self::Normal),
         Some("warning") => Some(Self::Warning),
         Some("danger") => Some(Self::Danger),
         Some(_) => None,
      }
   }
}

struct Line {
   plugin:  String,
   channel: u64,
   text:    String,
   tone:    Tone,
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

static LINES: Mutex<Vec<Line>> = Mutex::new(Vec::new());
static POPUP: Mutex<Option<Popup>> = Mutex::new(None);
static STRIP: Mutex<Option<Strip>> = Mutex::new(None);

fn clip(text: &str) -> String {
   text.chars().take(MAX_CHARS).collect()
}

/// Sets or, with `None`, clears `plugin`'s line on `channel`.
pub fn set_line(plugin: &str, channel: u64, text: Option<&str>, tone: Tone) {
   let mut lines = LINES.lock().unwrap_or_else(PoisonError::into_inner);
   lines.retain(|line| line.plugin != plugin);
   if let Some(text) = text.filter(|text| !text.is_empty()) {
      lines.push(Line {
         plugin: plugin.to_owned(),
         channel,
         text: clip(text),
         tone,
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

/// Drops what `plugin` floats, when it stops.
pub fn forget(plugin: &str) {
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
   if lines || popup || strip {
      super::buttons::invalidate_composers();
   }
}

/// Whether a popup is open on `channel`.
pub fn open_on(channel: u64) -> bool {
   POPUP
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .is_some_and(|popup| popup.channel == channel)
}

/// Applies the bare key `key` to the popup open on `channel`.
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
   let lines: Vec<(String, Tone)> = LINES
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .iter()
      .filter(|line| line.channel == channel)
      .map(|line| (line.text.clone(), line.tone))
      .collect();
   let strip = STRIP
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .clone()
      .filter(|strip| strip.channel == channel);
   if popup.is_none() && lines.is_empty() && strip.is_none() {
      return;
   }
   let float = if popup.is_some() || strip.is_some() {
      let Some(float) = floating(popup.as_ref(), strip.as_ref()) else {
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
   for float in [float, side].into_iter().flatten() {
      wrap = push_div(wrap, float);
   }
   write_any(wrap, sret);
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

fn floating(popup: Option<&Popup>, strip: Option<&Strip>) -> Option<RawDiv> {
   let palette = mana_theme::sunbird_palette();
   let mut column = v_stack(6.0)?;
   style_div(&mut column, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      // 6px clear of the box, as the original strip.
      s.length(s.at.inset[2], gpui::fraction(1.0));
      s.length(s.at.padding[2], zoomed(6.0));
      s.length(s.at.inset[1], gpui_px(BOX_INSET));
      s.length(s.at.inset[3], gpui_px(BOX_INSET));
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
      column = push_div(column, placed(strip)?);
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
fn placed(strip: &Strip) -> Option<RawDiv> {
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
         s.length(s.at.margin[3], zoomed(TEXT_INSET - margin));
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
fn line_panel(lines: &[(String, Tone)]) -> Option<RawDiv> {
   let palette = mana_theme::sunbird_palette();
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
   for (text, tone) in lines {
      let color = match tone {
         Tone::Normal => mana_theme::color_to_hsla(palette.text_muted, None),
         Tone::Warning => gpui::argb_to_hsla(WARNING),
         Tone::Danger => mana_theme::color_to_hsla(palette.danger, None),
      };
      let mut line = text_div(text, color, 12.0)?;
      style_div(&mut line, |s| pad(s, 4.0, 0.0));
      panel = push_div(panel, line);
   }
   Some(push_div(column, panel))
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
      row = push_div(row, cell);
   }
   Some(row)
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
