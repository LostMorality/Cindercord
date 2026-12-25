//! Collapsed categories show none of their channels and threads. For the
//! `hide-collapsed-channels` tweak
//! ([`phoenix_sigs::locate::channel_rows`]).
//!
//! The channel list keeps a category's rows at or above a threshold, which for
//! a collapsed one still lets unread and open channels through. The hook sits
//! on the call that filters them: while held, a collapsed category's threshold
//! is above every row.

use std::{
   ffi::c_void,
   ptr,
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
};

use phoenix_sigs::locate::channel_rows;

/// `fn(&mut list, &mut rows)`, which moves the rows it keeps into the list.
type KeepRowsFn = unsafe extern "C" fn(*mut c_void, *mut *const u8) -> *mut c_void;

/// The threshold Discord gives a collapsed category.
const COLLAPSED: u8 = 2;
/// The word of the rows that points at their threshold.
const THRESHOLD: usize = channel_rows::THRESHOLD / size_of::<usize>();
/// Above every row's level.
static NONE: u8 = 3;

static KEEP_ROWS: OnceLock<KeepRowsFn> = OnceLock::new();
static READY: AtomicBool = AtomicBool::new(false);
static ON: AtomicBool = AtomicBool::new(false);
/// Plugins holding the tweak.
static HOLDERS: Mutex<usize> = Mutex::new(0);

/// Hooks this build's row filter, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   let site = match crate::located::get("channel_rows::filter_call", || {
      channel_rows::filter_call(ix)
   }) {
      Ok(site) => site,
      Err(err) => {
         log::warn!("collapsed categories: {err}");
         return;
      },
   };
   let image = match phoenix_runtime::target() {
      Ok(image) => image,
      Err(err) => {
         log::warn!("collapsed categories: {err}");
         return;
      },
   };
   let detour = keep_rows_detour as *const () as usize;
   // SAFETY: runs before Discord's threads; `detour` has the filter's ABI.
   let Some(keep_rows) =
      (unsafe { crate::hook_call::<KeepRowsFn>(&image, site, detour, "collapsed categories") })
   else {
      return;
   };
   let _ = KEEP_ROWS.set(keep_rows);
   READY.store(true, Ordering::Release);
   log::info!("collapsed categories: hooked the row filter @ {site:#x}");
}

/// Takes a hold. False when this build's filter was not hooked.
pub fn acquire() -> bool {
   if !READY.load(Ordering::Acquire) {
      return false;
   }
   let mut holders = HOLDERS.lock().unwrap_or_else(PoisonError::into_inner);
   *holders += 1;
   ON.store(true, Ordering::Release);
   // Held through the store, so a release cannot turn it off in between.
   drop(holders);
   true
}

/// Drops a hold [`acquire`] took, showing unread channels again after the last.
pub fn release() {
   let mut holders = HOLDERS.lock().unwrap_or_else(PoisonError::into_inner);
   if *holders == 0 {
      return;
   }
   *holders -= 1;
   if *holders == 0 {
      ON.store(false, Ordering::Release);
   }
   drop(holders);
}

/// The filter, with a collapsed category's threshold raised while held.
unsafe extern "C" fn keep_rows_detour(list: *mut c_void, rows: *mut *const u8) -> *mut c_void {
   let keep_rows = *KEEP_ROWS.wait();
   if ON.load(Ordering::Acquire) {
      // SAFETY: `channel_rows::filter_call` checked that the pass stores the
      // threshold's address in the rows it hands over.
      unsafe { hide_collapsed(rows) };
   }
   // SAFETY: forwards to Discord's filter with its arguments.
   unsafe { keep_rows(list, rows) }
}

/// Points `rows` at [`NONE`] when its category is collapsed.
///
/// # Safety
///
/// `rows` holds the address of a live threshold at word [`THRESHOLD`].
unsafe fn hide_collapsed(rows: *mut *const u8) {
   // SAFETY: the caller's.
   unsafe {
      let slot = rows.add(THRESHOLD);
      if **slot == COLLAPSED {
         *slot = ptr::from_ref(&NONE);
      }
   }
}

#[cfg(test)]
mod tests {
   use std::ptr;

   use super::{
      NONE,
      THRESHOLD,
      hide_collapsed,
   };

   fn threshold_after(threshold: u8) -> u8 {
      let mut rows = [ptr::null::<u8>(); THRESHOLD + 1];
      rows[THRESHOLD] = &raw const threshold;
      // SAFETY: `rows` holds the address of `threshold` where the pass puts it.
      unsafe {
         hide_collapsed(rows.as_mut_ptr());
         *rows[THRESHOLD]
      }
   }

   #[test]
   fn only_a_collapsed_category_loses_its_rows() {
      assert_eq!(threshold_after(1), 1);
      assert_eq!(threshold_after(2), NONE);
   }
}
