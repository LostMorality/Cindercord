//! The Role Details window, opened by the `profile` surface's `details`
//! operation: a server's, channel's or member's roles down the left, and every
//! permission of the picked one ticked or crossed beside them.

use std::{
   collections::HashSet,
   ffi::c_void,
   sync::{
      Arc,
      Mutex,
      PoisonError,
      atomic::{
         AtomicUsize,
         Ordering,
      },
   },
};

use phoenix_runtime::{
   DialogSize,
   SurfaceError,
};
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
   modal::{
      ModalSection,
      PageModalSpec,
   },
   popout::{
      Colors,
      dot,
      text,
      token,
      with_tip,
   },
};

const MAX_LINES: usize = 64;
const MAX_ITEMS: usize = 500;
const HEIGHT: f32 = 760.0;
/// How much of the window's height the lists may take.
const WINDOW_SHARE: f32 = 0.8;
const LIST: f32 = 200.0;
const GAP: f32 = 8.0;
/// `AlignItems::FlexStart` and `AlignItems::Center`.
const FLEX_START: u8 = 2;
const CENTER: u8 = 4;

const ALLOWED: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M8.99991 16.17L4.82991 12L3.40991 13.41L8.99991 19L20.9999 7.00003L19.5899 5.59003L8.99991 16.17Z"/></svg>"#;
const DENIED: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M18.4 4L12 10.4L5.6 4L4 5.6L10.4 12L4 18.4L5.6 20L12 13.6L18.4 20L20 18.4L13.6 12L20 5.6L18.4 4Z"/></svg>"#;
const INFO: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill-rule="evenodd" clip-rule="evenodd" d="M23 12a11 11 0 1 1-22 0 11 11 0 0 1 22 0Zm-9.5-4.75a1.25 1.25 0 1 1-2.5 0 1.25 1.25 0 0 1 2.5 0Zm-.77 3.96a1 1 0 1 0-1.96-.42l-1.04 4.86a2.77 2.77 0 0 0 4.31 2.83l.24-.17a1 1 0 1 0-1.16-1.62l-.24.17a.77.77 0 0 1-1.2-.79l1.05-4.86Z"/></svg>"#;
const CROWN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path fill-rule="evenodd" clip-rule="evenodd" d="M13.6572 5.42868C13.8879 5.29002 14.1806 5.30402 14.3973 5.46468C14.6133 5.62602 14.7119 5.90068 14.6473 6.16202L13.3139 11.4954C13.2393 11.7927 12.9726 12.0007 12.6666 12.0007H3.33325C3.02725 12.0007 2.76058 11.792 2.68592 11.4954L1.35258 6.16202C1.28792 5.90068 1.38658 5.62602 1.60258 5.46468C1.81992 5.30468 2.11192 5.29068 2.34325 5.42868L5.13192 7.10202L7.44592 3.63068C7.46173 3.60697 7.48377 3.5913 7.50588 3.57559C7.5192 3.56612 7.53255 3.55663 7.54458 3.54535L6.90258 2.90268C6.77325 2.77335 6.77325 2.56068 6.90258 2.43135L7.76458 1.56935C7.89392 1.44002 8.10658 1.44002 8.23592 1.56935L9.09792 2.43135C9.22725 2.56068 9.22725 2.77335 9.09792 2.90268L8.45592 3.54535C8.46794 3.55686 8.48154 3.56651 8.49516 3.57618C8.51703 3.5917 8.53897 3.60727 8.55458 3.63068L10.8686 7.10202L13.6572 5.42868ZM2.66667 12.6673H13.3333V14.0007H2.66667V12.6673Z"/></svg>"#;

/// Which of the items is picked.
static SELECTED: AtomicUsize = AtomicUsize::new(0);
/// What the open window shows, for a right click on one of its items.
static SHOWN: Mutex<Option<Arc<Details>>> = Mutex::new(None);

static ITEM_VTBL: RcFnVtbl = RcFnVtbl::zst(item_press as *const c_void);

#[derive(Deserialize)]
pub struct Details {
   title: String,
   /// Drawn in place of the lists when there are no items.
   empty: String,
   lines: Vec<Line>,
   items: Vec<Item>,
}

/// A permission, drawn for an item that allows or denies it.
#[derive(Deserialize)]
struct Line {
   label: String,
   tip:   String,
}

#[derive(Deserialize)]
struct Item {
   label: String,
   kind:  Kind,
   #[serde(default)]
   id:    String,
   /// A role's 0xRRGGBB.
   #[serde(default)]
   color: Option<u32>,
   /// A role's icon or a member's avatar.
   #[serde(default)]
   image: Option<String>,
   /// Places in `lines`.
   #[serde(default)]
   on:    HashSet<usize>,
   #[serde(default)]
   off:   HashSet<usize>,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Kind {
   Role,
   User,
   Owner,
}

/// Runs the `details` operation.
pub fn call(args: &str) -> Result<String, SurfaceError> {
   let details = Arc::new(parse(args)?);
   SELECTED.store(0, Ordering::Release);
   *SHOWN.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&details));
   crate::modal::open_page(PageModalSpec {
      title:    details.title.clone(),
      sections: vec![
         ModalSection::Dialog {
            subtitle: None,
            size:     DialogSize::Large,
         },
         ModalSection::RoleDetails(details),
         // Only the X closes it.
         ModalSection::Footer(Vec::new()),
      ],
      frames:   Vec::new(),
   });
   Ok("null".to_owned())
}

fn parse(args: &str) -> Result<Details, SurfaceError> {
   let mut details = serde_json::from_str::<Details>(args).map_err(|_| SurfaceError::Invalid)?;
   if details.title.is_empty() {
      return Err(SurfaceError::Invalid);
   }
   details.lines.truncate(MAX_LINES);
   details.items.truncate(MAX_ITEMS);
   Ok(details)
}

pub fn draw(details: &Details) -> Option<RawDiv> {
   let colors = Colors::now();
   let window = crate::floating_panels::window_size();
   let height = window.map_or_else(
      || at_zoom(HEIGHT),
      |(_, height)| at_zoom(HEIGHT).min(height * WINDOW_SHARE),
   );
   let picked = SELECTED.load(Ordering::Acquire);
   let Some(item) = details.items.get(picked).or_else(|| details.items.first()) else {
      return crate::popout::centred(&details.empty, 18.0, 24.0, colors.text);
   };
   let line = token("background-mod-normal", colors.border);

   let mut list = gpui::v_stack(2.0)?;
   gpui::style_div(&mut list, |s| {
      s.length(s.at.size[0], zoomed(LIST));
      s.length(s.at.size[1], gpui::gpui_px(height));
      s.length(s.at.padding[1], zoomed(GAP));
      s.float(s.at.flex_shrink, 0.0);
   });
   for (index, item) in details.items.iter().enumerate() {
      if let Some(row) = item_row(index, item, index == picked, &colors) {
         list = gpui::push_div(list, row);
      }
   }

   let mut divider = gpui::raw_div()?;
   gpui::style_div(&mut divider, |s| {
      s.length(s.at.size[0], zoomed(2.0));
      s.length(s.at.size[1], gpui::gpui_px(height));
      s.float(s.at.flex_shrink, 0.0);
      s.solid_background(line);
   });

   let mut lines = gpui::v_stack(0.0)?;
   gpui::style_div(&mut lines, |s| {
      s.length(s.at.size[0], gpui::W_FULL);
      s.length(s.at.min_size[0], gpui::gpui_px(0.0));
      s.length(s.at.size[1], gpui::gpui_px(height));
      s.length(s.at.padding[1], zoomed(GAP));
   });
   let shown = |index: &usize| item.on.contains(index) || item.off.contains(index);
   let final_row = (0..details.lines.len()).rfind(shown);
   for (index, permission) in details.lines.iter().enumerate() {
      if !shown(&index) {
         continue;
      }
      let rule = (Some(index) != final_row).then_some(line);
      let allowed = item.on.contains(&index);
      if let Some(row) = permission_row(index, permission, allowed, rule, &colors) {
         lines = gpui::push_div(lines, row);
      }
   }

   let mut body = gpui::h_row(GAP, false)?;
   gpui::style_div(&mut body, |s| {
      s.length(s.at.size[0], gpui::W_FULL);
      s.length(s.at.size[1], gpui::gpui_px(height));
      s.set(s.at.align_items, FLEX_START);
   });
   body = gpui::push_div(
      body,
      crate::modal::scrollable(list, "sunbird-role-details-items", height),
   );
   body = gpui::push_div(body, divider);
   Some(gpui::push_div(
      body,
      // By the picked item, so another one starts at its top.
      crate::modal::scrollable(lines, &format!("sunbird-role-details-{picked}"), height),
   ))
}

/// A role, a member or the owner down the left.
fn item_row(index: usize, item: &Item, active: bool, colors: &Colors) -> Option<RawDiv> {
   let mut row = gpui::h_row(8.0, false)?;
   gpui::style_div(&mut row, |s| {
      s.length(s.at.size[0], gpui::W_FULL);
      s.lengths(&s.at.padding, zoomed(8.0));
      s.lengths(&s.at.corner_radii, zoomed(5.0));
      s.float(s.at.flex_shrink, 0.0);
      if active {
         s.solid_background(colors.dot);
      }
   });
   gpui::pointing(&mut row);
   #[cfg(all(windows, x86_desktop))]
   if !active {
      gpui::hover_background(
         &mut row,
         &format!("sunbird-role-details-item-{index}"),
         colors.subtle,
      );
   }
   crate::modal::listen_mouse_down(
      &mut row,
      std::ptr::without_provenance_mut::<u8>(index + 1),
      &ITEM_VTBL,
   );
   if item.kind != Kind::User {
      let color = token("primary-300", colors.muted);
      row = gpui::push_div(row, dot(item.color, 12.0, color)?);
   }
   let radius = if item.kind == Kind::User { 10.0 } else { 0.0 };
   if let Some(mut image) = item
      .image
      .as_deref()
      .and_then(|image| gpui::image_sized(image, zoomed(20.0), zoomed(20.0), zoomed(radius)))
   {
      gpui::push_any(&mut row, &mut image);
   }
   if item.kind != Kind::Owner {
      return Some(gpui::push_div(
         row,
         text(&item.label, 16.0, 400.0, colors.text, true)?,
      ));
   }
   let mut owner = gpui::h_row(3.2, false)?;
   owner = gpui::push_div(owner, text(&item.label, 16.0, 400.0, colors.text, false)?);
   if let Some(mut crown) = icon(CROWN, 18.0, colors.text) {
      gpui::push_any(&mut owner, &mut crown);
   }
   Some(gpui::push_div(row, owner))
}

/// A permission with its tick or cross, what it does on its far end's icon.
fn permission_row(
   index: usize,
   line: &Line,
   allowed: bool,
   rule: Option<[f32; 4]>,
   colors: &Colors,
) -> Option<RawDiv> {
   let mut row = gpui::h_row(5.0, false)?;
   gpui::style_div(&mut row, |s| {
      s.length(s.at.size[0], gpui::W_FULL);
      s.lengths(&s.at.padding, zoomed(10.0));
      s.length(s.at.padding[1], zoomed(2.0));
      s.float(s.at.flex_shrink, 0.0);
      if let Some(rule) = rule {
         s.length(s.at.border_widths[2], zoomed(2.0));
         s.hsla(s.at.border_color, rule);
      }
   });
   let mut mark = gpui::raw_div()?;
   gpui::style_div(&mut mark, |s| {
      s.lengths(&s.at.size, zoomed(26.0));
      s.lengths(&s.at.border_widths, gpui::gpui_px(1.0));
      s.hsla(s.at.border_color, colors.dot);
      s.float(s.at.flex_shrink, 0.0);
   });
   let (svg, name, rgb) = if allowed {
      (ALLOWED, "status-positive", 0xFF23_A55A)
   } else {
      (DENIED, "status-danger", 0xFFF2_3F43)
   };
   let color = token(name, gpui::argb_to_hsla(rgb));
   gpui::push_any(&mut mark, &mut icon(svg, 24.0, color)?);
   row = gpui::push_div(row, mark);
   row = gpui::push_div(row, text(&line.label, 16.0, 400.0, colors.text, true)?);
   let muted = token("interactive-muted", colors.muted);
   let mut info = gpui::raw_div()?;
   gpui::style_div(&mut info, |s| {
      s.lengths(&s.at.size, zoomed(24.0));
      s.set(s.at.align_items, CENTER);
      s.float(s.at.flex_shrink, 0.0);
   });
   gpui::pointing(&mut info);
   gpui::push_any(&mut info, &mut icon(INFO, 24.0, muted)?);
   let mut info = with_tip(
      info,
      &format!("sunbird-role-details-info-{index}"),
      Some(&line.tip),
   )?;
   gpui::push_any(&mut row, &mut info).then_some(row)
}

fn icon(svg: &str, px: f32, color: [f32; 4]) -> Option<RawAnyElement> {
   let path = crate::icons::path(&crate::profile::icon_spec(svg))?;
   gpui::svg_any(path, zoomed(px), color)
}

/// Picks the pressed item, or opens its menu on a right click. `data` is its
/// place plus one.
///
/// # Safety
/// Called by GPUI with the Rust ABI of a mouse-down listener.
unsafe fn item_press(
   data: *const u8,
   event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase != crate::modal::PHASE_BUBBLE || !crate::modal::hovered(hitbox, window) {
         return;
      }
      let index = data.addr().saturating_sub(1);
      if crate::double_click::primary_press(event.cast()) {
         SELECTED.store(index, Ordering::Release);
         crate::modal::refresh_overlays();
      } else if crate::double_click::secondary_press(event.cast()) {
         let shown = SHOWN.lock().unwrap_or_else(PoisonError::into_inner).clone();
         let item = shown.as_ref().and_then(|shown| shown.items.get(index));
         let label = match item.map(|item| item.kind) {
            Some(Kind::Role) => "Copy Role ID",
            Some(Kind::User) => "Copy User ID",
            _ => return,
         };
         if let Some(item) = item
            && let Some(at) = crate::double_click::press_position(event.cast())
         {
            crate::popout::open_menu(at, label, &item.id);
         }
      } else {
         return;
      }
      // SAFETY: GPUI hands mouse listeners the live `&mut App`.
      unsafe { crate::modal::stop_propagation(app) };
   });
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn parses_items_of_each_kind() {
      let details = parse(
         r#"{"title":"Pops Permissions","empty":"None","lines":[{"label":"Connect","tip":"Join"}],
         "items":[{"label":"Mods","kind":"role","id":"5","color":255,"on":[0]},
         {"label":"pops","kind":"user","id":"6","image":"https://x/a.png","off":[0]},
         {"label":"@owner","kind":"owner"}]}"#,
      )
      .unwrap_or_else(|_| panic!("valid"));
      assert_eq!(details.items.len(), 3);
      assert!(details.items[0].on.contains(&0));
      assert!(details.items[1].off.contains(&0));
      assert!(details.items[2].kind == Kind::Owner);
   }

   #[test]
   fn refuses_what_is_not_a_window() {
      assert!(parse("{}").is_err());
      assert!(parse(r#"{"title":"","empty":"","lines":[],"items":[]}"#).is_err());
   }
}
