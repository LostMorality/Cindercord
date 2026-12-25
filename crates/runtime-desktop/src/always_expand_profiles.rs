//! Opens the full profile in place of a profile popout, for the
//! `always-expand-profiles` tweak
//! ([`phoenix_sigs::locate::profile_openers`]).
//!
//! Every popout is shown by one function. While a plugin holds the tweak, its
//! detour calls Discord's own opener of the full profile for the same person
//! and server instead.

use std::{
   ffi::c_void,
   sync::{
      OnceLock,
      atomic::{
         AtomicUsize,
         Ordering,
      },
   },
};

use phoenix_hook::image::Image;
use phoenix_sigs::locate::profile_openers;

type PopoutFn = unsafe extern "C" fn(*mut u8, *mut u8, *mut c_void, *mut c_void);
type FullFn = unsafe extern "C" fn(
   *mut u64,
   *mut u8,
   user: u64,
   has_server: u64,
   server: u64,
   *mut c_void,
   *mut c_void,
) -> *mut u64;
type DropFn = unsafe extern "C" fn(*mut u64);

/// More words than the opened view it returns has.
const OPENED: usize = 32;

struct Openers {
   popout: PopoutFn,
   /// Where the popout's request keeps the user's id.
   user:   usize,
   full:   FullFn,
   drop:   DropFn,
   /// Drops the popout's request, where this build has it on its own.
   unused: Option<DropFn>,
}

static OPENERS: OnceLock<Openers> = OnceLock::new();
/// Plugins that want full profiles.
static HOLDERS: AtomicUsize = AtomicUsize::new(0);

/// Hooks this build's popout, from [`crate::prepare`].
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = match crate::located::get("profile_openers::profile_openers", || {
      profile_openers::profile_openers(ix)
   }) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("profile popouts: {err}, they cannot open as full profiles");
         return;
      },
   };
   let full = match crate::sret_wrap(found.full) {
      Ok(full) => full,
      Err(err) => {
         log::warn!("profile popouts: {err}, they cannot open as full profiles");
         return;
      },
   };
   // SAFETY: runs from `prepare` before Discord's threads, and `popout` has
   // the opener's signature.
   let Some(original) = (unsafe {
      crate::hook::<PopoutFn>(
         image,
         found.popout,
         popout as *const () as usize,
         "profile popouts: hook failed",
      )
   }) else {
      return;
   };
   // SAFETY: the opener and the drop its callers run on what it returns, with
   // the signatures the locator traced their arguments for.
   let openers = unsafe {
      Openers {
         popout: original,
         user:   found.user,
         full:   std::mem::transmute::<usize, FullFn>(full),
         drop:   std::mem::transmute::<usize, DropFn>(found.drop),
         unused: found
            .unused
            .map(|unused| std::mem::transmute::<usize, DropFn>(unused)),
      }
   };
   let _ = OPENERS.set(openers);
   if found.unused.is_none() {
      log::info!("profile popouts: no drop for their requests, each one replaced leaks a little");
   }
   log::info!(
      "profile popouts: hooked @ {:#x}, full profile @ {:#x}",
      found.popout,
      found.full
   );
}

pub fn acquire() -> bool {
   if OPENERS.get().is_none() {
      return false;
   }
   HOLDERS.fetch_add(1, Ordering::Relaxed);
   true
}

pub fn release() {
   HOLDERS.fetch_sub(1, Ordering::Relaxed);
}

unsafe extern "C" fn popout(
   workspace: *mut u8,
   request: *mut u8,
   window: *mut c_void,
   cx: *mut c_void,
) {
   let openers = OPENERS
      .get()
      .expect("the detour only runs once OPENERS is set");
   if HOLDERS.load(Ordering::Relaxed) > 0 {
      // SAFETY: the request starts with an `Option<u64>` server, and the
      // locator read where its user is from the popout itself.
      let ([has_server, server], user) = unsafe {
         (
            request.cast::<[u64; 2]>().read_unaligned(),
            request.add(openers.user).cast::<u64>().read_unaligned(),
         )
      };
      if user != 0 {
         let mut opened = [0_u64; OPENED];
         // SAFETY: Discord's opener with the workspace, window and context of
         // this call, and room for what it returns, which its callers drop
         // the same way. The request was handed over to this call, and nothing
         // reads it after its drop, the one `popout` runs when it unwinds.
         unsafe {
            (openers.full)(
               opened.as_mut_ptr(),
               workspace,
               user,
               has_server & 1,
               server,
               window,
               cx,
            );
            (openers.drop)(opened.as_mut_ptr());
            if let Some(unused) = openers.unused {
               unused(request.cast());
            }
         }
         return;
      }
   }
   // SAFETY: the call's own arguments.
   unsafe { (openers.popout)(workspace, request, window, cx) }
}
