//! Keeps the flash off a message a plugin jumps to: for a moment after the
//! plugin says so, Discord's message row draws as one without a flash.

use std::time::{
   Duration,
   Instant,
};

/// How long after the word a jump may take to show its message.
const WAIT: Duration = Duration::from_secs(5);
/// How long the flash of such a jump stays off, past the end of any flash.
const KEEP: Duration = Duration::from_secs(20);

/// The jumps to keep quiet.
#[derive(Debug, Default)]
#[cfg_attr(not(x86_desktop), allow(dead_code, reason = "hooked on x86-64"))]
struct Quiet {
   until: Option<Instant>,
   /// The last flash kept off, and until when.
   flash: Option<(u64, Instant)>,
}

#[cfg_attr(not(x86_desktop), allow(dead_code, reason = "hooked on x86-64"))]
impl Quiet {
   const fn new() -> Self {
      Self {
         until: None,
         flash: None,
      }
   }

   fn ask(&mut self, now: Instant) {
      self.until = Some(now + WAIT);
   }

   /// Whether the flash numbered `flash` stays off.
   fn takes(&mut self, flash: u64, now: Instant) -> bool {
      if let Some((quiet, until)) = self.flash
         && quiet == flash
         && now < until
      {
         return true;
      }
      if self.until.is_none_or(|until| now >= until) {
         return false;
      }
      self.until = None;
      self.flash = Some((flash, now + KEEP));
      true
   }
}

#[cfg(not(x86_desktop))]
pub const fn quiet() -> bool {
   false
}

#[cfg(x86_desktop)]
pub use native::{
   install,
   quiet,
};

#[cfg(x86_desktop)]
mod native {
   use std::{
      sync::{
         Mutex,
         OnceLock,
         PoisonError,
         atomic::{
            AtomicBool,
            Ordering,
         },
      },
      time::Instant,
   };

   use phoenix_hook::image::Image;
   use phoenix_sigs::locate::jump_flash::{
      OVERLAY_FLASH,
      TINT_FLASH,
   };

   use super::Quiet;

   type TintFn = unsafe extern "C" fn(usize, *const u8, u32, f32, u32) -> usize;
   type OverlayFn = unsafe extern "C" fn(usize, *const u8) -> usize;

   static TINT: OnceLock<TintFn> = OnceLock::new();
   static OVERLAY: OnceLock<OverlayFn> = OnceLock::new();
   static QUIET: Mutex<Quiet> = Mutex::new(Quiet::new());
   /// Whether any jump was ever kept quiet, so rows skip the lock until then.
   static ASKED: AtomicBool = AtomicBool::new(false);

   pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
      let found = match crate::located::JUMP_FLASH.get(ix) {
         Ok(found) => found,
         Err(err) => {
            log::warn!("jump flash: {err}, quiet jumps flash");
            return;
         },
      };
      // SAFETY: runs before Discord's threads, and each detour takes and
      // forwards every word its wrapper reads.
      unsafe {
         if let Some(tint) = crate::hook::<TintFn>(
            image,
            found.tint,
            tint as *const () as usize,
            "jump flash: tint hook failed",
         ) {
            let _ = TINT.set(tint);
         }
         if let Some(overlay) = crate::hook::<OverlayFn>(
            image,
            found.overlay,
            overlay as *const () as usize,
            "jump flash: overlay hook failed",
         ) {
            let _ = OVERLAY.set(overlay);
         }
      }
   }

   /// Keeps the flash off the message the next jump shows. `false` where
   /// Discord's flash was not found.
   pub fn quiet() -> bool {
      if TINT.get().is_none() || OVERLAY.get().is_none() {
         return false;
      }
      QUIET
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .ask(Instant::now());
      ASKED.store(true, Ordering::Release);
      true
   }

   /// Whether the flash at `flash`, its number and then its flag, is one to
   /// keep off.
   ///
   /// # Safety
   ///
   /// `flash` is one a wrapper was given.
   unsafe fn hushed(flash: *const u8) -> bool {
      const NONE: u8 = 2;
      if !ASKED.load(Ordering::Acquire) {
         return false;
      }
      // SAFETY: the caller's contract.
      let (number, flag) = unsafe { (flash.cast::<u64>().read_unaligned(), *flash.add(8)) };
      flag != NONE
         && QUIET
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .takes(number, Instant::now())
   }

   unsafe extern "C" fn tint(
      row: usize,
      flash: *const u8,
      corners: u32,
      size: f32,
      color: u32,
   ) -> usize {
      // SAFETY: Discord's own arguments, passed on as they came. The wrapper
      // itself gives the row back when there is no flash.
      unsafe {
         if hushed(flash.add(TINT_FLASH)) {
            return row;
         }
         TINT
            .get()
            .map_or(row, |original| original(row, flash, corners, size, color))
      }
   }

   unsafe extern "C" fn overlay(row: usize, flash: *const u8) -> usize {
      // SAFETY: as in `tint`.
      unsafe {
         if hushed(flash.add(OVERLAY_FLASH)) {
            return row;
         }
         OVERLAY.get().map_or(row, |original| original(row, flash))
      }
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn keeps_off_the_first_flash_after_the_word_only() {
      let start = Instant::now();
      let after = |secs| start + Duration::from_secs(secs);
      let mut quiet = Quiet::default();
      assert!(!quiet.takes(1, start));

      quiet.ask(start);
      assert!(quiet.takes(2, after(1)));
      assert!(!quiet.takes(3, after(2)), "another jump flashes");
      assert!(quiet.takes(2, after(6)), "the quiet one stays off");
      assert!(!quiet.takes(2, after(30)));

      quiet.ask(start);
      assert!(!quiet.takes(4, after(5)), "the jump never came");
   }
}
