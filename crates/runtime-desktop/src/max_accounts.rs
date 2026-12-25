//! How many accounts Discord saves, for the `max-accounts-N` tweak
//! ([`phoenix_sigs::locate::max_accounts`]).
//!
//! Three numbers say when another account may be added, and the newest hold's
//! count goes into them. A fourth cuts the saved list at every login, and the
//! logins it cuts off are deleted for good. That cut never comes back once a
//! plugin raised the limit: without the plugin, Discord only stops offering
//! to add accounts past its own 5. A file in the Cindercord home keeps the cut
//! out on later starts too, with the plugin off or in safe mode.

use std::{
   path::{
      Path,
      PathBuf,
   },
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
   },
};

use phoenix_hook::image::Image;
use phoenix_sigs::{
   index::Isa,
   locate::max_accounts::{
      self,
      MaxAccounts,
      SHIPPED,
      compared,
      noted,
      with_compared,
      with_noted,
   },
};

/// Exists once a plugin raised the limit here.
const KEEP_FILE: &str = "keep-saved-accounts";
/// The highest number a compare takes on every system.
const HIGHEST: u32 = 127;

struct Found {
   sites: MaxAccounts,
   keep:  PathBuf,
}

static FOUND: OnceLock<Found> = OnceLock::new();
/// The counts held, oldest first, 0 for no limit.
static HELD: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// Finds this build's limits, from [`crate::prepare`], and keeps every login
/// in the list where a plugin once raised them.
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>, home: &Path) {
   let sites = crate::located::get("max_accounts::max_accounts", || {
      max_accounts::max_accounts(ix)
   });
   // After the search, which looks for the compare as Discord ships it, and
   // also where the other places were not found.
   keep_logins(image, ix, home);
   let sites = match sites {
      Ok(sites) => sites,
      Err(err) => {
         log::warn!("saved accounts: {err}, Discord keeps its limit of {SHIPPED}");
         return;
      },
   };
   if sites.note.is_none() {
      log::info!("saved accounts: the note about the limit keeps naming {SHIPPED}");
   }
   let _ = FOUND.set(Found {
      sites,
      keep: home.join(KEEP_FILE),
   });
}

/// Keeps the logins a plugin once let Discord save, also on a start without
/// plugins.
pub fn keep_logins(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>, home: &Path) {
   if !home.join(KEEP_FILE).exists() {
      return;
   }
   match crate::located::get("max_accounts::split", || max_accounts::split(ix)) {
      Ok(split) => {
         never_cut(image, split);
      },
      Err(err) => log::warn!("saved accounts: {err}, a login may drop those past {SHIPPED}"),
   }
}

/// Takes the cut at `split` out of the saved list. True once it is out.
fn never_cut(image: &Image<'static>, split: usize) -> bool {
   write_compare(image, split, u64::from(SHIPPED), None)
}

/// Takes a hold letting Discord save `count` accounts, 0 for any number.
/// False when this build's limits were not found or could not be written.
pub fn acquire(count: u32) -> bool {
   let (Some(found), Some(state)) = (FOUND.get(), phoenix_runtime::state()) else {
      return false;
   };
   // The file first: with it missing, a later start would cut the list.
   if let Err(err) = std::fs::write(&found.keep, "") {
      log::error!(
         "saved accounts: {}: {err}, leaving the limit at {SHIPPED}",
         found.keep.display()
      );
      return false;
   }
   if !never_cut(&state.image, found.sites.split) {
      return false;
   }
   let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
   let now = newest(&held);
   let written = write(&state.image, &found.sites, now, limit(count));
   if written {
      held.push(count);
   }
   drop(held);
   written
}

/// Drops one hold [`acquire`] took for `count`. The list stays uncut.
pub fn release(count: u32) {
   let (Some(found), Some(state)) = (FOUND.get(), phoenix_runtime::state()) else {
      return;
   };
   let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
   let Some(at) = held.iter().rposition(|&other| other == count) else {
      return;
   };
   let now = newest(&held);
   held.remove(at);
   let next = newest(&held);
   write(&state.image, &found.sites, now, next);
   // Held through the write, so an acquire cannot write in between.
   drop(held);
}

/// What the newest hold allows, or Discord's own limit without one.
fn newest(held: &[u32]) -> Option<u8> {
   held.last().copied().map_or(Some(SHIPPED), limit)
}

/// The number the compares take for `count`, `None` for no limit, which a
/// count past the highest one they hold comes to as well.
fn limit(count: u32) -> Option<u8> {
   u8::try_from(count)
      .ok()
      .filter(|_| (1..=HIGHEST).contains(&count))
}

/// Writes `limit` over `now` in the compares, or leaves them all at `now`,
/// and names it in the note.
fn write(image: &Image<'static>, sites: &MaxAccounts, now: Option<u8>, limit: Option<u8>) -> bool {
   let below = |limit: Option<u8>| limit.map(|limit| limit - 1);
   let compares = [
      (sites.check[0], now, limit),
      (sites.check[1], now, limit),
      (sites.clear, below(now), below(limit)),
   ];
   for (done, &(at, from, to)) in compares.iter().enumerate() {
      if write_compare(image, at, held(from), to) {
         continue;
      }
      for &(at, from, to) in &compares[..done] {
         write_compare(image, at, held(to), from);
      }
      return false;
   }
   if let (Some(at), Some(limit)) = (sites.note, limit) {
      note(image, at, limit);
   }
   true
}

/// What [`compared`] reads where [`with_compared`] wrote `limit`.
fn held(limit: Option<u8>) -> u64 {
   let word = with_compared(Isa::HOST, cmp_code(), limit);
   compared(Isa::HOST, word).unwrap_or_default()
}

/// Any compare's bytes, to put a number in.
const fn cmp_code() -> [u8; 4] {
   if crate::X86_CODE {
      [0; 4]
   } else {
      // `cmp x0, #0`.
      0xF100_001F_u32.to_le_bytes()
   }
}

/// Puts `limit` in the compare at `at`, which has to hold `from` or already
/// `limit`.
fn write_compare(image: &Image<'static>, at: usize, from: u64, limit: Option<u8>) -> bool {
   let code = image
      .read(at, 4)
      .and_then(|code| <[u8; 4]>::try_from(code).ok());
   let (Some(code), Some(now)) = (code, code.and_then(|code| compared(Isa::HOST, code))) else {
      log::error!("saved accounts: no compare at {at:#x}");
      return false;
   };
   if now == held(limit) {
      return true;
   }
   if now != from {
      log::error!("saved accounts: {at:#x} compares with {now}, not {from}");
      return false;
   }
   let new = with_compared(Isa::HOST, code, limit);
   // An x86 compare ends with its number, so the rest is the code after it.
   let new = if crate::X86_CODE { &new[..1] } else { &new[..] };
   // SAFETY: the number is one byte, or one aligned arm64 instruction, so a
   // thread running the compare sees either whole number.
   match unsafe { image.write_code(at, new) } {
      Ok(()) => true,
      Err(err) => {
         log::error!("saved accounts: {err}");
         false
      },
   }
}

/// Names `limit` in the note about it, in the four bytes at `at`.
fn note(image: &Image<'static>, at: usize, limit: u8) {
   let code = image
      .read(at, 4)
      .and_then(|code| <[u8; 4]>::try_from(code).ok())
      .filter(|&code| noted(Isa::HOST, code).is_some_and(names_a_limit));
   let Some(code) = code else {
      log::error!("saved accounts: {at:#x} no longer holds the note's number");
      return;
   };
   // SAFETY: the number of one instruction on the page that asks for it, which
   // only draws it, so one drawn from half old and half new bytes on x86 harms
   // nothing.
   if let Err(err) = unsafe { image.write_code(at, &with_noted(Isa::HOST, code, limit)) } {
      log::error!("saved accounts: {err}");
   }
}

/// Whether the `f64` with `bits` is a count this module could have written.
fn names_a_limit(bits: u64) -> bool {
   (1..=HIGHEST).any(|count| f64::from(count).to_bits() == bits)
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn zero_and_counts_past_a_byte_mean_no_limit() {
      assert_eq!(limit(0), None);
      assert_eq!(limit(1), Some(1));
      assert_eq!(limit(127), Some(127));
      assert_eq!(limit(128), None);
      assert_eq!(limit(u32::MAX), None);
   }

   #[test]
   fn only_whole_counts_are_a_note() {
      assert!(names_a_limit(5.0_f64.to_bits()));
      assert!(names_a_limit(127.0_f64.to_bits()));
      assert!(!names_a_limit(0));
      assert!(!names_a_limit(5.5_f64.to_bits()));
      assert!(!names_a_limit(128.0_f64.to_bits()));
   }

   #[test]
   fn a_compare_reads_back_what_was_written() {
      assert_eq!(held(Some(5)), 5);
      assert_eq!(held(Some(127)), 127);
      assert!(held(None) > 127);
   }
}
