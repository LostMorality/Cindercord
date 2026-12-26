//! A profile's role list: every role with no toggle under them, for the
//! `expand-profile-roles` tweak, and the list opened from the start with its
//! toggle, for `open-profile-roles`.
//!
//! What counts how many roles show is asked for the open list, and the toggle
//! is told the opposite of what the profile keeps, so a press closes the list.
//! Where the count was not found the first tweak patches the code around it.

use std::sync::{
   Mutex,
   OnceLock,
   PoisonError,
   atomic::{
      AtomicUsize,
      Ordering,
   },
};

use phoenix_hook::image::Image;
use phoenix_sigs::locate::{
   CodePatch,
   apply_all,
   profile_roles,
};

/// What the count writes, with its widths first.
#[repr(C)]
struct Counted {
   widths: [usize; 3],
   shown:  usize,
   hidden: usize,
}

/// See [`profile_roles::RoleToggle::count`].
type CountFn = unsafe extern "C" fn(*mut Counted, *const f32, usize, usize, f32, u8) -> *mut Counted;
/// See [`profile_roles::RoleToggle::toggle`].
type ToggleFn = unsafe extern "C" fn(usize, u8, u32, usize) -> usize;

static PATCHES: OnceLock<Vec<CodePatch>> = OnceLock::new();
static ORIG_COUNT: OnceLock<CountFn> = OnceLock::new();
static ORIG_TOGGLE: OnceLock<ToggleFn> = OnceLock::new();
/// Plugins holding the patches in.
static HOLDERS: Mutex<usize> = Mutex::new(0);
/// Plugins wanting every role with no toggle, and the list opened.
static WHOLE: AtomicUsize = AtomicUsize::new(0);
static OPENED: AtomicUsize = AtomicUsize::new(0);

pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   match crate::located::get("profile_roles::role_toggle", || {
      profile_roles::role_toggle(ix)
   }) {
      Ok(found) => {
         // SAFETY: from `prepare`, before Discord's threads run, with the
         // functions' own ABIs.
         let toggle = unsafe {
            crate::hook::<ToggleFn>(
               image,
               found.toggle,
               toggle as *const () as usize,
               "profile roles toggle",
            )
         };
         if let Some(orig) = toggle {
            let _ = ORIG_TOGGLE.set(orig);
            // SAFETY: as above.
            let count = unsafe {
               crate::hook_sret::<CountFn>(
                  image,
                  found.count,
                  count as *const () as usize,
                  "profile role count",
               )
            };
            if let Some(orig) = count {
               let _ = ORIG_COUNT.set(orig);
               return;
            }
         }
      },
      Err(err) => log::info!("profile roles: {err}, the list can't start opened"),
   }
   match crate::located::get("profile_roles::expand_roles", || {
      profile_roles::expand_roles(ix)
   }) {
      Ok(patches) => {
         let _ = PATCHES.set(patches);
      },
      Err(err) => log::warn!("profile roles: {err}, profile popouts keep their collapsed list"),
   }
}

/// The byte the profile keeps for the toggle as it is drawn, and whether the
/// toggle goes, with `whole` and `opened` plugins wanting each.
const fn drawn(expanded: u8, whole: bool, opened: bool) -> (u8, bool) {
   if whole {
      (1, true)
   } else if opened {
      (expanded ^ 1, false)
   } else {
      (expanded, false)
   }
}

fn wanted(expanded: u8) -> (u8, bool) {
   drawn(
      expanded,
      WHOLE.load(Ordering::Acquire) > 0,
      OPENED.load(Ordering::Acquire) > 0,
   )
}

unsafe extern "C" fn count(
   out: *mut Counted,
   widths: *const f32,
   len: usize,
   fitting: usize,
   gap: f32,
   expanded: u8,
) -> *mut Counted {
   let Some(orig) = ORIG_COUNT.get() else {
      return out;
   };
   let (expanded, bare) = wanted(expanded);
   // SAFETY: Discord's own arguments.
   let counted = unsafe { orig(out, widths, len, fitting, gap, expanded) };
   if bare {
      // SAFETY: the call just filled `out`.
      unsafe { (*out).hidden = 0 };
   }
   counted
}

unsafe extern "C" fn toggle(hidden: usize, expanded: u8, color: u32, theme: usize) -> usize {
   let Some(orig) = ORIG_TOGGLE.get() else {
      return 0;
   };
   // SAFETY: Discord's own arguments.
   unsafe { orig(hidden, wanted(expanded).0, color, theme) }
}

fn hooked() -> bool {
   ORIG_COUNT.get().is_some()
}

/// Starts role lists opened, the toggle under them. False when this build's
/// count was not found.
pub fn open() -> bool {
   if hooked() {
      OPENED.fetch_add(1, Ordering::AcqRel);
   }
   hooked()
}

/// Drops a hold [`open`] took.
pub fn unopen() {
   OPENED.fetch_sub(1, Ordering::AcqRel);
}

/// Takes a hold on the whole list, patching on the first one where the count
/// is not hooked. False when this build's builder was not found or not
/// writable.
pub fn acquire() -> bool {
   if hooked() {
      WHOLE.fetch_add(1, Ordering::AcqRel);
      return true;
   }
   let Some(patches) = PATCHES.get() else {
      return false;
   };
   let mut holders = HOLDERS.lock().unwrap_or_else(PoisonError::into_inner);
   if *holders == 0 && !write(patches, true) {
      return false;
   }
   *holders += 1;
   true
}

/// Drops a hold [`acquire`] took, restoring Discord's code after the last.
pub fn release() {
   if hooked() {
      WHOLE.fetch_sub(1, Ordering::AcqRel);
      return;
   }
   let Some(patches) = PATCHES.get() else {
      return;
   };
   let mut holders = HOLDERS.lock().unwrap_or_else(PoisonError::into_inner);
   *holders = holders.saturating_sub(1);
   if *holders == 0 {
      write(patches, false);
   }
   // Held through the write, so an acquire cannot patch in between.
   drop(holders);
}

fn write(patches: &[CodePatch], on: bool) -> bool {
   let Some(state) = phoenix_runtime::state() else {
      return false;
   };
   // SAFETY: each patch is one x86 byte, two bytes inside an aligned word, or
   // one aligned arm64 instruction, so a thread runs the old or the new
   // instruction whole. A popout drawn between the writes shows every role
   // with the toggle still under them.
   unsafe { apply_all(&state.image, patches, on) }
      .inspect_err(|err| log::error!("profile roles: {err}"))
      .is_ok()
}

#[cfg(test)]
mod tests {
   use super::drawn;

   #[test]
   fn an_opened_list_closes_on_the_first_press() {
      assert_eq!(drawn(0, false, true), (1, false));
      assert_eq!(drawn(1, false, true), (0, false));
      assert_eq!(drawn(0, false, false), (0, false));
   }

   #[test]
   fn a_whole_list_has_no_toggle() {
      for expanded in [0, 1] {
         assert_eq!(drawn(expanded, true, false), (1, true));
         assert_eq!(drawn(expanded, true, true), (1, true));
      }
   }
}
