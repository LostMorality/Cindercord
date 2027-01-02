//! What plugins draw where a call shows its people and its state: at the end
//! of someone's row under a voice channel, in the card over that row, and
//! beside the buttons of an incoming call.
//!
//! The rows are made of elements, which take the pieces as they are. The rest
//! are nodes, which take a component whose element asks for the pieces each
//! time it draws.

use std::{
   ffi::c_void,
   sync::{
      OnceLock,
      atomic::{
         AtomicU64,
         Ordering,
      },
   },
};

use phoenix_hook::image::Image;
use phoenix_sigs::locate::{
   Frame,
   voice_places::{
      self,
      CallRow,
      VoiceRow,
   },
};

use crate::{
   accessories::RenderedAccessory,
   composer::buttons,
   gpui::{
      self,
      Piece,
      RawAnyElement,
      RawDiv,
      RcFnVtbl,
      gpui_px,
      zoomed,
   },
   members::{
      Decorations,
      INCOMING_CALL,
      MIN_SNOWFLAKE,
      VOICE_CARD,
      VOICE_USERS,
   },
};

/// `Div::child` by value.
type AddFn = unsafe extern "C" fn(*mut RawDiv, *mut c_void, *mut c_void) -> *mut RawDiv;
/// The number is only there for names that take one.
type NameFn = unsafe extern "C" fn(*mut c_void, *const u8, usize, u64) -> *mut c_void;
type ChildFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
/// `(out: &mut Option<..>, user, ..) -> out`.
type OpenFn = unsafe extern "C" fn(*mut u64, u64, u64, u64, u64, u64) -> *mut u64;

static ROW: OnceLock<(VoiceRow, AddFn)> = OnceLock::new();
static OPEN: OnceLock<OpenFn> = OnceLock::new();
static CARD: OnceLock<NameFn> = OnceLock::new();
static CALL: OnceLock<(CallRow, ChildFn)> = OnceLock::new();
/// Whose card was last found open.
static CARD_OF: AtomicU64 = AtomicU64::new(0);

/// 16px icons.
const ROW_ICON_PX: f32 = 13.0;
const ROW_TEXT_PX: f32 = 11.0;
const BOLD: f32 = 700.0;
/// Between the name and what goes after it.
const ROW_GAP: f32 = 4.0;
const CARD_FONT_PX: f32 = 14.0;
const CARD_PAD: f32 = 12.0;
const CALL_BUTTON: f32 = 40.0;
const CALL_ICON_PX: f32 = 17.0;
const CALL_GAP: f32 = 8.0;
const JUSTIFY_CENTER: u8 = 4;

/// Hooks the rows and the card, before Discord's threads run.
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   if !gpui::supports_accessories() {
      log::warn!("voice places: GPUI text/push primitives unavailable, skipping");
      return;
   }
   gpui::locate_svg(ix);
   install_row(image, ix);
   if voice_places::has_card(ix) {
      install_card(image, ix);
   } else {
      log::info!("voice places: this build's card over someone in voice takes no pieces");
   }
}

/// Hooks the incoming call, once the account row's components are known.
pub fn install_nodes(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let parent = buttons::component_parent();
   if parent == 0 || !gpui::supports_accessories() {
      log::warn!("voice places: no node takes a component, an incoming call takes no buttons");
      return;
   }
   let abi = phoenix_hook::x86::Abi::of(image);
   if !voice_places::has_call_row(ix) {
      log::info!("voice places: this build's incoming call takes no buttons");
      return;
   }
   let found = match crate::located::get("voice_places::call_row", || {
      voice_places::call_row(ix, parent)
   }) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("voice places: {err}, an incoming call takes no buttons");
         return;
      },
   };
   let island = Frame::of(abi).island(abi.arg(2));
   // SAFETY: as above; the island only sets the third argument register, which
   // the two-argument call does not read.
   match unsafe { image.hook_call(found.site, &island, call as *const () as usize) } {
      Ok(original) => {
         // SAFETY: the call's own target, whose arguments the locator checked.
         let original = unsafe { std::mem::transmute::<usize, ChildFn>(original) };
         let _ = CALL.set((found, original));
      },
      Err(err) => log::warn!("voice places: incoming call hook failed: {err}"),
   }
}

fn install_row(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found =
      match crate::located::VOICE_ROW.get(ix) {
         Ok(found) => found,
         Err(err) => {
            log::warn!("voice places: {err}, voice users take no pieces");
            return;
         },
      };
   let abi = phoenix_hook::x86::Abi::of(image);
   let island = Frame::of(abi).island(abi.arg(3));
   // SAFETY: runs before Discord's threads; the island only sets the fourth
   // argument register, which the three-argument call does not read.
   match unsafe { image.hook_call(found.site, &island, row as *const () as usize) } {
      Ok(original) => {
         // SAFETY: the call's own target, whose arguments the locator checked.
         let original = unsafe { std::mem::transmute::<usize, AddFn>(original) };
         let _ = ROW.set((found, original));
      },
      Err(err) => log::warn!("voice places: voice user hook failed: {err}"),
   }
}

fn install_card(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found =
      match crate::located::get("voice_places::voice_card", || voice_places::voice_card(ix)) {
         Ok(found) => found,
         Err(err) => {
            log::warn!("voice places: {err}, the card over voice users takes no pieces");
            return;
         },
      };
   // SAFETY: runs before Discord's threads, and both detours have the shapes
   // the locator checked. Without the first the card is nobody's, so the
   // second goes in only after it.
   unsafe {
      let Some(original) = crate::hook_sret::<OpenFn>(
         image,
         found.open,
         open as *const () as usize,
         "voice card opener",
      ) else {
         return;
      };
      let _ = OPEN.set(original);
      if let Some(original) =
         crate::hook_call::<NameFn>(image, found.site, card as *const () as usize, "voice card")
      {
         let _ = CARD.set(original);
      }
   }
}

pub fn takes_rows() -> bool {
   ROW.get().is_some()
}

pub fn takes_card() -> bool {
   CARD.get().is_some() && buttons::component_parent() != 0
}

pub fn takes_call() -> bool {
   CALL.get().is_some()
}

fn pieces(place: &'static Decorations, id: u64) -> Option<Vec<Piece>> {
   let drawn = place.lookup(id)?;
   Some(drawn.iter().map(|item| pressed_for(item, id)).collect())
}

/// `item` as a piece whose press, if it takes one, names `id`.
fn pressed_for(item: &RenderedAccessory, id: u64) -> Piece {
   let mut piece = item.piece();
   piece.press = item.press.map(|decorator| (decorator, id));
   piece
}

unsafe extern "C" fn row(
   out: *mut RawDiv,
   div: *mut c_void,
   name: *mut c_void,
   frame: *const u8,
) -> *mut RawDiv {
   let (found, original) = ROW.wait();
   // SAFETY: forwards the call's own arguments.
   let returned = unsafe { original(out, div, name) };
   if !VOICE_USERS.active() {
      return returned;
   }
   let _ = std::panic::catch_unwind(|| {
      // SAFETY: the locator decoded the slots from the row's own reads of
      // them.
      let slot = |at: isize| unsafe { frame.offset(at).cast::<u64>().read_unaligned() };
      let user = slot(found.user);
      if user < MIN_SNOWFLAKE {
         return;
      }
      let Some(drawn) = VOICE_USERS.lookup(user) else {
         return;
      };
      let role = drawn
         .iter()
         .any(|item| item.role_color)
         .then(|| {
            (slot(found.server) == 1
               && crate::role_colors::shows(phoenix_runtime::RoleColorPlace::VoiceUsers))
            .then(|| crate::role_colors::member_color(slot(found.guild), user))
            .flatten()
            // From RGBA, which GPUI takes, to a piece's ARGB.
            .map(|color| color.rotate_right(8))
         })
         .flatten();
      let Some(end) = row_end(&drawn, role) else {
         return;
      };
      // SAFETY: the call wrote a whole Div at `out`, which is still this
      // call's alone.
      unsafe { beside(out.cast(), end) };
   });
   returned
}

/// What goes after a name: icons the size of Discord's own there, and bold
/// text small enough to leave the name its room.
fn row_end(drawn: &[RenderedAccessory], role: Option<u32>) -> Option<RawDiv> {
   let mut end = gpui::h_row(ROW_GAP, false)?;
   gpui::style_div(&mut end, |s| {
      s.length(s.at.margin[3], zoomed(ROW_GAP));
      s.float(s.at.flex_shrink, 0.0);
   });
   for item in drawn {
      let mut piece = item.piece();
      if item.role_color {
         piece.color = role.or(piece.color);
      }
      let (px, weight) = if piece.icons.is_empty() {
         (ROW_TEXT_PX, Some(BOLD))
      } else {
         (ROW_ICON_PX, None)
      };
      end = gpui::push_div(end, gpui::rows_stack(&[vec![piece]], 0.0, px, weight)?);
   }
   Some(end)
}

/// Puts the name's box at `out` in a row with `end` at its far side.
///
/// # Safety
///
/// `out` is a live native Div with exclusive access for the call.
unsafe fn beside(out: *mut u8, end: RawDiv) {
   let Some(mut row) = gpui::h_row(0.0, false) else {
      return;
   };
   gpui::style_div(&mut row, |s| {
      if let Some(grow) = s.at.flex_grow {
         s.float(grow, 1.0);
         s.length(s.at.size[0], gpui_px(0.0));
      } else {
         s.length(s.at.size[0], gpui::fraction(1.0));
      }
      s.length(s.at.min_size[0], gpui_px(0.0));
   });
   // SAFETY: forwarded from the caller.
   unsafe { gpui::remake(out, |name| gpui::push_div(gpui::push_div(row, name), end)) };
}

unsafe extern "C" fn open(
   out: *mut u64,
   user: u64,
   a: u64,
   b: u64,
   c: u64,
   d: u64,
) -> *mut u64 {
   // SAFETY: forwards the function's own arguments; the last two are read
   // only by builds that pass them.
   let returned = unsafe { OPEN.wait()(out, user, a, b, c, d) };
   // SAFETY: the function wrote its return slot, whose first word says
   // whether the card is open for `user`.
   if !out.is_null() && unsafe { out.read() } != 0 {
      CARD_OF.store(user, Ordering::Release);
   }
   returned
}

unsafe extern "C" fn card(
   node: *mut c_void,
   name: *const u8,
   len: usize,
   number: u64,
) -> *mut c_void {
   // SAFETY: forwards the call's own arguments.
   let node = unsafe { CARD.wait()(node, name, len, number) };
   let user = CARD_OF.load(Ordering::Acquire);
   if !VOICE_CARD.active() || user < MIN_SNOWFLAKE {
      return node;
   }
   buttons::push_component(node, "sunbird-voice-card", user, &raw const CARD_VTBL)
}

unsafe extern "C" fn call(
   node: *mut c_void,
   child: *mut c_void,
   frame: *const u8,
) -> *mut c_void {
   let (found, original) = CALL.wait();
   // SAFETY: the locator decoded the slot from the row's own use of it.
   let channel = unsafe { frame.offset(found.channel).cast::<u64>().read_unaligned() };
   // SAFETY: forwards the call's own arguments.
   let node = unsafe { original(node, child) };
   if !INCOMING_CALL.active() || channel < MIN_SNOWFLAKE {
      return node;
   }
   buttons::push_component(node, "sunbird-incoming-call", channel, &raw const CALL_VTBL)
}

static CARD_VTBL: RcFnVtbl = RcFnVtbl {
   drop_in_place: gpui::noop_drop as *const c_void,
   ..RcFnVtbl::for_u64(draw_card as *const c_void)
};
static CALL_VTBL: RcFnVtbl = RcFnVtbl {
   drop_in_place: gpui::noop_drop as *const c_void,
   ..RcFnVtbl::for_u64(draw_call as *const c_void)
};

/// `Fn::call(&self, (&mut Window, &mut App)) -> AnyElement`, like the one
/// after it.
unsafe extern "C" fn draw_card(
   out: *mut RawAnyElement,
   user: *const u64,
   _window: usize,
   app: usize,
) -> *mut RawAnyElement {
   // SAFETY: GPUI passes the `u64` of the component's `Rc` and a live slot.
   unsafe {
      draw(out, &VOICE_CARD, user.read(), app, |pieces| {
         let mut row = gpui::rows_stack(&[pieces], 0.0, CARD_FONT_PX, None)?;
         gpui::style_div(&mut row, |s| {
            let [top, right, _, left] = s.at.padding;
            s.lengths(&[top, right, left], zoomed(CARD_PAD));
         });
         Some(row)
      })
   }
}

unsafe extern "C" fn draw_call(
   out: *mut RawAnyElement,
   channel: *const u64,
   _window: usize,
   app: usize,
) -> *mut RawAnyElement {
   // SAFETY: as in `draw_card`.
   unsafe {
      draw(out, &INCOMING_CALL, channel.read(), app, |pieces| {
         let mut row = gpui::h_row(CALL_GAP, false)?;
         for piece in pieces {
            row = gpui::push_div(row, call_button(piece)?);
         }
         Some(row)
      })
   }
}

/// Writes what `build` makes of the pieces `place` has for `id`, or an empty
/// element, into `out`.
///
/// # Safety
///
/// `out` is Discord's `AnyElement` return slot and `app` its live `&mut App`.
unsafe fn draw(
   out: *mut RawAnyElement,
   place: &'static Decorations,
   id: u64,
   app: usize,
   build: impl FnOnce(Vec<Piece>) -> Option<RawDiv> + std::panic::UnwindSafe,
) -> *mut RawAnyElement {
   let drawn = std::panic::catch_unwind(|| {
      gpui::with_app(std::ptr::with_exposed_provenance_mut(app), || {
         gpui::div_any(build(pieces(place, id)?)?)
      })
   });
   let element = drawn
      .ok()
      .flatten()
      .or_else(|| gpui::div_any(gpui::raw_div()?));
   if let Some(element) = element {
      // SAFETY: forwarded from the caller.
      unsafe { out.write(element) };
   }
   out
}

/// A round button like Join's neighbours, drawing `piece` in its middle.
fn call_button(mut piece: Piece) -> Option<RawDiv> {
   let press = piece.press.take();
   let icon = gpui::rows_stack(&[vec![piece]], 0.0, CALL_ICON_PX, None)?;
   let mut button = gpui::h_row(0.0, false)?;
   let back = crate::mana_theme::color_to_hsla(crate::mana_theme::sunbird_palette().border, None);
   gpui::style_div(&mut button, |s| {
      s.lengths(&s.at.size, zoomed(CALL_BUTTON));
      s.lengths(&s.at.corner_radii, zoomed(CALL_BUTTON / 2.0));
      s.set(s.at.justify_content, JUSTIFY_CENTER);
      s.float(s.at.flex_shrink, 0.0);
      s.solid_background(back);
   });
   if let Some(press) = press {
      gpui::pressable_piece(&mut button, press);
   }
   Some(gpui::push_div(button, icon))
}

#[cfg(test)]
mod tests {
   use phoenix_runtime::{
      Detail,
      Rendered,
   };

   use super::*;
   use crate::accessories::Side;

   #[test]
   fn a_button_on_a_call_sends_the_calls_channel() {
      let rendered = |press| {
         Rendered {
            priority: 0,
            pieces: Vec::new(),
            tint: None,
            decorator: 3,
            press,
            tag: false,
            crown: false,
            detail: Detail::default(),
         }
      };
      let item = RenderedAccessory::from_wasm(&rendered(Some(3)), Side::Start);
      assert_eq!(pressed_for(&item, 500).press, Some((3, 500)));
      let item = RenderedAccessory::from_wasm(&rendered(None), Side::Start);
      assert_eq!(pressed_for(&item, 500).press, None);
   }
}
