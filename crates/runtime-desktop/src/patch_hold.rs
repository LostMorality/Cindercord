//! A set of code patches that stays written while any plugin holds it, for
//! the tweaks that are byte patches alone.

use std::sync::{
   Mutex,
   OnceLock,
   PoisonError,
};

use phoenix_sigs::{
   Found,
   locate::{
      CodePatch,
      apply_all,
   },
};

pub struct PatchHold {
   /// The tweak, for logs.
   what:    &'static str,
   patches: OnceLock<Vec<CodePatch>>,
   /// How many leading patches stay written once the first hold wrote them,
   /// for code no shipped instruction reaches, which a thread may still be
   /// running when the rest are undone.
   kept:    usize,
   holders: Mutex<Holders>,
}

struct Holders {
   /// Plugins holding the patches in.
   count:     usize,
   /// Whether the kept patches are written.
   kept_done: bool,
}

impl PatchHold {
   pub const fn new(what: &'static str) -> Self {
      Self::keeping(what, 0)
   }

   /// A hold whose first `kept` patches are never undone.
   pub const fn keeping(what: &'static str, kept: usize) -> Self {
      Self {
         what,
         patches: OnceLock::new(),
         kept,
         holders: Mutex::new(Holders {
            count:     0,
            kept_done: false,
         }),
      }
   }

   /// Keeps what the locator found, or logs why the tweak is missing.
   pub fn install(&self, found: Found<Vec<CodePatch>>) {
      match found {
         Ok(patches) if patches.len() > self.kept => {
            log::info!("{}: {} patch sites", self.what, patches.len());
            let _ = self.patches.set(patches);
         },
         Ok(_) => log::warn!("{}: no patch sites", self.what),
         Err(err) => log::warn!("{}: {err}", self.what),
      }
   }

   /// Whether this build's sites were found.
   #[cfg(all(windows, x86_desktop))]
   pub fn found(&self) -> bool {
      self.patches.get().is_some()
   }

   /// Takes a hold, patching on the first one. False when this build's sites
   /// were not found or not writable.
   pub fn acquire(&self) -> bool {
      let Some(patches) = self.patches.get() else {
         return false;
      };
      let (kept, undone) = patches.split_at(self.kept);
      let mut holders = self.holders.lock().unwrap_or_else(PoisonError::into_inner);
      if holders.count == 0 {
         // Puts back whatever a failed write changed, so the sites are never
         // left half patched. Nothing reaches the kept patches before the rest
         // are written, so undoing them here is safe.
         if !holders.kept_done {
            if !self.write(kept, true) {
               self.write(kept, false);
               return false;
            }
            holders.kept_done = true;
         }
         if !self.write(undone, true) {
            self.write(undone, false);
            return false;
         }
      }
      holders.count += 1;
      true
   }

   /// Drops a hold [`Self::acquire`] took, restoring Discord's code after the
   /// last.
   pub fn release(&self) {
      let Some(patches) = self.patches.get() else {
         return;
      };
      let mut holders = self.holders.lock().unwrap_or_else(PoisonError::into_inner);
      if holders.count == 0 {
         return;
      }
      holders.count -= 1;
      if holders.count == 0 {
         self.write(&patches[self.kept..], false);
      }
      // Held through the write, so an acquire cannot patch in between.
      drop(holders);
   }

   fn write(&self, patches: &[CodePatch], on: bool) -> bool {
      if patches.is_empty() {
         return true;
      }
      let Some(state) = phoenix_runtime::state() else {
         return false;
      };
      // SAFETY: every locator behind a `PatchHold` rewrites one x86 byte or the
      // changed bytes of one instruction inside an aligned word, so a thread
      // runs the old or the new instruction whole, and each documents that
      // any mix of written and unwritten sites is safe.
      unsafe { apply_all(&state.image, patches, on) }
         .inspect_err(|err| log::error!("{}: {err}", self.what))
         .is_ok()
   }
}
