//! Selection actions live in the workspace that owns the selection. Ask it
//! for the same item it would copy, without dispatching Copy or using the OS
//! clipboard.

use std::{
   ffi::c_void,
   sync::{
      LazyLock,
      Mutex,
      MutexGuard,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicBool,
         Ordering,
      },
      mpsc::{
         self,
         RecvTimeoutError,
      },
   },
   time::{
      Duration,
      Instant,
   },
};

use base64::{
   Engine as _,
   engine::general_purpose::STANDARD,
};
use phoenix_runtime::{
   IconSpec,
   UiRefusal,
};
use phoenix_sigs::locate::gpui::POINTER_INPUT;

use crate::{
   double_click,
   gpui::{
      self,
      RawDiv,
      RcFnVtbl,
      gpui_px,
   },
   icons,
   mana_theme::{
      color_to_hsla,
      sunbird_palette,
   },
   modal,
};

const LIMIT: usize = 5000;
const SIDE: f32 = 32.0;
const TTL: Duration = Duration::from_secs(10);

type Item = [usize; 3];
type Read = unsafe extern "C" fn(*mut Item, *const c_void, *mut c_void) -> *mut Item;
type Release = unsafe extern "C" fn(*mut Item);
static READER: OnceLock<(Read, Release)> = OnceLock::new();
static ACTIVE: AtomicBool = AtomicBool::new(false);

type Point = (f32, f32);

struct Selection {
   window: usize,
   at:     Point,
   text:   String,
   since:  Instant,
}

#[derive(Default)]
struct State {
   buttons: Vec<(u64, &'static str)>,
   start:   Option<(usize, Point, bool)>,
   pending: Option<(usize, Point)>,
   shown:   Option<Selection>,
}

fn state() -> MutexGuard<'static, State> {
   static STATE: LazyLock<Mutex<State>> = LazyLock::new(Mutex::default);
   STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn install(ix: &crate::located::LazyIndex<'_>) {
   match crate::located::WORKSPACE_SELECTION.get(ix) {
      Ok((read, release)) => {
         // SAFETY: the locator matched the workspace reader and the destructor
         // its can-copy predicate calls on the same three-word result.
         let _ = READER.set(unsafe {
            (
               std::mem::transmute::<usize, Read>(read),
               std::mem::transmute::<usize, Release>(release),
            )
         });
      },
      Err(err) => log::warn!("selection buttons: {err}"),
   }
}

pub fn ready() -> bool {
   READER.get().is_some()
      && crate::gpui_shortcuts::ready()
      && modal::hooked()
      && modal::listens()
      && icons::ready()
}

fn png(uri: &str) -> Option<String> {
   let data = uri.strip_prefix("data:image/png;base64,")?;
   if data.len() > icons::MAX_SVG {
      return None;
   }
   let bytes = STANDARD.decode(data).ok()?;
   let size = |at| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
   if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") || size(16)? > 96 || size(20)? > 96 {
      return None;
   }
   let image = phoenix_icon::Image::from_png(bytes, 96).ok()?;
   String::from_utf8(crate::icon_packs::drawable(image.png().to_vec(), None)?).ok()
}

pub fn add(id: u64, icon: &IconSpec) -> Result<(), UiRefusal> {
   if !ready() {
      return Err(UiRefusal::NotFoundInThisBuild);
   }
   let path = match icon {
      IconSpec::Url(uri) => png(uri).and_then(|svg| icons::register(&svg)),
      _ => icons::path(icon),
   }
   .ok_or(UiRefusal::Failed)?;
   let mut held = state();
   held.buttons.push((id, path));
   ACTIVE.store(true, Ordering::Release);
   drop(held);
   Ok(())
}

pub fn remove(id: u64) -> bool {
   let mut held = state();
   let Some(index) = held.buttons.iter().position(|&(key, _)| key == id) else {
      return false;
   };
   held.buttons.remove(index);
   ACTIVE.store(!held.buttons.is_empty(), Ordering::Release);
   held.start = None;
   drop(held);
   Change::Hide.apply();
   true
}

#[derive(Debug, PartialEq)]
pub enum Change {
   Keep,
   Hide,
   Show(usize, Point),
}

impl Change {
   /// Wait for Discord to finish the selection and for a button's mouse-down
   /// listener to take its text before dismissing the old row.
   pub fn apply(self) {
      let pending = match self {
         Self::Keep => return,
         Self::Hide => None,
         Self::Show(window, at) => Some((window, at)),
      };
      let mut held = state();
      held.pending = pending;
      let redraw = held.shown.take().is_some() || pending.is_some();
      drop(held);
      if redraw {
         modal::refresh_overlays();
      }
   }
}

/// # Safety
/// The dispatcher's live `PlatformInput` before GPUI consumes it.
pub unsafe fn input(window: *mut c_void, event: *const u8, key_down: u32) -> Change {
   if !ACTIVE.load(Ordering::Acquire) || event.is_null() {
      return Change::Keep;
   }
   let layout = POINTER_INPUT;
   // SAFETY: every PlatformInput begins with its tag.
   let tag = unsafe { event.cast::<u32>().read_unaligned() };
   if tag == key_down || tag == layout.scroll {
      state().start = None;
      return Change::Hide;
   }
   if tag != layout.down && tag != layout.up {
      return Change::Keep;
   }
   // SAFETY: both events hold the same position, click count and button.
   let mouse = unsafe { event.add(layout.press_position).cast() };
   // SAFETY: only the two button variants reach this read.
   let left = unsafe { event.add(layout.button).read() } == double_click::LEFT;
   let at = double_click::press_position(mouse).filter(|_| left);
   if tag == layout.down {
      state().start = at.map(|p| (window.addr(), p, double_click::click_count(mouse) >= 2));
      return Change::Hide;
   }
   if let (Some((owner, from, multiple)), Some(to)) = (state().start.take(), at)
      && owner == window.addr()
      && (multiple || (to.0 - from.0).hypot(to.1 - from.1) >= 3.0)
   {
      Change::Show(owner, to)
   } else {
      Change::Keep
   }
}

/// # Safety
/// The workspace and app are live together in the overlay render on the UI
/// thread.
unsafe fn selected(workspace: *const c_void, app: *mut c_void) -> Option<String> {
   let &(read, release) = READER.get()?;
   let mut item: Item = [0; 3];
   // SAFETY: this caller supplies the live receiver and App. None initializes
   // only the capacity niche, so inspect it before reading the other words.
   unsafe {
      read(&raw mut item, workspace, app);
      if item[0] == usize::MAX {
         return None;
      }
      let [_, data, count] = item;
      let text = if count == 1 && data != 0 {
         // One ClipboardEntry::String, tag then Vec<u8> on Discord's heap.
         let [tag, cap, ptr, len] = (data as *const [usize; 4]).read();
         if tag == 0 && len <= cap && ptr != 0 && len > 0 {
            let bytes = std::slice::from_raw_parts(ptr as *const u8, len.min(LIMIT + 1));
            bounded(bytes)
         } else {
            None
         }
      } else {
         None
      };
      release(&raw mut item);
      text
   }
}

fn bounded(bytes: &[u8]) -> Option<String> {
   let head = &bytes[..bytes.len().min(LIMIT)];
   let text = match std::str::from_utf8(head) {
      Ok(text) => text,
      Err(err) if err.error_len().is_none() && bytes.len() > LIMIT => {
         std::str::from_utf8(&head[..err.valid_up_to()]).ok()?
      },
      Err(_) => return None,
   };
   (!text.is_empty()).then(|| text.to_owned())
}

fn place((x, y): Point, (width, height): Point, row: f32) -> Point {
   let top = if y + SIDE + 8.0 <= height {
      y + 8.0
   } else {
      y - SIDE - 8.0
   };
   (
      (x + 6.0).clamp(0.0, (width - row).max(0.0)),
      top.clamp(0.0, (height - SIDE).max(0.0)),
   )
}

/// # Safety
/// The main workspace render's live receiver, window and App.
pub unsafe fn build(
   workspace: *const c_void,
   window: *mut c_void,
   app: *mut c_void,
) -> Option<RawDiv> {
   if !ACTIVE.load(Ordering::Acquire) {
      return None;
   }
   let mut held = state();
   if let Some((owner, at)) = held.pending.take()
      && owner == window.addr()
   {
      drop(held);
      // SAFETY: this workspace and its app are live until render returns.
      let text = unsafe { selected(workspace, app) }?;
      held = state();
      if held.buttons.is_empty() {
         return None;
      }
      WORKER.send(Work::Rearm).ok()?;
      held.shown = Some(Selection {
         window: owner,
         at,
         text,
         since: Instant::now(),
      });
   }
   let at = held
      .shown
      .as_ref()
      .filter(|s| s.window == window.addr() && s.since.elapsed() < TTL)?
      .at;
   let buttons = held.buttons.clone();
   drop(held);
   let size = crate::floating_panels::window_size()?;
   let pal = sunbird_palette();
   let mut row = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut row, |s| {
      s.lengths(&s.at.corner_radii, gpui_px(7.0));
      s.lengths(&s.at.border_widths, gpui_px(1.0));
      s.hsla(s.at.border_color, color_to_hsla(pal.border, None));
      s.solid_background(color_to_hsla(pal.bg_code, Some(1.0)));
   });
   modal::swallow_presses(&mut row);
   let mut width = 2.0;
   for (id, path) in buttons {
      let mut cell = gpui::h_row(0.0, false)?;
      gpui::style_div(&mut cell, |s| {
         s.lengths(&s.at.padding, gpui_px(7.0));
         s.lengths(&s.at.corner_radii, gpui_px(7.0));
      });
      gpui::hover_background(
         &mut cell,
         &format!("selection-{id}"),
         color_to_hsla(pal.border, None),
      );
      gpui::pointing(&mut cell);
      let mut icon = gpui::svg_any(path, gpui_px(18.0), color_to_hsla(pal.text, None))?;
      if !gpui::push_any(&mut cell, &mut icon)
         || !modal::listen_mouse_down(&mut cell, id as *mut u8, &PRESS)
      {
         return None;
      }
      row = gpui::push_div(row, cell);
      width += SIDE;
   }
   crate::floating_panels::place(row, place(at, size, width))
}

static PRESS: RcFnVtbl = RcFnVtbl::zst(press as *const c_void);

unsafe fn press(
   data: *const u8,
   event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   _app: *mut u8,
) {
   if phase != modal::PHASE_BUBBLE
      || !double_click::primary_press(event.cast())
      || !modal::hovered(hitbox, window)
   {
      return;
   }
   let mut held = state();
   held.start = None;
   let Some(selection) = held.shown.take() else {
      return;
   };
   drop(held);
   modal::refresh_overlays();
   if selection.window != window.addr() || selection.since.elapsed() >= TTL {
      return;
   }
   let _ = WORKER.send(Work::Press(data as u64, selection.text));
}

enum Work {
   Rearm,
   Press(u64, String),
}

/// One worker handles presses and restarts the timeout on each new selection.
static WORKER: LazyLock<mpsc::Sender<Work>> = LazyLock::new(|| {
   let (tx, rx) = mpsc::channel();
   let _ = std::thread::Builder::new()
      .name("sunbird-selection".into())
      .spawn(move || {
         loop {
            let wait = state()
               .shown
               .as_ref()
               .map_or(Duration::MAX, |s| TTL.saturating_sub(s.since.elapsed()));
            match rx.recv_timeout(wait) {
               Ok(Work::Rearm) => {},
               Ok(Work::Press(id, text)) if id & phoenix_runtime::wasm::OWNED != 0 => {
                  phoenix_runtime::wasm::imports::selection_pressed(id, text);
               },
               Ok(Work::Press(id, text)) => crate::js::ui::press_selection(id, text),
               Err(RecvTimeoutError::Disconnected) => break,
               Err(RecvTimeoutError::Timeout) => {
                  let expired = state().shown.take_if(|s| s.since.elapsed() >= TTL);
                  if expired.is_some() {
                     modal::refresh_overlays();
                  }
               },
            }
         }
      });
   tx
});

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn a_drag_or_multiple_click_in_one_window_requests_a_selection() {
      ACTIVE.store(true, Ordering::Release);
      let layout = POINTER_INPUT;
      let mouse = |window: usize, tag: u32, button: u8, x: f32, count: u64| {
         let mut event = [0u8; 64];
         event[..4].copy_from_slice(&tag.to_ne_bytes());
         event[8..12].copy_from_slice(&x.to_ne_bytes());
         event[16..24].copy_from_slice(&count.to_ne_bytes());
         event[24] = button;
         // SAFETY: a complete mouse payload. The window is only compared by address.
         unsafe { input(window as *mut c_void, event.as_ptr(), 0) }
      };
      let left = double_click::LEFT;
      for (count, end) in [(1, 40.0), (2, 6.0), (3, 6.0)] {
         assert_eq!(mouse(1, layout.down, left, 6.0, count), Change::Hide);
         assert_eq!(
            mouse(1, layout.up, left, end, count),
            Change::Show(1, (end, 0.0))
         );
      }
      mouse(1, layout.down, left, 6.0, 1);
      assert_eq!(mouse(1, layout.up, left, 6.0, 1), Change::Keep);
      mouse(1, layout.down, left, 6.0, 1);
      assert_eq!(mouse(2, layout.up, left, 40.0, 1), Change::Keep);
      mouse(1, layout.down, double_click::RIGHT, 6.0, 2);
      assert_eq!(
         mouse(1, layout.up, double_click::RIGHT, 6.0, 2),
         Change::Keep
      );
      ACTIVE.store(false, Ordering::Release);
   }

   #[test]
   fn selection_preserves_spacing_and_never_splits_a_character() {
      assert_eq!(bounded(b"  one\ntwo  ").as_deref(), Some("  one\ntwo  "));
      let prefix = "a".repeat(LIMIT - 1);
      assert_eq!(bounded(format!("{prefix}🌵").as_bytes()), Some(prefix));
      assert_eq!(bounded(&[b'a'; LIMIT + 20]).unwrap().len(), LIMIT);
      assert_eq!(bounded(b""), None);
      assert_eq!(bounded(&[0xFF]), None);
   }

   #[test]
   fn the_whole_row_fits_above_a_bottom_right_selection() {
      assert_eq!(
         place((398.0, 298.0), (400.0, 300.0), SIDE * 2.0),
         (336.0, 258.0)
      );
   }

   #[test]
   fn accepts_inline_png_only() {
      let pixel = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
      assert!(
         png(&format!("data:image/png;base64,{pixel}"))
            .unwrap()
            .contains(pixel)
      );
      assert!(png("data:image/png;base64,QUJD").is_none());
      assert!(png("https://example.org/icon.png").is_none());
   }
}
