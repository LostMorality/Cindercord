//! No server tags next to names, for the `hide-server-tags` tweak
//! ([`phoenix_sigs::locate::server_tag`]).
//!
//! Every surface asks Discord's one function for a user's tag, so answering
//! that there is none leaves each of them as it draws someone without one. The
//! user keeps the tag, which is back once no plugin holds the tweak: at once in
//! the member list, and when next opened in a chat, the DM list and friends,
//! whose rows Discord keeps as it prepared them.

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
use phoenix_sigs::locate::server_tag::{
   self,
   NO_TAG,
};

/// `(out, user, is_member, member_flags) -> out`.
type TagFn = unsafe extern "C" fn(*mut u64, *const c_void, usize, usize) -> *mut u64;

static ORIGINAL: OnceLock<TagFn> = OnceLock::new();
/// Plugins that want no tags.
static HOLDERS: AtomicUsize = AtomicUsize::new(0);

/// Hooks the function from [`crate::prepare`].
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let func = match crate::located::get("server_tag::server_tag", || server_tag::server_tag(ix)) {
      Ok(func) => func,
      Err(err) => {
         log::warn!("server tags: {err}, they stay");
         return;
      },
   };
   // SAFETY: runs before Discord's threads, and the detour has the function's
   // ABI with the return slot first.
   if let Some(original) = unsafe {
      crate::hook_sret::<TagFn>(
         image,
         func,
         tag_detour as *const () as usize,
         "server tags",
      )
   } {
      let _ = ORIGINAL.set(original);
   }
}

unsafe extern "C" fn tag_detour(
   out: *mut u64,
   user: *const c_void,
   is_member: usize,
   flags: usize,
) -> *mut u64 {
   if HOLDERS.load(Ordering::Relaxed) == 0
      && let Some(original) = ORIGINAL.get()
   {
      // SAFETY: forwards the call's own arguments.
      return unsafe { original(out, user, is_member, flags) };
   }
   // SAFETY: the caller's return slot, whose first word alone says `None`.
   unsafe { out.write(NO_TAG) };
   out
}

pub fn acquire() -> bool {
   if ORIGINAL.get().is_none() {
      return false;
   }
   if HOLDERS.fetch_add(1, Ordering::Relaxed) == 0 {
      rebuild();
   }
   true
}

pub fn release() {
   if HOLDERS.fetch_sub(1, Ordering::Relaxed) == 1 {
      rebuild();
   }
}

/// Builds the rows again that Discord's lists keep.
fn rebuild() {
   #[cfg(x86_desktop)]
   crate::redraw::rebuild_members();
   #[cfg(any(x86_desktop, target_os = "macos"))]
   crate::accessories::rebuild_rows();
   #[cfg(not(any(x86_desktop, target_os = "macos")))]
   crate::accessories::invalidate_discord_windows();
}

#[cfg(test)]
mod tests {
   use super::*;

   unsafe extern "C" fn tagged(
      out: *mut u64,
      _: *const c_void,
      is_member: usize,
      flags: usize,
   ) -> *mut u64 {
      // SAFETY: the test's own words.
      unsafe { out.write((is_member + flags) as u64) };
      out
   }

   #[test]
   fn a_held_tweak_answers_that_there_is_no_tag() {
      let _ = ORIGINAL.set(tagged);
      let ask = || {
         let mut out = [0_u64; 7];
         // SAFETY: a slot of a tag's seven words.
         unsafe { tag_detour(out.as_mut_ptr(), std::ptr::null(), 1, 2) };
         out[0]
      };
      assert_eq!(ask(), 3);
      HOLDERS.store(1, Ordering::Relaxed);
      assert_eq!(ask(), NO_TAG);
      HOLDERS.store(0, Ordering::Relaxed);
      assert_eq!(ask(), 3, "every tag is back");
   }
}
