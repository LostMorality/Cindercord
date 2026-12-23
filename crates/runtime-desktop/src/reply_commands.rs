//! App commands in the `/` list while a reply is open, for the
//! `commands-while-replying` tweak, and the open reply for the `composer`
//! surface ([`phoenix_sigs::locate::reply_commands`]).

use std::{
   ptr,
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicU32,
         Ordering,
      },
   },
};

use phoenix_hook::image::Image;
use phoenix_sigs::locate::reply_commands::{
   OpenReply,
   QUERY_ARGS,
   Query,
   TextOnly,
   open_reply,
   text_only,
};

use crate::{
   located::{
      self,
      BUILTIN_SECTIONS,
      LazyIndex,
   },
   patch_hold::PatchHold,
};

/// Rust's ABI: the list comes back in two registers, or through a slot that is
/// one of the arguments.
type BuilderFn = unsafe fn(usize, usize, usize, usize) -> Pair;
type LookupFn = unsafe extern "C" fn(*mut u8, usize, usize) -> *mut u8;

#[repr(C)]
#[derive(Clone, Copy)]
struct Pair(usize, usize);

/// The message a reply answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reply {
   pub message: u64,
   pub author:  u64,
}

static PATCH: PatchHold = PatchHold::new("commands while replying");
static BUILDER: OnceLock<(BuilderFn, Query, usize)> = OnceLock::new();
/// Plugins holding the tweak where the builder is hooked.
static HOLDS: AtomicU32 = AtomicU32::new(0);
static LOOKUP: OnceLock<(LookupFn, OpenReply)> = OnceLock::new();
/// The reply the message box last asked for.
static OPEN: Mutex<Option<Reply>> = Mutex::new(None);

pub fn install(image: &Image<'static>, ix: &LazyIndex<'_>) {
   match located::get("reply_commands::text_only", || {
      text_only(ix, &BUILTIN_SECTIONS.get(ix)?)
   }) {
      Ok(TextOnly::Argument(patch)) => PATCH.install(Ok(vec![patch])),
      Ok(TextOnly::Field {
         builder,
         query,
         offset,
      }) => install_builder(image, builder, query, offset),
      Err(err) => log::warn!("commands while replying: {err}"),
   }
   // Drafts are only read there.
   if !cfg!(x86_desktop) {
      return;
   }
   match located::get("reply_commands::open_reply", || {
      open_reply(ix, &BUILTIN_SECTIONS.get(ix)?)
   }) {
      Ok(found) => install_lookup(image, found),
      Err(err) => log::warn!("open reply: {err}, plugins don't see whom a reply answers"),
   }
}

fn install_builder(image: &Image<'static>, builder: usize, query: Query, offset: usize) {
   // SAFETY: runs before Discord's threads, and the locator checked the
   // builder takes no more words than the detour forwards.
   let hooked = unsafe {
      crate::hook::<BuilderFn>(
         image,
         builder,
         build as *const () as usize,
         "commands while replying",
      )
   };
   if let Some(original) = hooked {
      let _ = BUILDER.set((original, query, offset));
      log::info!("commands while replying: hooked @ {builder:#x}");
   }
}

fn install_lookup(image: &Image<'static>, found: OpenReply) {
   // SAFETY: runs before Discord's threads, and the locator checked the lookup
   // takes its return slot and two words.
   let hooked = unsafe {
      crate::hook::<LookupFn>(
         image,
         found.lookup,
         lookup as *const () as usize,
         "open reply",
      )
   };
   if let Some(original) = hooked {
      let _ = LOOKUP.set((original, found));
      log::info!("open reply: hooked @ {:#x}", found.lookup);
   }
}

pub fn acquire() -> bool {
   if BUILDER.get().is_some() {
      HOLDS.fetch_add(1, Ordering::Relaxed);
      return true;
   }
   PATCH.acquire()
}

pub fn release() {
   if BUILDER.get().is_some() {
      HOLDS.fetch_sub(1, Ordering::Relaxed);
   } else {
      PATCH.release();
   }
}

/// The reply open in the message box drawn last, for its draft.
#[cfg(x86_desktop)]
pub fn open() -> Option<Reply> {
   *OPEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Builds the list as if no reply were open while the tweak is held. The query
/// is also the key Discord keeps the list by, so its flag goes back after.
unsafe fn build(first: usize, second: usize, third: usize, fourth: usize) -> Pair {
   let (original, query, offset) = *BUILDER.wait();
   let words: [usize; QUERY_ARGS] = [first, second, third, fourth];
   let flag = (HOLDS.load(Ordering::Relaxed) > 0)
      .then(|| flag_of(&words, query, offset))
      .flatten();
   // SAFETY: the query's own flag, a byte the builder is about to read on this
   // thread, which alone holds the query until the list is built.
   let shipped = flag.map(|flag| unsafe { flag.replace(0) });
   // SAFETY: the trampoline takes the words the caller passed.
   let built = unsafe { original(first, second, third, fourth) };
   if let (Some(flag), Some(shipped)) = (flag, shipped) {
      // SAFETY: as above, the query outlives the call it was borrowed for.
      unsafe { flag.write(shipped) };
   }
   built
}

fn flag_of(words: &[usize; QUERY_ARGS], query: Query, offset: usize) -> Option<*mut u8> {
   let mut at = *words.get(query.argument)?;
   if let Some(word) = query.word {
      let held = at.checked_add(word)?;
      if at == 0 || !held.is_multiple_of(align_of::<usize>()) {
         return None;
      }
      // SAFETY: the argument points at the builder's closure environment,
      // whose word at `word` it reads itself.
      at = unsafe { ptr::with_exposed_provenance::<usize>(held).read() };
   }
   let flag = at.checked_add(offset)?;
   (at != 0).then(|| ptr::with_exposed_provenance_mut(flag))
}

unsafe extern "C" fn lookup(out: *mut u8, state: usize, channel: usize) -> *mut u8 {
   /// The first word of no reply.
   const NONE: u32 = u32::MAX;
   let (original, found) = *LOOKUP.wait();
   // SAFETY: the trampoline takes the arguments the caller passed.
   let filled = unsafe { original(out, state, channel) };
   if !out.is_null() {
      // SAFETY: the lookup filled the slot with a reply or its missing word.
      let reply = unsafe {
         (out.cast::<u32>().read_unaligned() != NONE).then(|| {
            Reply {
               message: out.add(found.message).cast::<u64>().read_unaligned(),
               author:  out.add(found.author).cast::<u64>().read_unaligned(),
            }
         })
      };
      *OPEN.lock().unwrap_or_else(PoisonError::into_inner) = reply;
   }
   filled
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn a_flag_is_found_in_the_query_or_through_its_environment() {
      let query = [0u8; 40];
      let at = query.as_ptr().expose_provenance();
      let environment = [0usize, at];
      let through = environment.as_ptr().expose_provenance();
      let direct = Query {
         argument: 1,
         word:     None,
      };
      let held = Query {
         argument: 2,
         word:     Some(8),
      };
      assert_eq!(
         flag_of(&[0, at, 0, 0], direct, 32).map(<*mut u8>::addr),
         Some(at + 32)
      );
      assert_eq!(
         flag_of(&[0, 0, through, 0], held, 32).map(<*mut u8>::addr),
         Some(at + 32)
      );
      assert_eq!(flag_of(&[0; QUERY_ARGS], direct, 32), None);
      assert_eq!(flag_of(&[0; QUERY_ARGS], held, 32), None);
   }
}
