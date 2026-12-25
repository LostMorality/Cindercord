//! The image crop tool's highest zoom at a plugin's number, for the
//! `avatar-zoom-N` tweak ([`phoenix_sigs::locate::avatar_zoom`]).
//!
//! The slider's end and the limit the crop itself keeps change together. The
//! newest hold's number counts, and Discord's 2 comes back when the last hold
//! drops. An open crop tool takes the change with its next draw, or on builds
//! that hand the slider its range once, when it opens again.

#[cfg(x86_desktop)]
use std::sync::atomic::{
   AtomicU32,
   Ordering,
};
use std::{
   ops::RangeInclusive,
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
   },
};

use phoenix_hook::image::Image;
use phoenix_runtime::Tweak;
use phoenix_sigs::locate::avatar_zoom::{
   self,
   Limit,
   SHIPPED,
};

const RANGE: RangeInclusive<u8> = Tweak::AVATAR_ZOOM;

/// Where a limit is written.
#[derive(Clone, Copy)]
enum Site {
   /// Our own float, which the instruction loads in place of the one it
   /// shares with other code.
   #[cfg(x86_desktop)]
   Cell(&'static AtomicU32),
   /// A float in an immediate, by the address of its two high bytes, the only
   /// ones a whole number in [`RANGE`] sets.
   High(usize),
   /// An arm64 `fmov`.
   Fmov(usize),
}

/// The slider's limit and the crop's, once this build's were found.
static SITES: OnceLock<[Site; 2]> = OnceLock::new();
/// The limits held, oldest first.
static HELD: Mutex<Vec<u8>> = Mutex::new(Vec::new());

/// Finds this build's limits, from [`crate::prepare`].
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let sites = crate::located::get("avatar_zoom::avatar_zoom", || avatar_zoom::avatar_zoom(ix))
      .and_then(|found| Ok([site(image, found.slider)?, site(image, found.setter)?]));
   match sites {
      Ok(sites) => {
         log::info!("avatar zoom: found the slider and the crop's limit");
         let _ = SITES.set(sites);
      },
      Err(err) => log::warn!("avatar zoom: {err}, the crop tool stops at {SHIPPED}"),
   }
}

/// Where to write `limit`, which has to hold Discord's 2.0 now.
fn site(image: &Image<'static>, limit: Limit) -> Result<Site, String> {
   let shipped = f32::from(SHIPPED).to_bits();
   match limit {
      Limit::Load(at) => cell(image, at, shipped),
      Limit::Float(at) => {
         if image.read_u32(at) == Some(shipped) {
            Ok(Site::High(at + 2))
         } else {
            Err(format!("no limit at {at:#x}"))
         }
      },
      Limit::Fmov(at) => {
         if image
            .read_u32(at)
            .and_then(avatar_zoom::fmov_float)
            .is_some_and(|limit| limit.to_bits() == shipped)
         {
            Ok(Site::Fmov(at))
         } else {
            Err(format!("no limit at {at:#x}"))
         }
      },
   }
}

/// Points the load whose displacement is at `at` to a float of our own. Its
/// 2.0 is a constant other code reads as well.
#[cfg(x86_desktop)]
fn cell(image: &Image<'static>, at: usize, shipped: u32) -> Result<Site, String> {
   use phoenix_hook::image::rel32;

   let next = at + size_of::<i32>();
   let from = image
      .read_u32(at)
      .and_then(|rel| next.checked_add_signed(rel.cast_signed() as isize))
      .and_then(|constant| image.read_u32(constant));
   if from != Some(shipped) {
      return Err(format!("no limit behind {at:#x}"));
   }
   let own = image
      .alloc_near(next, size_of::<AtomicU32>())
      .ok_or("no memory within reach of the limit")?;
   let rel = rel32(next, own).ok_or("the limit's memory is out of reach")?;
   // SAFETY: a fresh writable mapping of our own, aligned to a page, that is
   // never freed.
   let cell = unsafe { &*(own as *const AtomicU32) };
   cell.store(shipped, Ordering::Relaxed);
   // SAFETY: runs from `prepare` before Discord's threads, and the load reads
   // the same number from its new place.
   unsafe { image.write_code(at, &rel.to_le_bytes()) }.map_err(|err| err.to_string())?;
   Ok(Site::Cell(cell))
}

#[cfg(not(x86_desktop))]
fn cell(_: &Image<'static>, at: usize, _: u32) -> Result<Site, String> {
   Err(format!("{at:#x} is not an x86 load"))
}

/// Takes a hold that lets the crop tool zoom to `zoom`. False when this
/// build's limits were not found or could not be written.
pub fn acquire(zoom: u8) -> bool {
   if !RANGE.contains(&zoom) {
      return false;
   }
   let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
   let now = held.last().copied().unwrap_or(SHIPPED);
   if !write(now, zoom) {
      return false;
   }
   held.push(zoom);
   true
}

/// Drops one hold [`acquire`] took for `zoom`.
pub fn release(zoom: u8) {
   let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
   let Some(at) = held.iter().rposition(|&other| other == zoom) else {
      return;
   };
   let now = held.last().copied().unwrap_or(SHIPPED);
   held.remove(at);
   // Held through the write, so an acquire cannot write in between.
   write(now, held.last().copied().unwrap_or(SHIPPED));
}

/// Writes `zoom` over `now` in both places, or leaves both at `now`.
fn write(now: u8, zoom: u8) -> bool {
   let Some(&[slider, setter]) = SITES.get() else {
      return false;
   };
   if now == zoom {
      return true;
   }
   if !write_one(slider, now, zoom) {
      return false;
   }
   write_one(setter, now, zoom) || {
      write_one(slider, zoom, now);
      false
   }
}

fn write_one(site: Site, now: u8, zoom: u8) -> bool {
   let (at, from, to) = match site {
      #[cfg(x86_desktop)]
      Site::Cell(cell) => {
         cell.store(f32::from(zoom).to_bits(), Ordering::Relaxed);
         return true;
      },
      Site::High(at) => (at, high(now).to_vec(), high(zoom).to_vec()),
      Site::Fmov(at) => {
         let word = |zoom| {
            let word = phoenix_runtime::state()?.image.read_u32(at)?;
            avatar_zoom::with_fmov(word, zoom).map(|word| word.to_le_bytes().to_vec())
         };
         let (Some(from), Some(to)) = (word(now), word(zoom)) else {
            log::error!("avatar zoom: {at:#x} no longer holds the limit");
            return false;
         };
         (at, from, to)
      },
   };
   let Some(state) = phoenix_runtime::state() else {
      return false;
   };
   if state.image.read(at, from.len()) != Some(&from[..]) {
      log::error!("avatar zoom: {at:#x} no longer holds the limit");
      return false;
   }
   // SAFETY: the bytes lie in one aligned word (the locator checks the
   // immediate's, and an arm64 instruction is one), so a thread running the
   // instruction sees either whole number.
   match unsafe { state.image.write_code(at, &to) } {
      Ok(()) => true,
      Err(err) => {
         log::error!("avatar zoom: {err}");
         false
      },
   }
}

/// The two high bytes of `zoom` as a float, whose low ones are 0.
fn high(zoom: u8) -> [u8; 2] {
   let [_, _, low, high] = f32::from(zoom).to_le_bytes();
   [low, high]
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn two_bytes_hold_every_zoom() {
      for zoom in RANGE {
         let [low, top] = high(zoom);
         assert_eq!(f32::from_le_bytes([0, 0, low, top]), f32::from(zoom));
      }
   }

   #[cfg(x86_desktop)]
   #[test]
   fn a_cell_holds_the_zoom() {
      static CELL: AtomicU32 = AtomicU32::new(2.0_f32.to_bits());
      assert!(write_one(Site::Cell(&CELL), 2, 16));
      assert_eq!(f32::from_bits(CELL.load(Ordering::Relaxed)), 16.0);
      assert!(write_one(Site::Cell(&CELL), 16, 2));
      assert_eq!(f32::from_bits(CELL.load(Ordering::Relaxed)), 2.0);
   }
}
