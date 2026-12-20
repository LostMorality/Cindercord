//! A profile's row of role pills: a press on a pill fires `pressed` with
//! `what: "role"`, as one on a role's heading in the member list does on
//! Windows x86-64, and the plugins' `buttons` with `place: "roles"` draw as
//! small squares right after the last pill.
//!
//! [`phoenix_sigs::locate::profile_roles::role_list`] finds both builders.

use std::{
   ffi::c_void,
   sync::OnceLock,
};

use phoenix_hook::image::Image;

use crate::{
   component::Components,
   gpui::{
      self,
      RawAnyElement,
      RawDiv,
      RcFnVtbl,
   },
};

/// `(cx, _, &role, flag, u32, ptr) -> node`, one pill.
type PillFn = unsafe extern "C" fn(usize, usize, *const u64, usize, usize, usize) -> usize;
/// `(node, iter) -> node`, every pill added to the row.
type PillsFn = unsafe extern "C" fn(usize, usize) -> usize;

/// `(group ptr, group len, name, count, ..) -> node`, a member list heading.
#[cfg(all(windows, target_arch = "x86_64"))]
type HeadingFn = unsafe extern "C" fn(
   *const u8,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
) -> usize;

static PILL: OnceLock<PillFn> = OnceLock::new();
static PILLS: OnceLock<PillsFn> = OnceLock::new();
#[cfg(all(windows, target_arch = "x86_64"))]
static HEADING: OnceLock<HeadingFn> = OnceLock::new();
static COMPONENTS: OnceLock<Components> = OnceLock::new();

static COVER_VTBL: RcFnVtbl = crate::component::vtable(draw_cover);
#[cfg(all(windows, target_arch = "x86_64"))]
static HEADING_VTBL: RcFnVtbl = crate::component::vtable(draw_heading_cover);
static BUTTONS_VTBL: RcFnVtbl = crate::component::vtable(draw_buttons);
static ROLE_VTBL: RcFnVtbl = RcFnVtbl::zst(role_press as *const c_void);
#[cfg(all(windows, target_arch = "x86_64"))]
static HEADING_PRESS_VTBL: RcFnVtbl = RcFnVtbl::zst(heading_press as *const c_void);

pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = crate::located::get("profile_roles::role_list", || {
      phoenix_sigs::locate::profile_roles::role_list(ix)
   });
   let (list, components) = match found.and_then(|list| Ok((list, Components::locate(ix)?))) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("profile role pills: {err}");
         return;
      },
   };
   let _ = COMPONENTS.set(components);
   // SAFETY: both run before Discord's threads, and the detours take what the
   // locator read off the builders.
   unsafe {
      if let Some(original) = crate::hook::<PillFn>(
         image,
         list.pill,
         pill as *const () as usize,
         "profile role pill",
      ) {
         let _ = PILL.set(original);
      }
      if let Some(original) = crate::hook::<PillsFn>(
         image,
         list.pills,
         pills as *const () as usize,
         "profile role row",
      ) {
         let _ = PILLS.set(original);
      }
   }
   #[cfg(all(windows, target_arch = "x86_64"))]
   install_heading(image, ix);
}

#[cfg(all(windows, target_arch = "x86_64"))]
fn install_heading(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = crate::located::get("profile_roles::group_header", || {
      phoenix_sigs::locate::profile_roles::group_header(ix)
   });
   match found {
      // SAFETY: before Discord's threads, and the detour passes on every
      // argument its three callers give it.
      Ok(target) => unsafe {
         if let Some(original) = crate::hook::<HeadingFn>(
            image,
            target,
            heading as *const () as usize,
            "member group heading",
         ) {
            let _ = HEADING.set(original);
         }
      },
      Err(err) => log::warn!("member group heading: {err}"),
   }
}

/// A role's heading with the press cover. The groups of people without a
/// hoisted role, `online` and `offline`, are no role's.
#[cfg(all(windows, target_arch = "x86_64"))]
#[expect(
   clippy::many_single_char_names,
   reason = "the builder's arguments, passed on untouched"
)]
unsafe extern "C" fn heading(
   group: *const u8,
   len: usize,
   name: usize,
   count: usize,
   a: usize,
   b: usize,
   c: usize,
   d: usize,
   e: usize,
   f: usize,
   g: usize,
   h: usize,
) -> usize {
   let role = if group.is_null() || !(17..=20).contains(&len) {
      None
   } else {
      // SAFETY: the group's id, a live `&str`.
      let id = unsafe { std::slice::from_raw_parts(group, len) };
      std::str::from_utf8(id)
         .ok()
         .and_then(|id| id.parse::<u64>().ok())
   };
   let original = *HEADING.wait();
   // SAFETY: the original with Discord's own arguments.
   let node = unsafe { original(group, len, name, count, a, b, c, d, e, f, g, h) };
   match role {
      Some(role) if crate::profile::takes_presses() && crate::modal::can_listen() => {
         push(
            node,
            &format!("sunbird-role-heading-{role}"),
            role,
            &HEADING_VTBL,
         )
      },
      _ => node,
   }
}

unsafe extern "C" fn pill(
   cx: usize,
   second: usize,
   role: *const u64,
   flag: usize,
   fifth: usize,
   sixth: usize,
) -> usize {
   // SAFETY: a role starts with its ID, read before the builder may move it.
   let id = if role.is_null() {
      0
   } else {
      unsafe { role.read_unaligned() }
   };
   // Hooked just before `PILL` is set, all before Discord runs.
   let original = *PILL.wait();
   // SAFETY: the original with Discord's own arguments.
   let node = unsafe { original(cx, second, role, flag, fifth, sixth) };
   if id == 0 || !crate::profile::takes_presses() || !crate::modal::can_listen() {
      return node;
   }
   push(node, &format!("sunbird-role-{id}"), id, &COVER_VTBL)
}

unsafe extern "C" fn pills(node: usize, roles: usize) -> usize {
   let original = *PILLS.wait();
   // SAFETY: the original with Discord's own arguments.
   let node = unsafe { original(node, roles) };
   let user = crate::profile::rendering();
   if !crate::profile::has_buttons() {
      return node;
   }
   push(
      node,
      &format!("sunbird-role-buttons-{user}"),
      user,
      &BUTTONS_VTBL,
   )
}

fn push(node: usize, key: &str, payload: u64, vtbl: &'static RcFnVtbl) -> usize {
   let Some(components) = COMPONENTS.get() else {
      return node;
   };
   std::panic::catch_unwind(|| {
      // SAFETY: the node Discord's builder just handed back, on the render
      // thread, which gets the returned one in its place.
      unsafe { components.push(node, key, payload, vtbl) }
   })
   .unwrap_or(node)
}

/// Fills `out` with what `build` makes of the closure's number, or nothing.
unsafe fn draw(
   out: *mut RawAnyElement,
   slot: *const u64,
   app: usize,
   build: impl Fn(u64) -> Option<RawDiv> + std::panic::RefUnwindSafe,
) -> *mut RawAnyElement {
   let element = std::panic::catch_unwind(|| {
      // SAFETY: the closure holds the number `push` gave it.
      let payload = unsafe { slot.read() };
      gpui::with_app(app as *mut c_void, || build(payload)).and_then(gpui::div_any)
   })
   .ok()
   .flatten();
   if let Some(element) = element.or_else(|| gpui::div_any(gpui::raw_div()?)) {
      // SAFETY: `out` is the closure's uninitialised return slot.
      unsafe { out.write(element) };
   }
   out
}

unsafe extern "C" fn draw_cover(
   out: *mut RawAnyElement,
   slot: *const u64,
   _window: usize,
   app: usize,
) -> *mut RawAnyElement {
   // SAFETY: GPUI calls the closure with its slot and a return slot.
   unsafe { draw(out, slot, app, |role| cover(role, &ROLE_VTBL)) }
}

#[cfg(all(windows, target_arch = "x86_64"))]
unsafe extern "C" fn draw_heading_cover(
   out: *mut RawAnyElement,
   slot: *const u64,
   _window: usize,
   app: usize,
) -> *mut RawAnyElement {
   // SAFETY: as above.
   unsafe { draw(out, slot, app, |role| cover(role, &HEADING_PRESS_VTBL)) }
}

unsafe extern "C" fn draw_buttons(
   out: *mut RawAnyElement,
   slot: *const u64,
   _window: usize,
   app: usize,
) -> *mut RawAnyElement {
   // SAFETY: as above.
   unsafe { draw(out, slot, app, crate::profile::role_buttons) }
}

/// An unseen sheet over the whole pill or heading which gives `press` the
/// press.
fn cover(role: u64, press: &'static RcFnVtbl) -> Option<RawDiv> {
   let mut sheet = gpui::raw_div()?;
   gpui::style_div(&mut sheet, |s| {
      s.set(s.at.position, gpui::POSITION_ABSOLUTE);
      s.lengths(&s.at.inset, gpui::gpui_px(0.0));
   });
   gpui::pointing(&mut sheet);
   let role = std::ptr::without_provenance_mut::<u8>(usize::try_from(role).ok()?);
   crate::modal::listen_mouse_down(&mut sheet, role, press);
   Some(sheet)
}

/// Tells the plugins a role was pressed. `data` is its ID. A right press is
/// Discord's, for its own menu.
///
/// # Safety
/// Called by GPUI with the Rust ABI of a mouse-down listener.
unsafe fn role_press(
   data: *const u8,
   event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   _app: *mut u8,
) {
   // SAFETY: the caller's contract.
   unsafe {
      press(
         data,
         event,
         phase,
         hitbox,
         window,
         crate::profile::shown().unwrap_or(0),
      );
   }
}

/// [`role_press`] on a member list heading, which is on nobody's profile.
///
/// # Safety
/// As [`role_press`].
#[cfg(all(windows, target_arch = "x86_64"))]
unsafe fn heading_press(
   data: *const u8,
   event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   _app: *mut u8,
) {
   // SAFETY: the caller's contract.
   unsafe { press(data, event, phase, hitbox, window, 0) }
}

/// # Safety
/// As [`role_press`], on `user`'s profile or the member list when 0.
unsafe fn press(
   data: *const u8,
   event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   user: u64,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase != crate::modal::PHASE_BUBBLE
         || !crate::modal::hovered(hitbox, window)
         || !crate::double_click::primary_press(event.cast())
      {
         return;
      }
      // SAFETY: GPUI's live hitbox.
      if unsafe { crate::popout::pressed_at(hitbox, user) } {
         crate::profile::emit_pressed("role", &data.addr().to_string(), user);
      }
   });
}
