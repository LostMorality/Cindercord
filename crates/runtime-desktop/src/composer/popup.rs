//! What plugins float above the message box: one suggestion popup, whose
//! rows are clicked or picked with the arrows and Tab or Enter, and a line
//! of text per plugin, like a character count.
//!
//! Both sit over the chat bar's button row's right edge, positioned
//! absolutely so the bar keeps its own layout, and draw only on the
//! channel they were set for.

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
   },
   mana_theme,
   modal,
};

/// `Position::Absolute`, as `gpui` draws its accent bars.
const POSITION_ABSOLUTE: u8 = 1;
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

static LINES: Mutex<Vec<Line>> = Mutex::new(Vec::new());
static POPUP: Mutex<Option<Popup>> = Mutex::new(None);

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
   if lines || popup {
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
   if popup.is_none() && lines.is_empty() {
      return;
   }
   let Some(float) = floating(popup.as_ref(), &lines) else {
      return;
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
   write_any(push_div(wrap, float), sret);
}

/// The absolutely placed column above the bar.
fn floating(popup: Option<&Popup>, lines: &[(String, Tone)]) -> Option<RawDiv> {
   let palette = mana_theme::sunbird_palette();
   let mut column = v_stack(4.0)?;
   style_div(&mut column, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.length(s.at.inset[2], gpui::fraction(1.0));
      // Left-aligned like a keyboard's suggestion bar, clear of the toasts
      // stacked at the bottom right.
      s.length(s.at.inset[3], gpui_px(0.0));
      // A panel of its own so the lines stay readable over the messages.
      s.solid_background(mana_theme::color_to_hsla(palette.bg_surface, None));
      s.lengths(&s.at.corner_radii, gpui_px(8.0));
      s.pad_xy(6.0, 4.0);
   });
   if let Some(popup) = popup {
      let mut list = v_stack(0.0)?;
      style_div(&mut list, |s| {
         s.solid_background(mana_theme::color_to_hsla(palette.bg_surface, None));
         s.lengths(&s.at.corner_radii, gpui_px(8.0));
         s.lengths(&s.at.padding, gpui_px(4.0));
         s.length(s.at.min_size[0], gpui_px(240.0));
      });
      if let Some(title) = &popup.title {
         list = push_div(list, text_div(title, mana_theme::color_to_hsla(palette.text_muted, None), 12.0)?);
      }
      for (index, item) in popup.items.iter().enumerate() {
         let mut row = text_div(item, mana_theme::color_to_hsla(palette.text, None), 14.0)?;
         style_div(&mut row, |s| {
            s.pad_xy(8.0, 4.0);
            s.lengths(&s.at.corner_radii, gpui_px(4.0));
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
   for (text, tone) in lines {
      let color = match tone {
         Tone::Normal => mana_theme::color_to_hsla(palette.text_muted, None),
         Tone::Warning => gpui::argb_to_hsla(WARNING),
         Tone::Danger => mana_theme::color_to_hsla(palette.danger, None),
      };
      let mut line = text_div(text, color, 12.0)?;
      style_div(&mut line, |s| s.pad_xy(4.0, 0.0));
      column = push_div(column, line);
   }
   Some(column)
}

fn text_div(text: &str, color: [f32; 4], size: f32) -> Option<RawDiv> {
   let mut div = raw_div()?;
   style_div(&mut div, |s| {
      s.length(s.at.font_size, gpui_px(size));
      s.length(s.at.line_height, gpui_px(size + 6.0));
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

/// Rust ABI like the `Fn::call` slot it fills, see `modal::scrim_press`.
unsafe fn row_press(
   data: *const u8,
   _event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   _app: *mut u8,
) {
   let _ = panic::catch_unwind(|| {
      if phase == modal::PHASE_BUBBLE && modal::hovered(hitbox, window) {
         click(data.addr() - 1);
      }
   });
}

#[cfg(test)]
mod tests {
   use super::*;

   fn open() -> Option<Popup> {
      Some(Popup {
         plugin:   "autocorrect".to_owned(),
         channel:  7,
         title:    None,
         items:    vec!["the".to_owned(), "then".to_owned(), "they".to_owned()],
         selected: 0,
      })
   }

   #[test]
   fn arrows_wrap_and_tab_picks() {
      let mut slot = open();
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
      let mut slot = open();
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
}
