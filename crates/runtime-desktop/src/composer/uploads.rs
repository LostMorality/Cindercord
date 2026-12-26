//! Plugins' buttons on the cards of files waiting to be sent.
//!
//! Discord's row of buttons takes the upload's id, so the detour of its
//! builder notes which card is drawn, and the detour of the call that adds the
//! first button adds plugins' before it. A card whose file can't be edited
//! gets neither Discord's spoiler button nor these, as the originals have it.

use std::{
   cell::Cell,
   ffi::c_void,
   mem::offset_of,
   ptr,
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_hook::image::Image;
use phoenix_sigs::locate::upload_tile::{
   BUTTON,
   ROW_MOST,
   UploadTile,
   upload_tile,
};
use serde_json::Value;

use crate::{
   context_menu,
   gpui::{
      self,
      RcFnVtbl,
      Scratch,
      SharedString,
   },
   located::{
      self,
      LazyIndex,
   },
   surfaces,
};

/// `bar(out, upload, spoiler, editable, clip, ..)`, unused words forwarded.
type BarFn =
   unsafe extern "C" fn(*mut u8, u64, usize, usize, usize, usize, usize, usize) -> *mut u8;
/// `add(out, row, &mut button) -> out`.
type AddFn = unsafe extern "C" fn(*mut u8, *mut u8, *mut u8) -> *mut u8;

/// GPUI's `ElementId::NamedInteger`.
const NAMED_INTEGER: u8 = 5;
/// The kinds of card there are detours for.
const KINDS: usize = 4;
/// The most buttons one plugin puts on a card.
const MOST: usize = 4;
const MAX_LABEL: usize = 200;
/// The most files a button sets apart, the oldest dropped first.
const MAX_APART: usize = 256;
/// The most cards kept in order.
const MAX_CARDS: usize = 64;
/// The most presses a button drawn earlier can still send.
const MAX_PRESSES: usize = 512;
/// How long after a card is drawn the rest of its row is.
const FRAME: Duration = Duration::from_millis(8);

/// A button as Discord's row takes it.
#[repr(C)]
struct RawButton {
   kind:   u8,
   upload: u64,
   name:   SharedString,
   label:  SharedString,
   click:  [usize; 2],
   icon:   u16,
   flags:  [u8; 6],
}

const _: () = assert!(size_of::<RawButton>() == BUTTON && offset_of!(RawButton, icon) == 0x50);

#[derive(Clone, Debug, PartialEq, Eq)]
struct Button {
   plugin: String,
   id:     String,
   /// Its place among all plugins' buttons, which names it to GPUI.
   slot:   usize,
   look:   Look,
   /// Only on clips.
   clips:  bool,
   /// Files that show another look.
   apart:  Vec<(u64, Look)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Look {
   label: String,
   icon:  Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Press {
   plugin: String,
   id:     String,
   upload: u64,
   clip:   bool,
}

/// The cards of the frame before and of the one last drawn.
struct Cards {
   before: Vec<(u64, bool)>,
   now:    Vec<(u64, bool)>,
   drawn:  Option<Instant>,
}

/// The builders' trampolines, one a kind of card.
static BARS: [OnceLock<BarFn>; KINDS] = [const { OnceLock::new() }; KINDS];
static ADD: OnceLock<(AddFn, usize)> = OnceLock::new();
static BUTTONS: Mutex<Vec<Button>> = Mutex::new(Vec::new());
static CARDS: Mutex<Cards> = Mutex::new(Cards {
   before: Vec::new(),
   now:    Vec::new(),
   drawn:  None,
});
static PRESSES: Mutex<(u64, Vec<(u64, Press)>)> = Mutex::new((0, Vec::new()));

thread_local! {
   /// The card being drawn: its upload and whether that is a clip.
   static CARD: Cell<Option<(u64, bool)>> = const { Cell::new(None) };
}

static CLICK_VTBL: RcFnVtbl = RcFnVtbl {
   drop_in_place: ptr::null(),
   size:          size_of::<u64>(),
   align:         align_of::<u64>(),
   call_once:     on_click as *const c_void,
   call_mut:      on_click as *const c_void,
   call:          on_click as *const c_void,
   extra:         ptr::null(),
};

fn lock<T>(of: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
   of.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn install(image: &Image<'static>, ix: &LazyIndex<'_>) {
   if let Err(err) = located::get("upload_tile::upload_tile", || upload_tile(ix))
      .and_then(|found| hook(image, &found))
   {
      log::warn!("upload buttons: {err}, plugins get none on the cards of waiting files");
   }
}

fn hook(image: &Image<'static>, found: &UploadTile) -> Result<(), String> {
   let detours = [
      bar_detour::<0> as *const () as usize,
      bar_detour::<1> as *const () as usize,
      bar_detour::<2> as *const () as usize,
      bar_detour::<3> as *const () as usize,
   ];
   if found.bars.len() > detours.len() {
      return Err("more kinds of card than expected".to_owned());
   }
   for ((bar, detour), original) in found.bars.iter().zip(detours).zip(&BARS) {
      // SAFETY: runs before Discord's threads, and the locator checked the
      // builder takes no more words than the detour forwards.
      let Some(bar) =
         (unsafe { crate::hook_sret::<BarFn>(image, bar.func, detour, "upload buttons") })
      else {
         return Err("a row of buttons could not be hooked".to_owned());
      };
      let _ = original.set(bar);
   }
   for bar in &found.bars {
      // SAFETY: the site is the builder's call of `add` with its arguments.
      let add = unsafe {
         crate::hook_call::<AddFn>(
            image,
            bar.first,
            add_detour as *const () as usize,
            "upload buttons",
         )
      };
      let add = add.ok_or("a row's first button could not be hooked")?;
      let _ = ADD.set((add, found.row));
   }
   Ok(())
}

pub fn hooked() -> bool {
   ADD.get().is_some()
}

/// Sets `plugin`'s button as `set-upload-button` describes it. `None` for
/// arguments that make no button, and without a listener, as the button goes
/// with the last one.
pub fn set(plugin: &str, args: &Value) -> Option<()> {
   let id = args
      .get("id")?
      .as_str()
      .filter(|id| !id.is_empty() && id.len() <= 64)?;
   let button = match args.get("label") {
      Some(Value::Null) => None,
      _ => Some(parse(plugin, id, args)?),
   };
   if button.is_some()
      && !surfaces::of(phoenix_runtime::Surface::Composer, "upload-button")
         .iter()
         .any(|held| held.plugin == plugin)
   {
      return None;
   }
   let mut buttons = lock(&BUTTONS);
   let at = buttons
      .iter()
      .position(|held| held.plugin == plugin && held.id == id);
   match (at, button) {
      (Some(at), Some(mut button)) => {
         button.slot = buttons[at].slot;
         if buttons[at] == button {
            return Some(());
         }
         buttons[at] = button;
      },
      (Some(at), None) => {
         buttons.remove(at);
      },
      (None, Some(mut button)) => {
         if buttons.iter().filter(|held| held.plugin == plugin).count() >= MOST {
            return None;
         }
         button.slot = free_slot(&buttons);
         buttons.push(button);
      },
      (None, None) => return Some(()),
   }
   drop(buttons);
   crate::accessories::invalidate_discord_windows();
   Some(())
}

/// The lowest slot no button is in, so the names GPUI keeps for good stay few.
fn free_slot(buttons: &[Button]) -> usize {
   (0..buttons.len())
      .find(|slot| buttons.iter().all(|button| button.slot != *slot))
      .unwrap_or(buttons.len())
}

fn parse(plugin: &str, id: &str, args: &Value) -> Option<Button> {
   let look = |of: &Value, plain: Option<&Look>| -> Option<Look> {
      Some(Look {
         label: match of.get("label") {
            Some(label) => {
               label
                  .as_str()
                  .filter(|label| !label.is_empty() && label.len() <= MAX_LABEL)?
                  .to_owned()
            },
            None => plain?.label.clone(),
         },
         icon:  match of.get("icon") {
            Some(icon) => Some(icon.as_str()?.to_owned()),
            None => plain.and_then(|plain| plain.icon.clone()),
         },
      })
   };
   let plain = look(args, None)?;
   let mut apart = Vec::new();
   if let Some(files) = args.get("uploads") {
      for (upload, own) in files.as_object()? {
         apart.push((upload.parse().ok()?, look(own, Some(&plain))?));
      }
      apart.sort_unstable_by_key(|(upload, _)| *upload);
      let extra = apart.len().saturating_sub(MAX_APART);
      apart.drain(..extra);
   }
   Some(Button {
      plugin: plugin.to_owned(),
      id: id.to_owned(),
      slot: 0,
      look: plain,
      clips: args
         .get("clips")
         .and_then(Value::as_bool)
         .unwrap_or_default(),
      apart,
   })
}

/// Drops `plugin`'s buttons once `listener`, its last, stops.
pub fn forget(plugin: &str, listener: u64) {
   if surfaces::of(phoenix_runtime::Surface::Composer, "upload-button")
      .iter()
      .any(|held| held.plugin == plugin && held.id != listener)
   {
      return;
   }
   let mut buttons = lock(&BUTTONS);
   let before = buttons.len();
   buttons.retain(|button| button.plugin != plugin);
   let gone = buttons.len() != before;
   drop(buttons);
   if gone {
      crate::accessories::invalidate_discord_windows();
   }
}

/// The uploads whose cards were last shown, in order, and whether each is a
/// clip.
pub fn waiting() -> Vec<(u64, bool)> {
   let cards = lock(&CARDS);
   let under_way = cards.now.len() < cards.before.len()
      && cards.drawn.is_some_and(|drawn| drawn.elapsed() < FRAME);
   if under_way { &cards.before } else { &cards.now }.clone()
}

impl Cards {
   /// Notes a card as drawn. One drawn already starts the next frame.
   fn draw(&mut self, upload: u64, clip: bool, at: Instant) {
      if self.now.len() >= MAX_CARDS || self.now.iter().any(|(held, _)| *held == upload) {
         self.before = std::mem::take(&mut self.now);
      } else if self
         .drawn
         .is_some_and(|drawn| at.saturating_duration_since(drawn) >= FRAME)
         && !self.now.is_empty()
      {
         // The first card is another one, as its old one was taken off or sent.
         self.before.clear();
         self.now.clear();
      }
      self.now.push((upload, clip));
      self.drawn = Some(at);
   }
}

unsafe extern "C" fn bar_detour<const AT: usize>(
   out: *mut u8,
   upload: u64,
   spoiler: usize,
   editable: usize,
   clip: usize,
   a: usize,
   b: usize,
   c: usize,
) -> *mut u8 {
   // The flag is a byte, the rest of its word is whatever the caller left.
   let is_clip = clip & 0xFF != 0;
   lock(&CARDS).draw(upload, is_clip, Instant::now());
   let outer = CARD.replace(Some((upload, is_clip)));
   let bar = BARS[AT].wait();
   // SAFETY: forwards the builder's own arguments.
   let row = unsafe { bar(out, upload, spoiler, editable, clip, a, b, c) };
   CARD.set(outer);
   row
}

unsafe extern "C" fn add_detour(out: *mut u8, row: *mut u8, button: *mut u8) -> *mut u8 {
   let &(add, size) = ADD.wait();
   if let Some((upload, clip)) = CARD.get()
      && !row.is_null()
   {
      for mut ours in drawn(upload, clip) {
         let mut next = Scratch::<ROW_MOST>::zeroed();
         // SAFETY: the row is the caller's whole one and `ours` a whole
         // button, which has no drop of its own. `add` moves both into `next`,
         // whose bytes go back to where the caller's row was.
         unsafe {
            add(next.as_mut_ptr(), row, (&raw mut ours).cast());
            ptr::copy_nonoverlapping(next.as_ptr(), row, size);
         }
      }
   }
   // SAFETY: forwards the call's own arguments.
   unsafe { add(out, row, button) }
}

/// Plugins' buttons for a card, in the order plugins added them.
fn drawn(upload: u64, clip: bool) -> Vec<RawButton> {
   let buttons = lock(&BUTTONS).clone();
   buttons
      .iter()
      .filter(|button| clip || !button.clips)
      .filter_map(|button| {
         let look = button.look(upload);
         let icon = context_menu::map_icon(look.icon.as_deref())?;
         let press = remember(Press {
            plugin: button.plugin.clone(),
            id: button.id.clone(),
            upload,
            clip,
         });
         let click = gpui::alloc_rc_u64(press)?;
         Some(RawButton {
            kind: NAMED_INTEGER,
            upload,
            name: SharedString::from_static(gpui::intern_str(&format!(
               "sunbird-tile-{}",
               button.slot
            ))),
            label: SharedString::from_str(&look.label),
            click: [click as usize, ptr::from_ref(&CLICK_VTBL) as usize],
            icon,
            flags: [0; 6],
         })
      })
      .collect()
}

impl Button {
   fn look(&self, upload: u64) -> &Look {
      self
         .apart
         .iter()
         .find(|(held, _)| *held == upload)
         .map_or(&self.look, |(_, look)| look)
   }
}

/// A number for `press` that its button carries, the same one each frame.
fn remember(press: Press) -> u64 {
   let mut presses = lock(&PRESSES);
   if let Some((key, _)) = presses.1.iter().find(|(_, held)| *held == press) {
      return *key;
   }
   if presses.1.len() >= MAX_PRESSES {
      presses.1.remove(0);
   }
   presses.0 += 1;
   let key = presses.0;
   presses.1.push((key, press));
   key
}

unsafe extern "C" fn on_click(
   data: *const u64,
   _event: *const c_void,
   _window: *mut c_void,
   _app: *mut c_void,
) {
   if data.is_null() {
      return;
   }
   // SAFETY: `data` is the `u64` in the `RcBox` `drawn` made.
   let key = unsafe { data.read() };
   let press = lock(&PRESSES)
      .1
      .iter()
      .find(|(held, _)| *held == key)
      .map(|(_, press)| press.clone());
   if let Some(press) = press {
      super::surface::upload_pressed(press.plugin, &press.id, press.upload, press.clip);
   }
}

#[cfg(test)]
mod tests {
   use std::time::{
      Duration,
      Instant,
   };

   use serde_json::json;

   use super::{
      Cards,
      free_slot,
      parse,
   };

   #[test]
   fn a_file_can_look_apart() {
      let button = parse(
         "p",
         "b",
         &json!({"id": "b", "label": "On", "icon": "Eye", "uploads": {"7": {"label": "Off"}}}),
      )
      .unwrap();
      assert_eq!(button.look(1).label, "On");
      assert_eq!(button.look(7).label, "Off");
      assert_eq!(button.look(7).icon.as_deref(), Some("Eye"));
      assert!(!button.clips);
      for bad in [
         json!({"id": "b"}),
         json!({"id": "b", "label": ""}),
         json!({"id": "b", "label": "On", "uploads": {"x": {}}}),
      ] {
         assert_eq!(parse("p", "b", &bad), None);
      }
   }

   #[test]
   fn a_new_button_takes_the_slot_of_a_gone_one() {
      let button = |slot| {
         let mut button = parse("p", "b", &json!({"id": "b", "label": "On"})).unwrap();
         button.slot = slot;
         button
      };
      assert_eq!(free_slot(&[]), 0);
      assert_eq!(free_slot(&[button(1), button(0)]), 2);
      assert_eq!(free_slot(&[button(0), button(2)]), 1);
   }

   #[test]
   fn cards_keep_the_order_of_the_last_frame() {
      let start = Instant::now();
      let mut cards = Cards {
         before: Vec::new(),
         now:    Vec::new(),
         drawn:  None,
      };
      let ids = |cards: &Cards| cards.now.iter().map(|card| card.0).collect::<Vec<_>>();
      for upload in [1, 2, 3, 1, 2, 3] {
         cards.draw(upload, false, start);
      }
      assert_eq!(ids(&cards), [1, 2, 3]);
      // The first was taken off, then all were sent and another was added.
      let later = start + Duration::from_millis(16);
      for upload in [2, 3] {
         cards.draw(upload, false, later);
      }
      assert_eq!(ids(&cards), [2, 3]);
      cards.draw(9, true, later + Duration::from_secs(1));
      assert_eq!(cards.now, [(9, true)]);
   }
}
