//! What plugins draw at the top of the member list, for the channel open.
//!
//! The detour on the list's render puts one centred row over the list, which
//! keeps the space left under it. The render doesn't say whose list it draws,
//! so a thread looks up the open channel each time the list draws, at most
//! every [`LOOK_EVERY`], and has it draw again when that changed.

use std::{
   ffi::c_void,
   panic::AssertUnwindSafe,
   ptr,
   sync::{
      OnceLock,
      atomic::{
         AtomicU64,
         Ordering,
      },
      mpsc,
   },
   thread,
   time::Duration,
};

use phoenix_hook::image::Image;

use crate::{
   gpui::{
      self,
      Piece,
      RawAnyElement,
      RawDiv,
      fraction,
      gpui_px,
      zoomed,
   },
   members::{
      MEMBER_LIST,
      MIN_SNOWFLAKE,
   },
};

/// `fn(out: &mut AnyElement, &self, window, cx) -> out`.
type RenderFn = unsafe extern "C" fn(
   *mut RawAnyElement,
   *const u8,
   *mut c_void,
   *mut c_void,
) -> *mut RawAnyElement;

const LOOK_EVERY: Duration = Duration::from_millis(250);
/// Between two pieces, 0.85em of the list's 16px text, and around the row.
const GAP: f32 = 13.6;
const PAD: f32 = 16.0;
const FONT_PX: f32 = 16.0;
const ICON_GAP: f32 = 8.0;
const JUSTIFY_CENTER: u8 = 4;

static ORIGINAL: OnceLock<RenderFn> = OnceLock::new();
/// The channel the list was last drawn for, 0 before one is known.
static CHANNEL: AtomicU64 = AtomicU64::new(0);

/// Hooks the list's render, before Discord's threads run.
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   if !gpui::supports_accessories() {
      log::warn!("member list: GPUI text/push primitives unavailable, skipping");
      return;
   }
   gpui::locate_svg(ix);
   let found = crate::located::get("member_list::render", || {
      phoenix_sigs::locate::member_list::render(ix)
   });
   let at = match found {
      Ok(at) => at,
      Err(err) => {
         log::warn!("member list: {err}, nothing goes over it");
         return;
      },
   };
   // SAFETY: runs before Discord's threads, and the detour has the render's
   // ABI.
   if let Some(original) = unsafe {
      crate::hook_sret::<RenderFn>(image, at, render as *const () as usize, "member list")
   } {
      let _ = ORIGINAL.set(original);
      log::info!("member list: hooked @ {at:#x}");
   }
}

pub fn hooked() -> bool {
   ORIGINAL.get().is_some()
}

/// Draws the list again after what plugins put over it changed.
pub fn redraw() {
   #[cfg(any(x86_desktop, target_os = "macos"))]
   crate::redraw::invalidate_or_fallback(&[crate::redraw::Target::MemberList]);
   #[cfg(not(any(x86_desktop, target_os = "macos")))]
   crate::accessories::invalidate_discord_windows();
}

/// Has the looking thread see which channel is open.
fn look() {
   static LOOKER: OnceLock<mpsc::SyncSender<()>> = OnceLock::new();
   let looker = LOOKER.get_or_init(|| {
      let (tx, rx) = mpsc::sync_channel::<()>(1);
      let spawned = thread::Builder::new()
         .name("cindercord-member-list".to_owned())
         .spawn(move || {
            while rx.recv().is_ok() {
               // Discord may store the channel it opened only after it drew.
               for _ in 0..2 {
                  let channel = phoenix_runtime::platform()
                     .and_then(|platform| platform.here().channel)
                     .and_then(|channel| channel.parse::<u64>().ok())
                     .unwrap_or(0);
                  if CHANNEL.swap(channel, Ordering::AcqRel) != channel {
                     redraw();
                  }
                  thread::sleep(LOOK_EVERY);
               }
            }
         });
      if let Err(err) = spawned {
         log::warn!("member list: no thread to look for the channel: {err}");
      }
      tx
   });
   // A full queue looks soon anyway.
   let _ = looker.try_send(());
}

unsafe extern "C" fn render(
   out: *mut RawAnyElement,
   this: *const u8,
   window: *mut c_void,
   cx: *mut c_void,
) -> *mut RawAnyElement {
   let original = *ORIGINAL.wait();
   // SAFETY: the trampoline runs the original with Discord's arguments.
   let returned = unsafe { original(out, this, window, cx) };
   #[cfg(any(x86_desktop, target_os = "macos"))]
   // SAFETY: the render receives the live Window during GPUI rendering.
   unsafe {
      crate::redraw::capture(crate::redraw::Target::MemberList, window);
   }
   if !MEMBER_LIST.active() {
      return returned;
   }
   look();
   let channel = CHANNEL.load(Ordering::Acquire);
   if channel < MIN_SNOWFLAKE {
      return returned;
   }
   let _ = std::panic::catch_unwind(AssertUnwindSafe(|| {
      let Some(drawn) = MEMBER_LIST.lookup(channel) else {
         return;
      };
      let pieces = drawn
         .iter()
         .map(crate::accessories::RenderedAccessory::piece)
         .collect::<Vec<_>>();
      // SAFETY: `cx` is the render's `&mut Context`, which starts with the
      // `&mut App` that `img` takes.
      let app = (!cx.is_null()).then(|| unsafe { cx.cast::<*mut c_void>().read() });
      let Some(app) = app.filter(|app| !app.is_null()) else {
         static SAID: std::sync::Once = std::sync::Once::new();
         SAID.call_once(|| log::warn!("member list: drawn without an app, nothing goes over it"));
         return;
      };
      gpui::with_app(app, || top(out, &pieces));
   }));
   returned
}

/// Puts `pieces` in a row over the list at `out`.
fn top(out: *mut RawAnyElement, pieces: &[Piece]) {
   // SAFETY: the original wrote its element there, whose first word is a
   // pointer.
   if unsafe { out.cast::<usize>().read_unaligned() } == 0 {
      return;
   }
   let Some(row) = row(pieces) else { return };
   let (Some(mut column), Some(mut rest)) = (gpui::v_stack(0.0), gpui::v_stack(0.0)) else {
      return;
   };
   gpui::style_div(&mut column, |s| {
      s.lengths(&s.at.size, fraction(1.0));
      s.lengths(&s.at.min_size, gpui_px(0.0));
   });
   gpui::style_div(&mut rest, |s| {
      s.length(s.at.size[0], fraction(1.0));
      s.lengths(&s.at.min_size, gpui_px(0.0));
      if let Some(grow) = s.at.flex_grow {
         s.float(grow, 1.0);
      } else {
         s.length(s.at.size[1], fraction(1.0));
      }
      s.set(s.at.overflow_x, gpui::OVERFLOW_HIDDEN);
      s.set(s.at.overflow_y, gpui::OVERFLOW_HIDDEN);
   });
   // SAFETY: the render wrote a whole element, which moves into the column
   // and comes back as the column's element.
   let mut list = unsafe { ptr::read(out) };
   if !gpui::push_any(&mut rest, &mut list) {
      // SAFETY: nothing took the element, so it goes back where it was.
      unsafe { ptr::write(out, list) };
      return;
   }
   gpui::write_any(gpui::push_div(gpui::push_div(column, row), rest), out);
}

fn row(pieces: &[Piece]) -> Option<RawDiv> {
   let mut row = gpui::h_wrap(GAP)?;
   gpui::style_div(&mut row, |s| {
      s.set(s.at.justify_content, JUSTIFY_CENTER);
      s.length(s.at.size[0], fraction(1.0));
      let [top, right, _, left] = s.at.padding;
      s.lengths(&[top, right, left], zoomed(PAD));
      s.float(s.at.flex_shrink, 0.0);
   });
   for piece in pieces {
      gpui::push_any(&mut row, &mut cell(piece)?);
   }
   Some(row)
}

/// A piece's icons and its text, under one tooltip.
fn cell(piece: &Piece) -> Option<RawAnyElement> {
   let part = |text: &str, icons: Vec<gpui::Icon>| {
      (!text.is_empty() || !icons.is_empty()).then(|| {
         Piece {
            text: text.to_owned(),
            icons,
            tip: None,
            ..piece.clone()
         }
      })
   };
   let icons = piece
      .icons
      .iter()
      .map(|icon| {
         gpui::Icon {
            tip: None,
            ..icon.clone()
         }
      })
      .collect();
   let mut cell = gpui::h_row(ICON_GAP, false)?;
   for part in [part("", icons), part(&piece.text, Vec::new())].into_iter().flatten() {
      cell = gpui::push_div(cell, gpui::rows_stack(&[vec![part]], 0.0, FONT_PX, None)?);
   }
   match &piece.tip {
      Some(tip) => crate::composer::buttons::with_tooltip(cell, &tip.id(), &tip.text),
      None => gpui::div_any(cell),
   }
}
