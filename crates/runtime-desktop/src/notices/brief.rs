//! Toasts with a duration of their own, which Discord's take none of: a small
//! box at the bottom middle of the window, one for each plugin, whose next one
//! takes its place.

use std::{
   sync::{
      Mutex,
      MutexGuard,
      PoisonError,
   },
   time::{
      Duration,
      Instant,
   },
};

use super::{
   POSITION_ABSOLUTE,
   style_toast,
   text,
};
use crate::{
   gpui::{
      self,
      RawDiv,
      gpui_px,
   },
   toasts::Kind,
};

/// What a plugin may ask for, in milliseconds.
const SHORTEST: u64 = 100;
const LONGEST: u64 = 60_000;
const BOTTOM: f32 = 72.0;
const FONT: f32 = 14.0;
const CENTER: u8 = 4;

struct Brief {
   plugin: String,
   text:   String,
   kind:   Kind,
   until:  Instant,
}

static SHOWN: Mutex<Vec<Brief>> = Mutex::new(Vec::new());

fn shown() -> MutexGuard<'static, Vec<Brief>> {
   SHOWN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Shows `text` for `ms`, false where banners can't be drawn.
pub fn show(plugin: &str, text: &str, kind: Kind, ms: u64) -> bool {
   if !super::ready() {
      return false;
   }
   let lasts = Duration::from_millis(ms.clamp(SHORTEST, LONGEST));
   {
      let mut shown = shown();
      shown.retain(|brief| brief.plugin != plugin);
      shown.push(Brief {
         plugin: plugin.to_owned(),
         text: text.to_owned(),
         kind,
         until: Instant::now() + lasts,
      });
   }
   crate::modal::refresh_overlays();
   std::thread::spawn(move || {
      std::thread::sleep(lasts);
      if drop_ended(&mut shown(), Instant::now()) {
         crate::modal::refresh_overlays();
      }
   });
   true
}

/// Drops what ran out by `now`, and whether anything did.
fn drop_ended(shown: &mut Vec<Brief>, now: Instant) -> bool {
   let before = shown.len();
   shown.retain(|brief| brief.until > now);
   shown.len() != before
}

/// Drops the one `plugin` shows.
pub fn remove_plugin(plugin: &str) {
   let mut shown = shown();
   let before = shown.len();
   shown.retain(|brief| brief.plugin != plugin);
   if shown.len() != before {
      drop(shown);
      crate::modal::refresh_overlays();
   }
}

/// The boxes at the bottom of the window, which take no press.
pub fn build() -> Option<RawDiv> {
   let shown = shown();
   if shown.is_empty() {
      return None;
   }
   let palette = crate::mana_theme::sunbird_palette();
   let color = crate::mana_theme::color_to_argb(palette.text);
   let mut column = gpui::v_stack(8.0)?;
   gpui::style_div(&mut column, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.lengths(&[s.at.inset[1], s.at.inset[3]], gpui_px(0.0));
      s.length(s.at.inset[2], gpui_px(BOTTOM));
      s.set(s.at.align_items, CENTER);
   });
   for brief in shown.iter() {
      let mut card = gpui::h_row(0.0, false)?;
      gpui::style_div(&mut card, |s| {
         style_toast(s, &palette);
         s.lengths(&[s.at.padding[0], s.at.padding[2]], gpui_px(8.0));
         s.lengths(&[s.at.padding[1], s.at.padding[3]], gpui_px(12.0));
         if let Some(border) = brief.kind.token().and_then(crate::mana_theme::read_token) {
            s.hsla(s.at.border_color, crate::mana_theme::color_to_hsla(border, None));
         }
      });
      card = gpui::push_div(card, text(&brief.text, color, FONT)?);
      column = gpui::push_div(column, card);
   }
   drop(shown);
   Some(column)
}

#[test]
fn a_box_goes_when_its_time_is_up() {
   let now = Instant::now();
   let brief = |plugin: &str, ms: u64| {
      Brief {
         plugin: plugin.to_owned(),
         text:   String::new(),
         kind:   Kind::Message,
         until:  now + Duration::from_millis(ms),
      }
   };
   let mut shown = vec![brief("a", 300), brief("b", 600)];
   assert!(!drop_ended(&mut shown, now));
   assert!(drop_ended(&mut shown, now + Duration::from_millis(300)));
   assert_eq!(shown.len(), 1);
   assert_eq!(shown[0].plugin, "b");
}
