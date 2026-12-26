//! The `overflow-rows` a plugin adds to the More menu of a profile.
//!
//! Discord builds that menu while it draws the profile, in a function that is
//! not told whose it is, so the detour on each function around it keeps the
//! user for the one inside. The rows are items of the server menu's type,
//! whose id carries a press [`crate::profile`] keeps, and the detours on the
//! menu's click handlers look for it there.

use std::{
   cell::Cell,
   ffi::c_void,
   panic::{
      AssertUnwindSafe,
      catch_unwind,
   },
   sync::OnceLock,
};

use phoenix_hook::image::Image;
use phoenix_sigs::locate::{
   menu::{
      ITEM_DANGER,
      ItemMenu,
      ItemStyle,
   },
   profile_menu::ProfileUser,
};

use super::{
   ItemRows,
   ItemSelectFn,
   MenuRows,
   ROWS_ITEMS,
   RawMenuVec,
   Rows as _,
   holds_menu,
   item_token,
   look,
   new_item,
};
use crate::{
   gpui,
   members::MIN_SNOWFLAKE,
   profile,
};

/// Every detour passes on this many arguments, the return slot included,
/// which `sigs` checked covers each function on this architecture.
type WrapFn = unsafe extern "C" fn(
   *mut c_void,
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
) -> *mut c_void;
type ClickFn = unsafe extern "C" fn(*const c_void, *const u8, *mut c_void, usize);

static WRAPS: [OnceLock<WrapFn>; 2] = [const { OnceLock::new() }; 2];
static BUILD: OnceLock<WrapFn> = OnceLock::new();
static SELECT: OnceLock<(ItemSelectFn, usize)> = OnceLock::new();
static CLICK: OnceLock<ClickFn> = OnceLock::new();
static USER: OnceLock<ProfileUser> = OnceLock::new();
static ROWS: OnceLock<ItemRows> = OnceLock::new();

thread_local! {
   /// Whose menu is being built on this thread, 0 outside of one.
   static MENU_OF: Cell<u64> = const { Cell::new(0) };
   /// How many builders are running on this thread: one builds a part of the
   /// menu inside the one that builds it all, which alone gets the rows.
   static BUILDING: Cell<u32> = const { Cell::new(0) };
}

/// Whether the More menu takes rows on this build.
pub fn hooked() -> bool {
   BUILD.get().is_some()
}

/// Hooks the More menu. It needs the item type of the server's right-click
/// menu, so this runs after [`super::install`].
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let Some(rows) = ROWS_ITEMS.iter().find_map(OnceLock::get) else {
      log::warn!("profile menu: the server menu's items are not located, no plugin rows in it");
      return;
   };
   let found = match crate::located::PROFILE_MENU.get(ix) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("profile menu: {err}, no plugin rows in it");
         return;
      },
   };
   let _ = USER.set(found.user);
   let _ = ROWS.set(ItemRows {
      menu:         ItemMenu {
         style: ItemStyle {
            submenu: None,
            ..rows.menu.style
         },
         ..rows.menu
      },
      align:        rows.align,
      label_offset: rows.label_offset,
      icons:        false,
   });
   let wraps = [
      wrap_detour::<0> as *const () as usize,
      wrap_detour::<1> as *const () as usize,
   ];
   // The builder comes last: without the handlers its rows would do nothing,
   // and without a function around it nobody's name is known.
   // SAFETY: runs from `prepare` before Discord threads execute; `sigs`
   // checked each function takes no more than its detour passes on.
   unsafe {
      let Some(select) = crate::hook_sret::<ItemSelectFn>(
         image,
         found.select,
         select_detour as *const () as usize,
         "profile menu: click",
      ) else {
         return;
      };
      let _ = SELECT.set((select, usize::try_from(found.action_tag).unwrap_or_default()));
      if let Some(click) = found.click {
         let Some(click) = crate::hook::<ClickFn>(
            image,
            click,
            click_detour as *const () as usize,
            "profile menu: rebuilt profile's click",
         ) else {
            return;
         };
         let _ = CLICK.set(click);
      }
      for ((&wrap, detour), slot) in found.wraps.iter().zip(wraps).zip(&WRAPS) {
         let Some(original) =
            crate::hook_sret::<WrapFn>(image, wrap, detour, "profile menu: menu")
         else {
            return;
         };
         let _ = slot.set(original);
      }
      if let Some(build) = crate::hook_sret::<WrapFn>(
         image,
         found.build,
         build_detour as *const () as usize,
         "profile menu: rows",
      ) {
         let _ = BUILD.set(build);
         log::info!(
            "profile menu: rows @ {:#x}, drawn by {:#x?}",
            found.build,
            found.wraps
         );
      }
   }
}

/// The user `arg` hands a wrapper, by value or in the struct it points to.
///
/// # Safety
///
/// `arg` is the wrapper's second argument in the form `form` names.
unsafe fn user_of(form: ProfileUser, arg: usize) -> Option<u64> {
   /// `(Option<u64>, u64)`: the server, tag first, then the user.
   const USER: usize = 0x10;
   let user = match form {
      ProfileUser::Value => arg as u64,
      ProfileUser::Behind => {
         let at = std::ptr::with_exposed_provenance::<u64>(arg.checked_add(USER)?);
         if arg < 0x1_0000 || !at.is_aligned() {
            return None;
         }
         // SAFETY: the caller's guarantee: `sigs` saw the wrapper read an id
         // there through this argument.
         unsafe { at.read() }
      },
   };
   (user >= MIN_SNOWFLAKE).then_some(user)
}

unsafe extern "C" fn wrap_detour<const SLOT: usize>(
   out: *mut c_void,
   a1: usize,
   a2: usize,
   a3: usize,
   a4: usize,
   a5: usize,
   a6: usize,
   a7: usize,
   a8: usize,
   a9: usize,
   a10: usize,
   a11: usize,
) -> *mut c_void {
   // The jump is written just before the slot is set, all before Discord runs.
   let original = *WRAPS[SLOT].wait();
   let user = USER
      .get()
      // SAFETY: Discord's own second argument, in the located form.
      .and_then(|&form| unsafe { user_of(form, a2) })
      .unwrap_or(0);
   let before = MENU_OF.with(|cell| cell.replace(user));
   // SAFETY: forwards every argument to Discord's function.
   let returned = unsafe { original(out, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11) };
   MENU_OF.with(|cell| cell.set(before));
   returned
}

unsafe extern "C" fn build_detour(
   out: *mut c_void,
   a1: usize,
   a2: usize,
   a3: usize,
   a4: usize,
   a5: usize,
   a6: usize,
   a7: usize,
   a8: usize,
   a9: usize,
   a10: usize,
   a11: usize,
) -> *mut c_void {
   let original = *BUILD.wait();
   let depth = BUILDING.with(|cell| cell.replace(cell.get() + 1));
   // SAFETY: forwards every argument to Discord's function.
   let returned = unsafe { original(out, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11) };
   BUILDING.with(|cell| cell.set(depth));
   let user = MENU_OF.with(Cell::get);
   if user != 0 && depth == 0 {
      let _ = catch_unwind(AssertUnwindSafe(|| add(out.cast(), user)));
   }
   returned
}

/// Appends the plugins' rows for `user`, under a separator of their own.
fn add(vec: *mut RawMenuVec, user: u64) {
   let (rows, Some(kind)) = (profile::overflow_rows(user), ROWS.get()) else {
      return;
   };
   if rows.is_empty() || !holds_menu(vec, kind.menu.size) {
      return;
   }
   let menu = MenuRows::Items(kind);
   // SAFETY: `vec` is the live `Vec` the builder filled.
   let held = unsafe { (*vec).len };
   if held > 0 && menu.last_separator(vec) != Some(held - 1) {
      menu.push_separator(vec);
   }
   for row in rows {
      let mut item = new_item(&kind.menu, row.press, &row.label);
      if let Some(at) = kind.menu.style.color
         && row.danger
      {
         item.put(at, ITEM_DANGER);
      }
      if let Some(at) = kind.menu.style.icon
         && let Some(icon) = look(row.icon.as_deref(), row.color)
      {
         item.put(at, icon);
      }
      // SAFETY: `push` moves one item, which fits `item`, into the live `Vec`.
      unsafe { kind.pusher().push(vec.cast(), item.as_mut_ptr()) };
   }
}

unsafe extern "C" fn select_detour(
   out: *mut [usize; 3],
   handler: *const c_void,
   id: *const u8,
   a3: usize,
   s0: u64,
   s1: u64,
   s2: u64,
   s3: u64,
) -> *mut [usize; 3] {
   let &(select, tag) = SELECT.wait();
   // SAFETY: Discord passes the clicked row's id.
   let ours = unsafe { item_token(id) }.filter(|&token| profile::holds_overflow(token));
   if let Some(token) = ours
      && let Some(rc) = gpui::alloc_rc_u64(token)
   {
      // SAFETY: `out` is the handler's return slot, which holds the tag and an
      // `Rc<dyn Fn>`.
      unsafe { out.write([tag, rc as usize, profile::press_vtable() as usize]) };
      return out;
   }
   // SAFETY: forwards every argument to Discord's handler.
   unsafe { select(out, handler, id, a3, s0, s1, s2, s3) }
}

unsafe extern "C" fn click_detour(
   handler: *const c_void,
   id: *const u8,
   cx: *mut c_void,
   a3: usize,
) {
   // SAFETY: Discord passes the clicked row's id.
   if unsafe { item_token(id) }.is_some_and(profile::press) {
      return;
   }
   if let Some(&click) = CLICK.get() {
      // SAFETY: forwards every argument to Discord's handler.
      unsafe { click(handler, id, cx, a3) };
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn the_user_is_read_in_either_form() {
      let user = 175_928_847_299_117_063_u64;
      let owner = [1u64, 41_771_983_423_143_937, user, 0];
      // SAFETY: `owner` is live and laid out as the wrapper's struct.
      unsafe {
         assert_eq!(user_of(ProfileUser::Behind, owner.as_ptr().expose_provenance()), Some(user));
         assert_eq!(user_of(ProfileUser::Behind, 0), None);
         assert_eq!(user_of(ProfileUser::Behind, 7), None);
         assert_eq!(user_of(ProfileUser::Behind, usize::MAX), None);
         assert_eq!(
            user_of(ProfileUser::Value, usize::try_from(user).expect("64-bit")),
            Some(user)
         );
         assert_eq!(user_of(ProfileUser::Value, 3), None);
      }
   }
}
