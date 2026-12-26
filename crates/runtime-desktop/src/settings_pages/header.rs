//! Plugin buttons beside the close button of the settings
//! (`add-header-button`), drawn over the settings where the element rules'
//! paint hook last saw that button's icon.

use std::{
   ffi::c_void,
   sync::{
      Mutex,
      MutexGuard,
      PoisonError,
      atomic::{
         AtomicBool,
         AtomicU64,
         Ordering,
      },
   },
};

use phoenix_runtime::{
   Surface,
   SurfaceError,
};
use phoenix_sigs::locate::settings::{
   HEADER_CLOSE,
   HEADER_IDS,
};
use serde::Deserialize;

use super::{
   ALIGN_CENTER,
   MAX_ICON,
   MAX_ID,
   checked,
};
use crate::{
   gpui::{
      self,
      RawDiv,
      RcFnVtbl,
      gpui_px,
   },
   modal,
   popout,
   surfaces,
};

pub const PRESSED: &str = "header-button-pressed";

const MAX_LABEL: usize = 64;
/// The most buttons beside the cross, over all plugins.
const MAX_BUTTONS: usize = 6;
/// A button's box, as wide as the one the cross lights up in, and the room
/// between two.
const BOX: f32 = 32.0;
const GAP: f32 = 4.0;
const POSITION_ABSOLUTE: u8 = 1;
const JUSTIFY_CENTER: u8 = 4;

#[derive(Deserialize)]
pub(super) struct AddButton {
   id:     String,
   label:  String,
   icon:   String,
   /// Drawn in the brand color, as a button that is pressed in.
   #[serde(default)]
   active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Button {
   plugin: String,
   id:     String,
   label:  String,
   icon:   String,
   active: bool,
   /// Its press slot, never 0.
   slot:   u64,
}

static BUTTONS: Mutex<Vec<Button>> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(1);
/// Discord's settings header was found, so its cross goes by the ids known.
static FOUND: AtomicBool = AtomicBool::new(false);
/// Whether there is a button, for the paint hook.
static WANTED: AtomicBool = AtomicBool::new(false);
/// Where the cross was painted last, x, y, width and height.
static CROSS: Mutex<Option<[f32; 4]>> = Mutex::new(None);

pub fn install(ix: &crate::located::LazyIndex<'_>) {
   match crate::located::get("settings::settings_header", || {
      phoenix_sigs::locate::settings::settings_header(ix)
   }) {
      Ok(_) => FOUND.store(true, Ordering::Release),
      Err(err) => log::warn!("settings pages: {err}, no plugin buttons in the settings header"),
   }
}

fn buttons() -> MutexGuard<'static, Vec<Button>> {
   BUTTONS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn cross() -> MutexGuard<'static, Option<[f32; 4]>> {
   CROSS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether the settings header takes buttons on this build.
pub fn ready() -> bool {
   FOUND.load(Ordering::Acquire) && modal::sees_layers() && crate::elements::supported()
}

/// Whether the paint hook has to look for the cross.
pub fn wanted() -> bool {
   WANTED.load(Ordering::Acquire)
}

pub(super) fn add(plugin: &str, new: &AddButton) -> Result<(), SurfaceError> {
   if !ready() {
      return Err(surfaces::unhooked(Surface::SettingsPages, "add-header-button"));
   }
   let button = Button {
      plugin: plugin.to_owned(),
      id:     checked(&new.id, MAX_ID)?.to_owned(),
      label:  checked(&new.label, MAX_LABEL)?.to_owned(),
      icon:   checked(&new.icon, MAX_ICON)?.to_owned(),
      active: new.active,
      slot:   NEXT.fetch_add(1, Ordering::Relaxed),
   };
   if crate::context_menu::mana_name(&button.icon).is_none() {
      log::warn!("settings pages: this build has no icon {}", button.icon);
      return Err(SurfaceError::Invalid);
   }
   put(&mut buttons(), button)?;
   changed();
   Ok(())
}

/// Replaces the plugin's button of the same id in place, or adds it at the
/// end while there is room.
fn put(buttons: &mut Vec<Button>, button: Button) -> Result<(), SurfaceError> {
   if let Some(old) = buttons
      .iter_mut()
      .find(|old| old.plugin == button.plugin && old.id == button.id)
   {
      *old = Button { slot: old.slot, ..button };
      return Ok(());
   }
   if buttons.len() >= MAX_BUTTONS {
      return Err(SurfaceError::Failed);
   }
   buttons.push(button);
   Ok(())
}

pub(super) fn remove(plugin: &str, id: &str) {
   retain(|button| button.plugin != plugin || button.id != id);
}

/// Takes away the buttons of the plugins `gone` names.
pub fn remove_of(gone: impl Fn(&str) -> bool) {
   retain(|button| !gone(&button.plugin));
}

fn retain(keep: impl Fn(&Button) -> bool) {
   let gone = {
      let mut buttons = buttons();
      let before = buttons.len();
      buttons.retain(keep);
      buttons.len() != before
   };
   if gone {
      changed();
   }
}

/// Brings [`WANTED`] up to date, `true` when it changed. Plugins add and
/// remove buttons on their own threads, so it is written under their lock.
fn publish() -> bool {
   let buttons = buttons();
   let wanted = !buttons.is_empty();
   let changed = WANTED.swap(wanted, Ordering::AcqRel) != wanted;
   drop(buttons);
   changed
}

fn changed() {
   if publish() {
      // Nothing follows the cross while there is no button, so it has to be
      // seen again for the next one.
      *cross() = None;
      // Has the paint hook put in or taken out.
      crate::mana_theme::repaint();
   }
   modal::refresh_overlays();
}

/// Whether the ids an icon is painted under are those of the settings' cross.
fn is_cross<'a>(mut ids: impl Iterator<Item = &'a [u8]>) -> bool {
   let [header, close] = HEADER_IDS;
   ids.any(|id| id == header) && ids.any(|id| id == close || id == HEADER_CLOSE)
}

/// Notes the `bounds` an icon is painted in under `ids`, and whether that
/// moved the cross, whose buttons are to be drawn anew then.
pub fn icon_painted<'a>(ids: impl Iterator<Item = &'a [u8]>, bounds: [f32; 4]) -> bool {
   if !is_cross(ids) {
      return false;
   }
   let mut cross = cross();
   let moved = cross.is_none_or(|old| {
      old.iter()
         .zip(bounds)
         .any(|(old, new)| (old - new).abs() >= 0.5)
   });
   *cross = Some(bounds);
   moved
}

/// Called when the layer the settings open in drew, `open` when it drew
/// anything. Once it closed, the next settings say anew where their cross is.
pub fn layer_drew(open: bool) {
   /// How long settings are up before their cross should have been painted.
   const WAIT_MS: u64 = 3000;
   /// When the layer opened, 0 while it is closed.
   static OPENED: AtomicU64 = AtomicU64::new(0);
   static TOLD: AtomicBool = AtomicBool::new(false);

   if !wanted() {
      OPENED.store(0, Ordering::Relaxed);
      return;
   }
   if !open {
      OPENED.store(0, Ordering::Relaxed);
      *cross() = None;
      return;
   }
   let now = gpui::now_ms().max(1);
   let opened = OPENED
      .compare_exchange(0, now, Ordering::Relaxed, Ordering::Relaxed)
      .unwrap_or_else(|opened| opened);
   if opened != 0
      && now.saturating_sub(opened) > WAIT_MS
      && cross().is_none()
      && !TOLD.swap(true, Ordering::Relaxed)
   {
      log::warn!(
         "settings pages: a page over the app has no close button under the known ids, so plugin \
          buttons don't show on it"
      );
   }
}

/// The left and top of button `at`, counted from the cross painted in `cross`
/// to the left.
fn place(cross: [f32; 4], at: usize) -> [f32; 2] {
   #[expect(clippy::cast_precision_loss, reason = "a handful of buttons")]
   let away = (at + 1) as f32 * (BOX + GAP);
   [
      cross[0] + (cross[2] - BOX) / 2.0 - away,
      cross[1] + (cross[3] - BOX) / 2.0,
   ]
}

/// The buttons, laid beside the cross. `None` before it was painted or with
/// none to draw.
pub fn build() -> Vec<RawDiv> {
   if !wanted() {
      return Vec::new();
   }
   let Some(cross) = *cross() else {
      return Vec::new();
   };
   let shown = buttons().clone();
   shown
      .iter()
      .enumerate()
      .filter_map(|(at, button)| drawn(button, cross, place(cross, at)))
      .collect()
}

fn drawn(button: &Button, cross: [f32; 4], [left, top]: [f32; 2]) -> Option<RawDiv> {
   let name = crate::context_menu::mana_name(&button.icon)?;
   let element = gpui::intern_str(&format!("sunbird-settings-header-{}", button.slot));
   let colors = popout::Colors::now();
   let color = if button.active {
      popout::token("text-brand", colors.strong)
   } else {
      colors.icon
   };
   let mut cell = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut cell, |s| {
      s.lengths(&s.at.size, gpui_px(BOX));
      s.lengths(&s.at.corner_radii, gpui_px(8.0));
      s.set(s.at.align_items, ALIGN_CENTER);
      s.set(s.at.justify_content, JUSTIFY_CENTER);
   });
   gpui::hover_background(&mut cell, element, colors.hover);
   let path = gpui::intern_str(&format!("icons/{name}.svg"));
   let mut icon = gpui::svg_any(path, gpui_px(cross[2]), color)?;
   gpui::push_any(&mut cell, &mut icon);
   gpui::pointing(&mut cell);
   modal::listen_mouse_down(
      &mut cell,
      std::ptr::without_provenance_mut(usize::try_from(button.slot).ok()?),
      &PRESS_VTBL,
   )
   .then_some(())?;
   let mut tipped = popout::with_tip(cell, element, Some(&button.label))?;
   let mut holder = gpui::raw_div()?;
   gpui::style_div(&mut holder, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.length(s.at.inset[0], gpui_px(top));
      s.length(s.at.inset[3], gpui_px(left));
   });
   gpui::push_any(&mut holder, &mut tipped).then_some(holder)
}

/// A press on a button. It is zero-sized, so the button's slot rides in its
/// data pointer, which GPUI never reads or frees.
static PRESS_VTBL: RcFnVtbl = RcFnVtbl::zst(pressed as *const c_void);

/// Rust ABI like the `Fn::call` slot it fills, see `modal::scrim_press`.
unsafe fn pressed(
   data: *const u8,
   _event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase != modal::PHASE_BUBBLE || !modal::hovered(hitbox, window) {
         return;
      }
      // SAFETY: GPUI hands mouse listeners the live `&mut App`.
      unsafe { modal::stop_propagation(app) };
      let slot = data as u64;
      let Some(button) = buttons().iter().find(|button| button.slot == slot).cloned() else {
         return;
      };
      let payload = serde_json::json!({ "id": button.id }).to_string();
      surfaces::tell(Surface::SettingsPages, PRESSED, &button.plugin, payload);
   });
}

#[cfg(test)]
mod tests {
   use super::*;

   fn button(plugin: &str, id: &str, label: &str) -> Button {
      Button {
         plugin: plugin.to_owned(),
         id:     id.to_owned(),
         label:  label.to_owned(),
         icon:   "Eye".to_owned(),
         active: false,
         slot:   NEXT.fetch_add(1, Ordering::Relaxed),
      }
   }

   #[test]
   fn the_cross_goes_by_the_ids_around_it() {
      let is = |ids: &[&'static [u8]]| is_cross(ids.iter().copied());
      assert!(is(&[b"layer-trap-user-settings", b"us-content-header", b"close"]));
      assert!(is(&[b"us-content-header", b"close", b"user-settings-close"]));
      assert!(!is(&[b"us-content-header", b"crumbs"]));
      assert!(!is(&[b"close", b"us-content-header"]));
      assert!(!is(&[b"mana-modal-content", b"close"]));
   }

   #[test]
   fn a_button_is_replaced_in_place_and_keeps_its_slot() {
      let mut held = Vec::new();
      put(&mut held, button("a", "eye", "one")).unwrap();
      put(&mut held, button("b", "eye", "two")).unwrap();
      let slot = held[0].slot;
      put(&mut held, button("a", "eye", "three")).unwrap();
      assert_eq!(held.len(), 2);
      assert_eq!((held[0].label.as_str(), held[0].slot), ("three", slot));
      for at in held.len()..MAX_BUTTONS {
         put(&mut held, button("c", &at.to_string(), "more")).unwrap();
      }
      assert_eq!(put(&mut held, button("d", "eye", "full")), Err(SurfaceError::Failed));
   }

   #[test]
   fn buttons_added_and_removed_at_once_leave_the_flag_right() {
      for _ in 0..500 {
         let start = std::sync::Barrier::new(2);
         std::thread::scope(|scope| {
            scope.spawn(|| {
               start.wait();
               put(&mut buttons(), button("a", "eye", "one")).unwrap();
               publish();
            });
            scope.spawn(|| {
               start.wait();
               buttons().retain(|button| button.plugin != "b");
               publish();
            });
         });
         assert!(wanted());
         buttons().clear();
         put(&mut buttons(), button("b", "eye", "two")).unwrap();
         publish();
      }
      buttons().clear();
      publish();
      assert!(!wanted());
   }

   #[test]
   fn buttons_go_to_the_left_of_the_cross_on_its_middle() {
      // The cross lights up in 892..924, so the first button is 856..888.
      assert_eq!(place([898.0, 50.0, 20.0, 20.0], 0), [856.0, 44.0]);
      assert_eq!(place([898.0, 50.0, 20.0, 20.0], 1), [820.0, 44.0]);
   }
}
