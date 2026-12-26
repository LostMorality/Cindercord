//! App commands in the `/` list while a reply is open, for the
//! `commands-while-replying` tweak, and the open reply for the `composer`
//! surface ([`phoenix_sigs::locate::reply_commands`]).

use std::{
   cell::Cell,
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
   ReplyStore,
   TextOnly,
   open_reply,
   reply_store,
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

/// The first word of no reply.
const NONE: u32 = u32::MAX;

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
/// `set(client, channel, &reply)`.
type SetFn = unsafe extern "C" fn(usize, u64, *mut u8);
/// `open(pane, &reply, cx)`.
type OpenFn = unsafe extern "C" fn(*mut u8, *const u8, usize);

static STORE: OnceLock<(SetFn, ReplyStore)> = OnceLock::new();
static OPENS: OnceLock<OpenFn> = OnceLock::new();

thread_local! {
   /// Whether Discord is opening a reply, rather than switching its ping.
   static OPENING: Cell<bool> = const { Cell::new(false) };
}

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
   match located::get("reply_commands::reply_store", || reply_store(ix)) {
      Ok(found) => install_store(image, found),
      Err(err) => log::warn!("open reply: {err}, plugins can't change replies as they open"),
   }
}

fn install_store(image: &Image<'static>, found: ReplyStore) {
   // SAFETY: runs before Discord's threads, and the locator checked neither
   // takes more words than its detour forwards.
   let opens = unsafe {
      crate::hook::<OpenFn>(image, found.open, open_detour as *const () as usize, "open reply")
   };
   let Some(opens) = opens else { return };
   let _ = OPENS.set(opens);
   // SAFETY: as above.
   let hooked = unsafe {
      crate::hook::<SetFn>(
         image,
         found.set,
         set as *const () as usize,
         "open reply store",
      )
   };
   if let Some(original) = hooked {
      let _ = STORE.set((original, found));
      log::info!("open reply: hooked the store @ {:#x}", found.set);
   }
}

/// Whether plugins are asked about a reply as it opens.
#[cfg_attr(not(x86_desktop), allow(dead_code, reason = "asked by the x86 composer"))]
pub fn asks() -> bool {
   STORE.get().is_some()
}

/// Whether an open reply can be changed, which needs it read as well.
#[cfg(x86_desktop)]
pub fn changes() -> bool {
   asks() && LOOKUP.get().is_some()
}

/// What a plugin does to the open reply.
#[cfg(x86_desktop)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
   Close,
   Mention(bool),
}

/// Runs `change` on the reply open in `pane`, `channel`'s. `false` when the
/// pane isn't one of a channel or no reply is open to change.
///
/// # Safety
///
/// `pane` is a live chat pane and `cx` its Context, on GPUI's thread, with
/// nothing the pane owns leased.
#[cfg(x86_desktop)]
pub unsafe fn change(pane: *mut u8, channel: u64, cx: usize, change: Change) -> bool {
   let (Some(&(_, store)), Some(&(lookup, _)), Some(&open)) =
      (STORE.get(), LOOKUP.get(), OPENS.get())
   else {
      return false;
   };
   // SAFETY: the pane opens with the word and channel its lookup reads.
   let known = unsafe {
      pane.cast::<u32>().read_unaligned() == 1
         && pane.add(8).cast::<u64>().read_unaligned() == channel
   };
   if !known {
      return false;
   }
   let mut reply =
      crate::gpui::Scratch::<{ phoenix_sigs::locate::reply_commands::REPLY_MOST }>::zeroed();
   let at = reply.as_mut_ptr();
   // SAFETY: the pane's own lookup fills the slot, which the locator checked is
   // larger than a reply. What
   // opens a reply only reads it, and a reply is plain data.
   unsafe {
      lookup(at, pane.addr(), cx);
      if at.cast::<u32>().read_unaligned() == NONE {
         return change == Change::Close;
      }
      match change {
         Change::Close => at.cast::<u64>().write_unaligned(u64::MAX),
         Change::Mention(on) => at.add(store.mention).write(u8::from(on)),
      }
      open(pane, at, cx);
   }
   true
}

/// Discord opens a reply through this, or closes it. Switching the ping by
/// hand goes to the store directly.
unsafe extern "C" fn open_detour(pane: *mut u8, reply: *const u8, cx: usize) {
   let outer = OPENING.replace(true);
   // SAFETY: forwards the call's own arguments.
   unsafe { (OPENS.wait())(pane, reply, cx) };
   OPENING.set(outer);
}

/// Asks plugins about a reply as it opens. One already open that changes, like
/// its ping being switched by hand, is stored as it comes.
unsafe extern "C" fn set(client: usize, channel: u64, reply: *mut u8) {
   let &(original, found) = STORE.wait();
   let mut shipped = None;
   if !reply.is_null() && OPENING.replace(false) {
      // SAFETY: the caller's live reply, or its missing word alone.
      let opened = unsafe {
         (reply.cast::<u32>().read_unaligned() != NONE).then(|| {
            Reply {
               message: reply.add(found.message).cast::<u64>().read_unaligned(),
               author:  reply.add(found.author).cast::<u64>().read_unaligned(),
            }
         })
      };
      if let Some(opened) = opened {
         // SAFETY: the two flags of the same live reply.
         let flags = unsafe { [reply.add(found.mention).read(), reply.add(found.toggle).read()] };
         if flags.iter().all(|&flag| flag <= 1) {
            let asked = std::panic::catch_unwind(|| {
               crate::composer::surface::reply_opens(channel, opened, flags.map(|flag| flag == 1))
            });
            if let Ok(asked) = asked {
               // SAFETY: as above, this thread's alone until the call returns.
               unsafe {
                  reply.add(found.mention).write(u8::from(asked[0]));
                  reply.add(found.toggle).write(u8::from(asked[1]));
               }
               shipped = Some(flags);
            }
         }
      }
   }
   // SAFETY: forwards the call's own arguments.
   unsafe { original(client, channel, reply) };
   if let Some([mention, toggle]) = shipped {
      // SAFETY: the caller still holds the reply it lent.
      unsafe {
         reply.add(found.mention).write(mention);
         reply.add(found.toggle).write(toggle);
      }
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
