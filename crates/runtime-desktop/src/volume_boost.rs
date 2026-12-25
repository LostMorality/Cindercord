//! Raises the 200% ceilings of the user and stream volume while a plugin holds
//! a `volume-boost-<n>` tweak ([`phoenix_sigs::locate::volume_boost`]). What
//! Discord syncs stays at 200 ([`phoenix_runtime::volume_sync`]).
//!
//! x86-64 loads each ceiling from memory, so the loads are pointed at
//! [`Cells`] before Discord's threads run. They hold the same 200.0 until a
//! plugin takes the tweak and again once the last one lets go. arm64 has the
//! ceilings in its code, which is rewritten on each change.

use std::sync::OnceLock;

use phoenix_hook::image::Image;
use phoenix_sigs::locate::volume_boost::{
   self,
   VolumeBoost,
};

const CEILING: f32 = 200.0;

#[cfg(x86_desktop)]
mod ceilings {
   use std::sync::atomic::{
      AtomicU32,
      AtomicU64,
      Ordering,
   };

   use phoenix_sigs::locate::volume_boost::Site;

   use super::{
      CEILING,
      Image,
      VolumeBoost,
      volume_boost,
   };

   /// What the redirected loads read.
   #[repr(C)]
   struct Cells {
      /// The perceptual ceiling as an `f64`, for the conversion.
      wide:       AtomicU64,
      perceptual: AtomicU32,
      amplitude:  AtomicU32,
   }

   pub struct Ceilings(&'static Cells);

   impl Ceilings {
      /// Points every load at the cells, or none of them.
      pub fn new(image: &Image<'static>, found: &VolumeBoost) -> Result<Self, String> {
         let sites = || {
            let perceptual = found.perceptual.iter().map(|&site| (site, false));
            perceptual.chain(found.amplitude.iter().map(|&site| (site, true)))
         };
         let near = sites()
            .find_map(|(site, _)| {
               match site {
                  Site::Load { next, .. } => Some(next),
                  Site::Movz { .. } => None,
               }
            })
            .ok_or("no load to redirect")?;
         let at = image
            .alloc_near(near, size_of::<Cells>())
            .ok_or("no memory within reach of the volume code")?;
         let cells = std::ptr::with_exposed_provenance_mut::<Cells>(at);
         // SAFETY: fresh, page aligned memory of the cells' size, never freed.
         let cells = unsafe {
            cells.write(Cells {
               wide:       AtomicU64::new(f64::from(CEILING).to_bits()),
               perceptual: AtomicU32::new(CEILING.to_bits()),
               amplitude:  AtomicU32::new(CEILING.to_bits()),
            });
            &*cells
         };
         let writes = sites()
            .map(|(site, amplitude)| {
               let Site::Load { disp, next, wide } = site else {
                  return Err("a ceiling is not a load".to_owned());
               };
               let cell = match (wide, amplitude) {
                  (true, false) => (&raw const cells.wide).addr(),
                  (true, true) => return Err("an amplitude ceiling is an f64".to_owned()),
                  (false, false) => (&raw const cells.perceptual).addr(),
                  (false, true) => (&raw const cells.amplitude).addr(),
               };
               let shipped = image.read(disp, 4).ok_or("a load is unmapped")?.to_vec();
               let rel = i64::try_from(cell)
                  .ok()
                  .zip(i64::try_from(next).ok())
                  .and_then(|(cell, next)| i32::try_from(cell - next).ok())
                  .ok_or("a load is out of reach of the cells")?;
               Ok((disp, rel.to_le_bytes(), shipped))
            })
            .collect::<Result<Vec<_>, String>>()?;
         for (at, (disp, bytes, _)) in writes.iter().enumerate() {
            // SAFETY: runs before Discord's threads, and rewrites only the
            // displacement of a load, whose new target holds the same value.
            if let Err(err) = unsafe { image.write_code(*disp, bytes) } {
               for (disp, _, shipped) in &writes[..=at] {
                  // SAFETY: as above, putting back what was there.
                  let _ = unsafe { image.write_code(*disp, shipped) };
               }
               return Err(err.to_string());
            }
         }
         Ok(Self(cells))
      }

      pub fn set(&self, perceptual: f32) -> bool {
         let cells = self.0;
         cells
            .wide
            .store(f64::from(perceptual).to_bits(), Ordering::Release);
         cells
            .perceptual
            .store(perceptual.to_bits(), Ordering::Release);
         cells.amplitude.store(
            volume_boost::amplitude(perceptual).to_bits(),
            Ordering::Release,
         );
         true
      }
   }
}

#[cfg(arm64_desktop)]
mod ceilings {
   use phoenix_sigs::locate::CodePatch;

   use super::{
      CEILING,
      Image,
      VolumeBoost,
      volume_boost,
   };

   pub struct Ceilings(VolumeBoost);

   impl Ceilings {
      pub fn new(_image: &Image<'static>, found: &VolumeBoost) -> Result<Self, String> {
         let ceilings = Self(found.clone());
         ceilings.patches(CEILING).ok_or("a ceiling is not a movz")?;
         Ok(ceilings)
      }

      fn patches(&self, perceptual: f32) -> Option<Vec<CodePatch>> {
         let amplitude = volume_boost::amplitude(perceptual);
         let raised = |value: f32| move |&site| volume_boost::movz(site, value);
         let perceptual = self.0.perceptual.iter().map(raised(perceptual));
         perceptual
            .chain(self.0.amplitude.iter().map(raised(amplitude)))
            .collect()
      }

      /// False when some of the code may still hold the ceiling before.
      pub fn set(&self, perceptual: f32) -> bool {
         let (Some(state), Some(patches)) =
            (phoenix_runtime::state(), self.patches(perceptual))
         else {
            return false;
         };
         // SAFETY: each patch rewrites the immediate of one aligned
         // instruction, and any mix of ceilings is a volume Discord takes.
         let written =
            unsafe { phoenix_sigs::locate::apply_all(&state.image, &patches, perceptual > CEILING) };
         if let Err(err) = written {
            log::error!("volume boost: {err}");
            return false;
         }
         true
      }
   }
}

static CEILINGS: OnceLock<ceilings::Ceilings> = OnceLock::new();
/// The perceptual ceiling in place, so an unrelated tweak changing writes
/// nothing. None after a failed write, which the next change tries again.
static CURRENT: std::sync::Mutex<Option<f32>> = std::sync::Mutex::new(Some(CEILING));

pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = crate::located::get("volume_boost::volume_boost", || volume_boost::volume_boost(ix))
      .and_then(|found| ceilings::Ceilings::new(image, &found));
   match found {
      Ok(ceilings) => {
         let _ = CEILINGS.set(ceilings);
      },
      Err(err) => log::warn!("volume boost: {err}"),
   }
}

pub fn ready() -> bool {
   CEILINGS.get().is_some()
}

/// Ends the sliders at the highest of `held`, each a percentage, or at
/// Discord's 200 when it is empty.
pub fn set(held: impl IntoIterator<Item = u16>) {
   let Some(ceilings) = CEILINGS.get() else {
      return;
   };
   let highest = held.into_iter().max();
   let ceiling = highest.map_or(CEILING, f32::from);
   let mut current = CURRENT
      .lock()
      .unwrap_or_else(std::sync::PoisonError::into_inner);
   // Under the lock, so it always goes with the ceiling in place.
   phoenix_runtime::volume_sync::hold(highest.is_some());
   if current.is_none_or(|current| (current - ceiling).abs() >= 1.0) {
      *current = ceilings.set(ceiling).then_some(ceiling);
   }
}
