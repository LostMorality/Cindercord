//! Plugin buttons in the title bar and in the channel header toolbar, for
//! `phoenix.ui.addHeaderButton`.
//!
//! In the title bar, [`title_detour`] pushes them after Discord's Inbox and
//! Help. A build whose title bar isn't found has all of them in the channel
//! header.
//!
//! The toolbar's member list button is built by Discord's own icon button
//! builder and added with `append`. Building the member list button hands
//! [`button_detour`] the `App`, and the next `append` on that thread adds it,
//! after which [`append_detour`] builds each plugin button the same way, with
//! a click handler of ours, and adds it after. The toolbar has no member list
//! button where Discord shows no member list, and plugin buttons follow it
//! there.
//!
//! Builds whose toolbar takes `Div`s have one builder for the member list
//! button and its wrapper. After it, [`members_detour`] pushes plugin buttons
//! drawn like the chat bar's into the toolbar it returns, which every channel
//! header has.
//! In a DM the same function adds the last button, profile or a group's member
//! list, with another `append`. On Windows x64 [`dm_append`] adds the plugin
//! buttons after it once the function has returned the toolbar.

use std::{
   cell::Cell,
   ffi::c_void,
   ptr,
   sync::{
      OnceLock,
      PoisonError,
      RwLock,
      atomic::{
         AtomicBool,
         AtomicU64,
         AtomicUsize,
         Ordering,
      },
      mpsc,
   },
};

use phoenix_hook::image::Image;
use phoenix_sigs::{
   layout,
   locate::channel,
};

use crate::{
   composer::surface::{
      self,
      ButtonPlace,
      ContextButton,
      ContextPress,
   },
   gpui::{
      self,
      RcFnVtbl,
      Scratch,
      SharedString,
   },
   modal,
   popout,
};

/// `button(out, id, id_len, icon, tooltip, selected, _, cx) -> out`.
type ButtonFn = unsafe extern "C" fn(
   *mut u8,
   *const u8,
   usize,
   u32,
   *mut SharedString,
   u8,
   u8,
   *mut c_void,
) -> *mut u8;
/// The builder from 2.0.101989, without the flag between selected and app.
type ShortButtonFn = unsafe extern "C" fn(
   *mut u8,
   *const u8,
   usize,
   u32,
   *mut SharedString,
   u8,
   *mut c_void,
) -> *mut u8;
/// `append(out, &mut toolbar, &mut button) -> out`.
type AppendFn = unsafe extern "C" fn(*mut u8, *mut u8, *mut u8) -> *mut u8;

/// `members(out, toolbar, captures) -> out`, adding the member list button.
type MembersFn = unsafe extern "C" fn(*mut u8, *mut u8, *mut c_void) -> *mut u8;

/// A header button's box and icon, as large as Discord's own.
const BOX_PX: f32 = 32.0;
const ICON_PX: f32 = 20.0;

/// The title bar's, which don't grow with the zoom.
const TITLE_BOX_PX: f32 = 24.0;
const TITLE_ICON_PX: f32 = 18.0;

/// Where a header button goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
   TitleBar,
   Channel,
}

/// The plugins whose buttons Equicord keeps in the channel's own toolbar are
/// the ones that say so; these are the ones it puts in the title bar.
const TITLE_BAR: [(&str, i32); 3] = [
   ("equicord-toolbox", 1337),
   ("message-logger", 0),
   ("muffinshelf", 0),
];

/// Where the plugin named `plugin` has its header button, and its priority.
pub fn place_of(plugin: &str) -> (Place, i32) {
   TITLE_BAR
      .iter()
      .find(|(name, _)| *name == plugin)
      .map_or((Place::Channel, 0), |(_, priority)| {
         (Place::TitleBar, *priority)
      })
}

/// Notes that the button `id` is the plugin named `plugin`'s.
pub fn belongs(id: u64, plugin: &str) {
   let (place, priority) = place_of(plugin);
   let mut places = PLACES.write().unwrap_or_else(PoisonError::into_inner);
   places.retain(|(held, ..)| *held != id);
   places.push((id, place, priority));
}

/// Where the button `id` goes, and its priority there.
pub fn place(id: u64) -> (Place, i32) {
   PLACES
      .read()
      .unwrap_or_else(PoisonError::into_inner)
      .iter()
      .find(|(held, ..)| *held == id)
      .map_or((Place::Channel, 0), |&(_, place, priority)| {
         (place, priority)
      })
}

/// A plugin's header button, as drawn.
#[derive(Clone)]
pub struct HeaderButton {
   pub id:       u64,
   pub place:    Place,
   /// The Mana icon drawn where the button has no `art`, or can't show it.
   pub icon:     u16,
   /// An SVG path of the button's own.
   pub art:      Option<&'static str>,
   /// The icon's color under the pointer, a theme token and what stands in for
   /// one the theme lacks.
   pub hover:    Option<(&'static str, [f32; 4])>,
   pub label:    String,
   /// Higher ones are further right.
   pub priority: i32,
}

impl HeaderButton {
   fn element(&self) -> &'static str {
      gpui::intern_str(&format!("{ELEMENT}{}", self.id))
   }

   /// Its element in a DM, so a theme can place the button among a DM's own.
   #[cfg(all(windows, target_arch = "x86_64"))]
   fn dm_element(&self) -> &'static str {
      gpui::intern_str(&format!("{ELEMENT}{IN_DM}{}", self.id))
   }
}

static BUTTON: OnceLock<ButtonFn> = OnceLock::new();
static APPEND: OnceLock<AppendFn> = OnceLock::new();
static SHORT_BUTTON: OnceLock<ShortButtonFn> = OnceLock::new();
#[cfg(all(windows, target_arch = "x86_64"))]
static DM_APPEND: OnceLock<AppendFn> = OnceLock::new();
static MEMBERS: OnceLock<MembersFn> = OnceLock::new();
static TITLE: OnceLock<MembersFn> = OnceLock::new();
static MEMBERS_ID: AtomicUsize = AtomicUsize::new(0);
static ON_CLICK: AtomicUsize = AtomicUsize::new(0);
static TOOLBAR_SIZE: AtomicUsize = AtomicUsize::new(0);
/// `Interactivity`'s `HitboxBehavior`, 0 until it is found.
static BEHAVIOR: AtomicUsize = AtomicUsize::new(0);
/// `HitboxBehavior::BlockMouse`.
const BLOCK_MOUSE: u8 = 1;
static READY: AtomicBool = AtomicBool::new(false);
static TITLE_READY: AtomicBool = AtomicBool::new(false);
static BUTTONS: RwLock<Vec<HeaderButton>> = RwLock::new(Vec::new());
/// Where each plugin's button goes, by its id.
static PLACES: RwLock<Vec<(u64, Place, i32)>> = RwLock::new(Vec::new());
static WORKER: OnceLock<mpsc::Sender<u64>> = OnceLock::new();
/// Whether a button Discord's own builder draws is in the channel header,
/// which [`lay_out`] then listens on.
static NATIVE: AtomicBool = AtomicBool::new(false);
/// The button whose menu the press now going on closed, whose click does
/// nothing more, or 0.
static CLOSING: AtomicU64 = AtomicU64::new(0);

/// What the element of a plugin's button is named, before its id.
const ELEMENT: &str = "sunbird-header-";
/// What comes between the two in a DM.
const IN_DM: &str = "dm-";

thread_local! {
   /// The `App` the member list button was built with, until it is added.
   static APP: Cell<usize> = const { Cell::new(0) };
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

/// Hooks the toolbar icon button builder and `append` from
/// [`crate::prepare`], before Discord's threads run.
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let blocks = crate::located::HITBOX_BEHAVIOR.get(ix);
   if let Ok(behavior) = &blocks {
      BEHAVIOR.store(*behavior, Ordering::Release);
   }
   let help = crate::located::get("channel::title_help", || channel::title_help(ix));
   // Windows asks what is under the pointer before it sends a press, and takes
   // one in the title bar as a window drag unless the button blocks the bar.
   let help = help.and_then(|help| {
      match &blocks {
         Err(err) if cfg!(windows) => Err(format!("title bar buttons can't take clicks: {err}")),
         _ => Ok(help),
      }
   });
   match help {
      Ok(help) => {
         let hooked = hook(image, &TITLE, help, title_detour as *const () as usize);
         TITLE_READY.store(hooked, Ordering::Release);
      },
      Err(err) => log::warn!("header buttons: {err}, all go in the channel header"),
   }
   let found =
      match crate::located::get("channel::channel_toolbar", || channel::channel_toolbar(ix)) {
         Ok(found) => found,
         Err(err) => {
            if let Err(other) = install_members(image, ix) {
               log::warn!("header buttons: {err}; {other}, none are drawn");
            }
            return;
         },
      };
   MEMBERS_ID.store(found.members_id, Ordering::Release);
   ON_CLICK.store(found.on_click, Ordering::Release);
   TOOLBAR_SIZE.store(found.toolbar_size, Ordering::Release);
   let built = if found.short_button {
      hook(
         image,
         &SHORT_BUTTON,
         found.button,
         short_button_detour as *const () as usize,
      )
   } else {
      hook(
         image,
         &BUTTON,
         found.button,
         button_detour as *const () as usize,
      )
   };
   let hooked = built
      && hook(
         image,
         &APPEND,
         found.append,
         append_detour as *const () as usize,
      );
   READY.store(hooked, Ordering::Release);
   #[cfg(all(windows, target_arch = "x86_64"))]
   if hooked {
      match crate::located::get("channel::dm_appends", || channel::dm_appends(ix, &found)) {
         Ok(Some(sites)) => {
            for site in sites {
               // SAFETY: both calls move the same toolbar from the second argument
               // into the return slot, with the button in the third argument.
               if let Some(append) = unsafe {
                  crate::hook_call::<AppendFn>(
                     image,
                     site,
                     dm_append as *const () as usize,
                     "DM header",
                  )
               } {
                  let _ = DM_APPEND.set(append);
               }
            }
         },
         Ok(None) => log::warn!("header buttons: no separate DM buttons on this build"),
         Err(err) => log::warn!("header buttons: {err}, none are drawn in DMs"),
      }
   }
}

/// Hooks the member list button's builder on builds without an icon button
/// `append` of their own.
fn install_members(
   image: &Image<'static>,
   ix: &crate::located::LazyIndex<'_>,
) -> Result<(), String> {
   let child_div = crate::located::GPUI.get(ix)?.div_child_div;
   let members = crate::located::get("channel::toolbar_members", || {
      channel::toolbar_members(ix, child_div)
   })?;
   let hooked = hook(
      image,
      &MEMBERS,
      members,
      members_detour as *const () as usize,
   );
   READY.store(hooked, Ordering::Release);
   Ok(())
}

/// Hooks `target` with `detour` and stores its original in `slot`.
fn hook<F: Copy>(image: &Image<'static>, slot: &OnceLock<F>, target: usize, detour: usize) -> bool {
   // SAFETY: runs from `prepare` before Discord's threads; each detour has its
   // target's signature as `F`, the return slot first, and waits for `slot`
   // before it calls the original.
   let Some(original) = (unsafe { crate::hook_sret::<F>(image, target, detour, "header buttons") })
   else {
      return false;
   };
   let _ = slot.set(original);
   log::info!("header buttons: hooked @ {target:#x}");
   true
}

/// Whether header buttons can be drawn on this build.
pub fn ready() -> bool {
   READY.load(Ordering::Acquire) || TITLE_READY.load(Ordering::Acquire)
}

/// The buttons drawn at `place`, where one that can't be at its own place is
/// at the other.
fn drawn_at(place: Place) -> Vec<HeaderButton> {
   let title = TITLE_READY.load(Ordering::Acquire);
   let channel = READY.load(Ordering::Acquire);
   BUTTONS
      .read()
      .unwrap_or_else(PoisonError::into_inner)
      .iter()
      .filter(|button| at(button.place, title, channel) == place)
      .cloned()
      .collect()
}

/// Where a button for `place` is drawn, with a title bar or a channel toolbar
/// or both to draw in.
const fn at(place: Place, title: bool, channel: bool) -> Place {
   match place {
      Place::TitleBar if !title => Place::Channel,
      Place::Channel if !channel => Place::TitleBar,
      place => place,
   }
}

/// Draws `button`, or changes the one with its id.
pub fn set(button: HeaderButton) {
   let mut buttons = BUTTONS.write().unwrap_or_else(PoisonError::into_inner);
   match buttons.iter_mut().find(|held| held.id == button.id) {
      Some(held) => *held = button,
      None => buttons.push(button),
   }
   buttons.sort_by_key(|button| button.priority);
   drop(buttons);
   mark();
   crate::accessories::invalidate_discord_windows();
}

/// The button `id` draws, if any.
pub fn get(id: u64) -> Option<HeaderButton> {
   BUTTONS
      .read()
      .unwrap_or_else(PoisonError::into_inner)
      .iter()
      .find(|button| button.id == id)
      .cloned()
}

/// Stops drawing `id`'s button.
pub fn remove(id: u64) {
   BUTTONS
      .write()
      .unwrap_or_else(PoisonError::into_inner)
      .retain(|button| button.id != id);
   PLACES
      .write()
      .unwrap_or_else(PoisonError::into_inner)
      .retain(|(held, ..)| *held != id);
   mark();
   crate::accessories::invalidate_discord_windows();
}

/// Has the element layout hook in while a button needs [`lay_out`].
fn mark() {
   let native = APPEND.get().is_some() && !drawn_at(Place::Channel).is_empty();
   if NATIVE.swap(native, Ordering::AcqRel) != native {
      crate::mana_theme::request_apply();
   }
}

/// Whether [`lay_out`] has buttons to listen on.
pub fn native() -> bool {
   NATIVE.load(Ordering::Acquire)
}

/// Listens for presses on a plugin's button Discord's own builder made, whose
/// click handler is not told where the button is and hears no other mouse
/// button.
///
/// # Safety
///
/// `interactivity` is that of the live `Div` called `name`, on the thread that
/// lays it out.
#[cfg_attr(
   not(all(x86_desktop, any(windows, target_os = "linux"))),
   allow(dead_code, reason = "asked by the element layout hook")
)]
pub unsafe fn lay_out(name: &[u8], interactivity: *mut u8) {
   let id = name
      .strip_prefix(ELEMENT.as_bytes())
      .map(|id| id.strip_prefix(IN_DM.as_bytes()).unwrap_or(id))
      .and_then(|id| std::str::from_utf8(id).ok())
      .and_then(|id| id.parse::<usize>().ok())
      .filter(|&id| id != 0);
   if let Some(id) = id {
      // SAFETY: the caller's.
      unsafe {
         modal::listen_mouse_down_at(
            interactivity,
            ptr::without_provenance_mut(id),
            &NATIVE_PRESS_VTBL,
         );
      }
   }
}

unsafe extern "C" fn button_detour(
   out: *mut u8,
   id: *const u8,
   id_len: usize,
   icon: u32,
   tooltip: *mut SharedString,
   selected: u8,
   flag: u8,
   cx: *mut c_void,
) -> *mut u8 {
   if id as usize == MEMBERS_ID.load(Ordering::Acquire) {
      APP.set(cx as usize);
   }
   let button = *BUTTON.wait();
   // SAFETY: forwards the builder's own arguments.
   unsafe { button(out, id, id_len, icon, tooltip, selected, flag, cx) }
}

unsafe extern "C" fn short_button_detour(
   out: *mut u8,
   id: *const u8,
   id_len: usize,
   icon: u32,
   tooltip: *mut SharedString,
   selected: u8,
   cx: *mut c_void,
) -> *mut u8 {
   if id as usize == MEMBERS_ID.load(Ordering::Acquire) {
      APP.set(cx as usize);
   }
   // SAFETY: forward the shorter builder's own arguments.
   unsafe { SHORT_BUTTON.wait()(out, id, id_len, icon, tooltip, selected, cx) }
}

unsafe extern "C" fn append_detour(out: *mut u8, toolbar: *mut u8, button: *mut u8) -> *mut u8 {
   let append = *APPEND.wait();
   // SAFETY: forwards the append's own arguments.
   let toolbar = unsafe { append(out, toolbar, button) };
   let cx = APP.replace(0);
   if cx == 0 || toolbar.is_null() || !READY.load(Ordering::Acquire) {
      return toolbar;
   }
   add_all(toolbar, cx as *mut c_void, HeaderButton::element);
   toolbar
}

#[cfg(all(windows, target_arch = "x86_64"))]
unsafe extern "C" fn dm_append(out: *mut u8, toolbar: *mut u8, button: *mut u8) -> *mut u8 {
   // SAFETY: forwards the original arguments at this DM-only call site.
   let toolbar = unsafe { DM_APPEND.wait()(out, toolbar, button) };
   if !toolbar.is_null()
      && let Some(cx) = crate::redraw::rendering_app()
   {
      add_all(toolbar, cx, HeaderButton::dm_element);
   }
   toolbar
}

/// Adds every plugin button of the channel header to `toolbar`, named by
/// `element`.
fn add_all(toolbar: *mut u8, cx: *mut c_void, element: fn(&HeaderButton) -> &'static str) {
   let buttons = drawn_at(Place::Channel);
   if buttons.is_empty() {
      return;
   }
   for button in &buttons {
      let _ = std::panic::catch_unwind(|| add(toolbar, button, element(button), cx));
   }
   crate::health::slot_drawn(phoenix_runtime::MountSlot::HeaderActions);
}

unsafe extern "C" fn members_detour(
   out: *mut u8,
   toolbar: *mut u8,
   captures: *mut c_void,
) -> *mut u8 {
   let members = *MEMBERS.wait();
   // SAFETY: forwards the builder's own arguments.
   let toolbar = unsafe { members(out, toolbar, captures) };
   if !toolbar.is_null() && READY.load(Ordering::Acquire) {
      // SAFETY: the builder just returned the toolbar's whole `Div`.
      unsafe { push(toolbar, Place::Channel) };
   }
   toolbar
}

unsafe extern "C" fn title_detour(out: *mut u8, group: *mut u8, captures: *mut c_void) -> *mut u8 {
   let help = *TITLE.wait();
   // SAFETY: forwards the builder's own arguments.
   let group = unsafe { help(out, group, captures) };
   if !group.is_null() && TITLE_READY.load(Ordering::Acquire) {
      // SAFETY: the builder just returned the group's whole `Div`.
      unsafe { push(group, Place::TitleBar) };
   }
   group
}

/// How far apart the title bar's buttons are.
const TITLE_STEP_PX: f32 = 36.0;

/// The width of `count` buttons in the title bar.
fn title_steps(count: usize) -> u64 {
   gpui::gpui_px(TITLE_STEP_PX * f32::from(u8::try_from(count).unwrap_or(u8::MAX)))
}

/// Pushes `place`'s buttons into `div`.
///
/// # Safety
///
/// `div` is a whole `Div` on the thread that draws.
unsafe fn push(div: *mut u8, place: Place) {
   let buttons = drawn_at(place);
   if buttons.is_empty() {
      return;
   }
   if place == Place::TitleBar {
      // Discord adds its bug report button to the group after this one, and the
      // web client has plugin buttons after all of Discord's, so they get room
      // of their own at the group's end.
      // SAFETY: the caller's.
      gpui::style_div(unsafe { &mut *div.cast() }, |s| {
         s.length(s.at.padding[1], title_steps(buttons.len()));
      });
   }
   let mut added = false;
   for (index, button) in buttons.iter().enumerate() {
      let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
         if let Some(mut cell) = drawn(button, place, button.element()) {
            if place == Place::TitleBar {
               gpui::style_div(&mut cell, |s| {
                  s.set(s.at.position, gpui::POSITION_ABSOLUTE);
                  s.length(s.at.inset[1], title_steps(buttons.len() - 1 - index));
               });
            }
            // SAFETY: the caller's.
            unsafe { gpui::push_into(div, cell) };
            added = true;
         }
      }));
   }
   if added {
      crate::health::slot_drawn(phoenix_runtime::MountSlot::HeaderActions);
   }
}

/// `icon` in `color` over the whole box of a button, there only while the
/// pointer is over it: an SVG takes no color from the box it is in.
fn tinted(
   icon: &'static str,
   icon_size: u64,
   size: u64,
   space: u64,
   element: &str,
   color: [f32; 4],
) -> Option<gpui::RawAnyElement> {
   if !gpui::supports_hover_style() {
      return None;
   }
   let mut over = gpui::raw_div()?;
   gpui::style_div(&mut over, |s| {
      s.set(s.at.position, gpui::POSITION_ABSOLUTE);
      s.lengths(&s.at.inset, gpui::gpui_px(0.0));
      s.lengths(&s.at.size, size);
      s.lengths(&s.at.padding, space);
      s.float(s.at.opacity, 0.0);
   });
   gpui::push_any(&mut over, &mut gpui::svg_any(icon, icon_size, color)?);
   let id = gpui::intern_str(&format!("{element}-hover"));
   gpui::hover_style(&mut over, id, |s| s.float(s.at.opacity, 1.0)).then(|| gpui::div_any(over))?
}

/// `button` as an icon in a box of its own, named `element`, with its label as
/// the tooltip.
fn drawn(button: &HeaderButton, place: Place, element: &'static str) -> Option<gpui::RawDiv> {
   let icon = match button.art {
      Some(art) => art,
      None => {
         gpui::intern_str(&format!(
            "icons/{}.svg",
            crate::context_menu::icon_name(button.icon)?
         ))
      },
   };
   let (size, icon_size, space, radius) = match place {
      Place::TitleBar => {
         (
            gpui::gpui_px(TITLE_BOX_PX),
            gpui::gpui_px(TITLE_ICON_PX),
            gpui::gpui_px((TITLE_BOX_PX - TITLE_ICON_PX) / 2.0),
            gpui::gpui_px(6.0),
         )
      },
      Place::Channel => {
         (
            gpui::zoomed(BOX_PX),
            gpui::zoomed(ICON_PX),
            gpui::zoomed((BOX_PX - ICON_PX) / 2.0),
            gpui::zoomed(8.0),
         )
      },
   };
   let colors = popout::Colors::now();
   let mut cell = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut cell, |s| {
      s.lengths(&s.at.size, size);
      s.lengths(&s.at.padding, space);
      s.lengths(&s.at.corner_radii, radius);
      s.float(s.at.flex_shrink, 0.0);
   });
   gpui::hover_background(&mut cell, element, colors.hover);
   // As Discord's while what they open is, without the tooltip over it.
   let open = crate::plugin_menu::open_under(button.id);
   let color = if open {
      popout::token("interactive-icon-active", colors.strong)
   } else {
      colors.icon
   };
   let mut plain = gpui::svg_any(icon, icon_size, color)?;
   gpui::push_any(&mut cell, &mut plain);
   if let Some((name, fallback)) = button.hover
      && let Some(mut over) = tinted(icon, icon_size, size, space, element, popout::token(name, fallback))
   {
      gpui::push_any(&mut cell, &mut over);
   }
   gpui::pointing(&mut cell);
   // Ids start at 1, so the data pointer is never null.
   modal::listen_mouse_down(
      &mut cell,
      ptr::without_provenance_mut(usize::try_from(button.id).ok()?),
      &PRESS_VTBL,
   );
   let mut tipped = popout::with_tip(cell, element, (!open).then_some(button.label.as_str()))?;
   let mut holder = gpui::raw_div()?;
   gpui::style_div(&mut holder, |s| s.float(s.at.flex_shrink, 0.0));
   gpui::push_any(&mut holder, &mut tipped);
   if place == Place::TitleBar && !block_behind(&mut holder) && cfg!(windows) {
      static SAID: std::sync::Once = std::sync::Once::new();
      SAID.call_once(|| log::warn!("header buttons: one in the title bar can't take clicks"));
      return None;
   }
   Some(holder)
}

/// Keeps the pointer from reaching what is behind `div`, GPUI's `occlude`.
/// What is inside `div` still takes it. False when the build's field for it
/// isn't known.
pub fn block_behind(div: &mut gpui::RawDiv) -> bool {
   let behavior = BEHAVIOR.load(Ordering::Acquire);
   let Some(interactivity) = modal::interactivity(div).filter(|_| behavior != 0) else {
      return false;
   };
   // SAFETY: `behavior` is the one byte `HitboxBehavior` `sigs` found inside
   // the live div's `Interactivity`, which has a variant of this value.
   unsafe { *interactivity.add(behavior) = BLOCK_MOUSE };
   true
}

/// A press on a drawn button. It is zero-sized, so the button's id rides in
/// its data pointer, which GPUI never reads or frees.
static NATIVE_PRESS_VTBL: RcFnVtbl = RcFnVtbl::zst(native_pressed as *const c_void);

/// A press on a button of Discord's own builder, whose click [`on_click`]
/// takes. Rust ABI like the `Fn::call` slot it fills, see
/// `modal::scrim_press`.
unsafe fn native_pressed(
   data: *const u8,
   event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase != modal::PHASE_BUBBLE || !modal::hovered(hitbox, window) {
         return;
      }
      let id = data as u64;
      // SAFETY: this listener's live hitbox.
      let fresh = unsafe { crate::plugin_menu::button_pressed(id, hitbox) };
      // SAFETY: GPUI hands listeners its live MouseDownEvent.
      let Some(mouse) = (unsafe { ContextButton::of(event) }) else {
         CLOSING.store(if fresh { 0 } else { id }, Ordering::Release);
         return;
      };
      let taken = fresh
         && surface::button_context(id, &ContextPress {
            place: ButtonPlace::Header,
            mouse,
            channel: None,
            message: None,
         });
      if taken {
         // SAFETY: GPUI hands mouse listeners the live `&mut App`.
         unsafe { modal::stop_propagation(app) };
      }
   });
}

static PRESS_VTBL: RcFnVtbl = RcFnVtbl::zst(pressed as *const c_void);

/// Rust ABI like the `Fn::call` slot it fills, see `modal::scrim_press`.
unsafe fn pressed(
   data: *const u8,
   event: *mut u8,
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
      let id = data as u64;
      // SAFETY: this listener's live hitbox.
      if !unsafe { crate::plugin_menu::button_pressed(id, hitbox) } {
         return;
      }
      // SAFETY: GPUI hands listeners its live MouseDownEvent.
      let Some(mouse) = (unsafe { ContextButton::of(event) }) else {
         let _ = worker().send(id);
         return;
      };
      // One no one takes does nothing, as on Discord's own buttons.
      surface::button_context(id, &ContextPress {
         place: ButtonPlace::Header,
         mouse,
         channel: None,
         message: None,
      });
   });
}

/// Builds `button` like the member list button and adds it to `toolbar`,
/// which `append` pushes into in place before moving it to a separate return
/// slot.
fn add(toolbar: *mut u8, button: &HeaderButton, element: &'static str, cx: *mut c_void) {
   let Some(append) = APPEND.get() else {
      return;
   };
   // Discord's builder draws only its own icons, and always gives its button a
   // tooltip, which would lie over the button's own open menu.
   if (button.art.is_some()
      || button.hover.is_some()
      || crate::plugin_menu::open_under(button.id))
      && gpui::layout().is_some_and(|gpui| gpui.div.size == TOOLBAR_SIZE.load(Ordering::Acquire))
      && let Some(cell) = drawn(button, Place::Channel, element)
   {
      // SAFETY: the live toolbar `append` just returned, as large as the whole
      // `Div` it is.
      unsafe { gpui::push_into(toolbar, cell) };
      return;
   }
   let on_click = ON_CLICK.load(Ordering::Acquire);
   let mut raw = Scratch::<{ layout::SCRATCH_CAP }>::zeroed();
   let mut out = Scratch::<{ layout::SCRATCH_CAP }>::zeroed();
   let mut tooltip = SharedString::from_str(&button.label);
   // SAFETY: Discord's builder with the member list button's argument
   // shapes; it moves `tooltip` into the button and writes at most the
   // decoded button size, which fits `raw`.
   unsafe {
      let id = element.as_ptr();
      let len = element.len();
      let icon = u32::from(button.icon);
      // Lit while its menu is open, as Discord's own are, where `drawn` can't
      // stand in for it.
      let lit = u8::from(crate::plugin_menu::open_under(button.id));
      if let Some(build) = SHORT_BUTTON.get() {
         build(raw.as_mut_ptr(), id, len, icon, &raw mut tooltip, lit, cx);
      } else if let Some(build) = BUTTON.get() {
         build(raw.as_mut_ptr(), id, len, icon, &raw mut tooltip, lit, 0, cx);
      } else {
         return;
      }
   }
   // `tooltip` now belongs to the button, which has no Drop of ours to run.
   // SAFETY: `on_click` is inside the decoded button, which `raw` holds.
   let handler = unsafe {
      raw.as_mut_ptr()
         .add(on_click)
         .cast::<usize>()
         .read_unaligned()
   };
   // Leave ownership with the native button if it already has a handler.
   if handler == 0
      && let Some(rc) = gpui::alloc_rc_u64(button.id)
   {
      raw.put(on_click, [rc as usize, ptr::from_ref(&CLICK_VTBL) as usize]);
   }
   // SAFETY: `toolbar` is the live toolbar Discord just returned, and `raw`
   // holds a whole button, which `append` moves out of.
   unsafe {
      append(out.as_mut_ptr(), toolbar, raw.as_mut_ptr());
      ptr::copy_nonoverlapping(
         out.as_mut_ptr(),
         toolbar,
         TOOLBAR_SIZE.load(Ordering::Acquire),
      );
   }
}

/// The `Fn::call` slot of the click handler, shaped like Cindercord's own
/// buttons' (`gpui::button_callback`).
unsafe extern "C" fn on_click(
   data: *const u64,
   _event: *const c_void,
   _window: *mut c_void,
   _app: *mut c_void,
) {
   if data.is_null() {
      return;
   }
   // SAFETY: `data` is the `u64` in the `RcBox` `add` made.
   let id = unsafe { data.read() };
   if CLOSING.swap(0, Ordering::AcqRel) != id {
      let _ = worker().send(id);
   }
}

fn worker() -> &'static mpsc::Sender<u64> {
   WORKER.get_or_init(|| {
      let (tx, rx) = mpsc::channel::<u64>();
      let _ = std::thread::Builder::new()
         .name("sunbird-header".to_owned())
         .spawn(move || {
            while let Ok(id) = rx.recv() {
               if id == crate::account_standing::BUTTON {
                  crate::account_standing::pressed();
               } else if id & phoenix_runtime::wasm::OWNED != 0 {
                  phoenix_runtime::wasm_button_pressed(id);
               } else if let Some(engine) = phoenix_runtime::engine() {
                  crate::js::ui::press_header_button(&engine, id);
               }
            }
         });
      tx
   })
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn equicords_title_bar_buttons_go_in_the_title_bar() {
      assert_eq!(place_of("message-logger"), (Place::TitleBar, 0));
      assert_eq!(place_of("equicord-toolbox").0, Place::TitleBar);
      assert_eq!(place_of("collapse-channels"), (Place::Channel, 0));
   }

   #[test]
   fn a_button_whose_place_is_missing_goes_to_the_other() {
      assert_eq!(at(Place::TitleBar, true, true), Place::TitleBar);
      assert_eq!(at(Place::TitleBar, false, true), Place::Channel);
      assert_eq!(at(Place::Channel, true, true), Place::Channel);
      assert_eq!(at(Place::Channel, true, false), Place::TitleBar);
   }
}
