//! The message context menu's quick reaction row at a plugin's count, for the
//! `menu-quick-reactions-N` tweak
//! ([`phoenix_sigs::locate::menu_quick_reactions`]).
//!
//! Rewrites the count of the row's `take`, as [`crate::reactions`] does for
//! the hover bar. The newest hold's count is the one the row shows, and
//! Discord's count comes back when the last hold drops.

use std::sync::{
   Mutex,
   OnceLock,
   PoisonError,
};

use phoenix_sigs::{
   index::Isa,
   locate::{
      menu_quick_reactions::{
         self,
         SHIPPED,
      },
      reactions,
   },
};

/// The most reactions the row takes, as many as the original's grid.
pub const MOST: u8 = 42;

/// The address of the take's count, once this build's row was found.
static TAKE: OnceLock<usize> = OnceLock::new();
/// The counts held, oldest first.
static COUNTS: Mutex<Vec<u8>> = Mutex::new(Vec::new());

/// Finds this build's row, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   match crate::located::get("menu_quick_reactions::menu_take", || {
      menu_quick_reactions::menu_take(ix)
   }) {
      Ok(at) => {
         log::info!("menu quick reactions: take count @ {at:#x}");
         let _ = TAKE.set(at);
      },
      Err(err) => log::warn!("menu quick reactions: {err}, the row keeps {SHIPPED}"),
   }
}

/// Takes a hold showing `count` reactions. False when this build's row was
/// not found or its count could not be written.
pub fn acquire(count: u8) -> bool {
   if TAKE.get().is_none() || !(1..=MOST).contains(&count) {
      return false;
   }
   let mut counts = COUNTS.lock().unwrap_or_else(PoisonError::into_inner);
   if !write(count) {
      return false;
   }
   counts.push(count);
   true
}

/// Drops one hold of `count`, showing the newest remaining hold's count or
/// Discord's.
pub fn release(count: u8) {
   let mut counts = COUNTS.lock().unwrap_or_else(PoisonError::into_inner);
   let Some(at) = counts.iter().rposition(|&held| held == count) else {
      return;
   };
   counts.remove(at);
   // Held through the write, so an acquire cannot write in between.
   write(counts.last().copied().unwrap_or(SHIPPED));
}

/// Writes `count` into the take. False when it was not found, no longer holds
/// a count, or is not writable.
fn write(count: u8) -> bool {
   let (Some(&at), Some(state)) = (TAKE.get(), phoenix_runtime::state()) else {
      return false;
   };
   // The address can come from the locator cache, so check it still holds a
   // count this module could have written.
   let code = state
      .image
      .read(at, 4)
      .and_then(|code| <[u8; 4]>::try_from(code).ok());
   let held = code.and_then(|code| reactions::count(Isa::HOST, code));
   let (Some(code), Some(held)) = (code, held.filter(|held| (1..=MOST).contains(held))) else {
      log::error!("menu quick reactions: {at:#x} no longer holds a take count");
      return false;
   };
   if held == count {
      return true;
   }
   // SAFETY: the four bytes at `at` are the store's `imm32` (checked above),
   // and old and new counts differ only in its low byte, so a thread running
   // the store sees either whole count.
   match unsafe {
      state
         .image
         .write_code(at, &reactions::with_count(Isa::HOST, code, count))
   } {
      Ok(()) => true,
      Err(err) => {
         log::error!("menu quick reactions: {err}");
         false
      },
   }
}
