//! One bar for the blocked users' messages of a stretch of chat, and one for
//! the ignored users', for the `blocked-user-tools` tweak
//! ([`phoenix_sigs::locate::hidden_runs`]), as `mergeHiddenMessages` of
//! Equicord's `BetterBlockedUsers` does.
//!
//! Discord starts a new bar each time hidden messages change from one kind to
//! the other. A hook on its run lookup joins the runs of one kind with only
//! hidden messages between them, so each message answers with the first run's
//! first message. Discord draws a bar at a run's first message, and opens and
//! closes all that share it.
//!
//! The row data shows the count, so it gets how many messages the bar hides.
//! The other callers step through the run from its first message, so they get
//! the count up to its last.

use std::{
   cell::Cell,
   mem::MaybeUninit,
   panic::{
      self,
      AssertUnwindSafe,
   },
   sync::{
      OnceLock,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
};

use phoenix_hook::image::Image;
use phoenix_sigs::locate::hidden_runs::{
   self,
   BLOCKED,
   IGNORED,
   MAX_ROWS,
   Run,
   SHOWN,
};

/// The run lookup, `fn(out, messages, len, index) -> out`.
type LookupFn = unsafe extern "C" fn(*mut Run, *const *const u8, usize, usize) -> *mut Run;
/// A row data's builder. One of fewer arguments ignores the rest, which are
/// whatever its caller's frame holds.
type RowFn = unsafe extern "C" fn(usize, usize, usize, usize, usize, usize) -> usize;

/// The lookup and where a message keeps the divider above it.
static LOOKUP: OnceLock<(LookupFn, usize)> = OnceLock::new();
static ROWS: [OnceLock<RowFn>; MAX_ROWS] = [const { OnceLock::new() }; MAX_ROWS];
const ROW_DETOURS: [RowFn; MAX_ROWS] =
   [row_detour::<0>, row_detour::<1>, row_detour::<2>, row_detour::<3>];
static ON: AtomicBool = AtomicBool::new(false);

thread_local! {
   /// Whether a row's data is being built.
   static BUILDING: Cell<bool> = const { Cell::new(false) };
}

/// Finds this build's runs of hidden messages and hooks them, from
/// [`crate::prepare`].
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = match crate::located::get("hidden_runs::hidden_runs", || {
      hidden_runs::hidden_runs(ix)
   }) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("hidden messages: {err}");
         return;
      },
   };
   for ((&row, detour), slot) in found.rows.iter().zip(ROW_DETOURS).zip(&ROWS) {
      // SAFETY: `row` takes at most `RowFn`'s arguments, all forwarded.
      match unsafe { image.hook_entry(row, detour as usize) } {
         Ok(orig) => {
            // SAFETY: `orig` runs the builder's displaced prologue, stored
            // before the builder can reach the detour.
            let _ = slot.set(unsafe { std::mem::transmute::<usize, RowFn>(orig) });
         },
         Err(err) => {
            log::warn!("hidden messages: row hook failed: {err}");
            return;
         },
      }
   }
   #[cfg(x86_desktop)]
   if chained(found.lookup, found.divider) {
      log::info!("hidden messages: sharing the run lookup @ {:#x}", found.lookup);
      return;
   }
   let detour: LookupFn = lookup_detour;
   // SAFETY: `found.lookup` takes these four arguments, all forwarded.
   match unsafe { image.hook_entry(found.lookup, detour as usize) } {
      Ok(orig) => {
         // SAFETY: as above, for the lookup.
         let orig = unsafe { std::mem::transmute::<usize, LookupFn>(orig) };
         let _ = LOOKUP.set((orig, found.divider));
         log::info!("hidden messages: hooked the run lookup @ {:#x}", found.lookup);
      },
      Err(err) => log::warn!("hidden messages: lookup hook failed: {err}"),
   }
}

/// Runs [`lookup_detour`] from the hook `folds` has on the same function.
#[cfg(x86_desktop)]
fn chained(lookup: usize, divider: usize) -> bool {
   use crate::folds::{
      Group,
      GroupFn,
      Message,
   };

   unsafe extern "C" fn next(
      out: *mut Group,
      messages: *const Message,
      len: usize,
      index: usize,
   ) -> *mut Group {
      // SAFETY: forwards Discord's arguments, whose slot both types describe.
      unsafe { lookup_detour(out.cast(), messages, len, index) }.cast()
   }

   crate::folds::chain(lookup, next, |orig| {
      // SAFETY: the same function, whose slot both types describe.
      let orig = unsafe { std::mem::transmute::<GroupFn, LookupFn>(orig) };
      let _ = LOOKUP.set((orig, divider));
   })
}

/// Merges the bars while `on`.
pub fn enable(on: bool) {
   if ON.swap(on, Ordering::AcqRel) != on {
      crate::accessories::invalidate_discord_windows();
   }
}

unsafe extern "C" fn row_detour<const SLOT: usize>(
   out: usize,
   a1: usize,
   a2: usize,
   a3: usize,
   a4: usize,
   a5: usize,
) -> usize {
   let Some(&orig) = ROWS[SLOT].get() else {
      return 0;
   };
   let outer = BUILDING.replace(true);
   // SAFETY: the builder, with its own arguments.
   let ret = unsafe { orig(out, a1, a2, a3, a4, a5) };
   BUILDING.set(outer);
   ret
}

unsafe extern "C" fn lookup_detour(
   out: *mut Run,
   messages: *const *const u8,
   len: usize,
   index: usize,
) -> *mut Run {
   let Some(&(orig, slot)) = LOOKUP.get() else {
      return out;
   };
   // SAFETY: the lookup, with its own arguments.
   let ret = unsafe { orig(out, messages, len, index) };
   if !ON.load(Ordering::Acquire) {
      return ret;
   }
   let _ = panic::catch_unwind(AssertUnwindSafe(|| {
      // SAFETY: the lookup wrote the kind, and the rest for a hidden message.
      let Some(run) = (unsafe { written(out) }) else {
         return;
      };
      let natural = |index| {
         let mut run = MaybeUninit::<Run>::uninit();
         // SAFETY: the lookup, over the caller's messages.
         unsafe {
            orig(run.as_mut_ptr(), messages, len, index);
            written(run.as_ptr())
         }
      };
      let divided = |index: usize| {
         // SAFETY: `joined` only asks for indexes within `len`, each a live
         // message with its divider where the locator read it.
         unsafe { (*messages.add(index)).add(slot).cast::<u64>().read_unaligned() != u64::MAX }
      };
      let joined = joined(run, len, BUILDING.get(), natural, divided);
      if joined != run {
         // SAFETY: the caller's slot for the run.
         unsafe { out.write(joined) };
      }
   }));
   ret
}

/// The run at `run`, none when the message is not hidden.
///
/// # Safety
///
/// The lookup wrote to `run`.
unsafe fn written(run: *const Run) -> Option<Run> {
   // SAFETY: the lookup always writes the kind, and all else unless it is
   // `SHOWN`.
   unsafe { ((&raw const (*run).kind).read() != SHOWN).then(|| run.read()) }
}

/// `run` with every other run of its kind that only hidden messages of blocked
/// or ignored users lie between, and no divider. `natural` is the run around a
/// message, and `divided` whether a divider is above it. Its count is of the
/// messages hidden when `exact`, and up to its last message otherwise.
fn joined(
   run: Run,
   len: usize,
   exact: bool,
   natural: impl Fn(usize) -> Option<Run>,
   divided: impl Fn(usize) -> bool,
) -> Run {
   let merges = |run: &Run| matches!(run.kind, BLOCKED | IGNORED);
   if !merges(&run) {
      return run;
   }
   let mut joined = run;
   let mut end = run.first + run.count;
   let mut at = run.first;
   while at > 0 && !divided(at) {
      let Some(before) = natural(at - 1).filter(|run| merges(run) && run.first < at) else {
         break;
      };
      if before.kind == run.kind {
         joined.first = before.first;
         joined.first_id = before.first_id;
         joined.count += before.count;
      }
      at = before.first;
   }
   let mut at = end;
   while at < len && !divided(at) {
      let Some(after) = natural(at).filter(|run| merges(run) && run.first == at && run.count > 0)
      else {
         break;
      };
      at += after.count;
      if after.kind == run.kind {
         joined.count += after.count;
         end = at;
      }
   }
   if !exact {
      joined.count = end - joined.first;
   }
   joined
}

#[cfg(test)]
mod tests {
   use super::*;

   const SPAM: u8 = 4;

   /// The run of `index` in `chat`, one letter a message: `b` blocked,
   /// `i` ignored, `s` spam or shown, in upper case with a divider above.
   fn natural(chat: &[u8], index: usize) -> Option<Run> {
      let kind = |index: usize| match chat[index].to_ascii_lowercase() {
         b'b' => BLOCKED,
         b'i' => IGNORED,
         b's' => SPAM,
         _ => SHOWN,
      };
      let wanted = kind(index);
      if wanted == SHOWN {
         return None;
      }
      let mut first = index;
      while first > 0 && !chat[first].is_ascii_uppercase() && kind(first - 1) == wanted {
         first -= 1;
      }
      let mut end = index + 1;
      while end < chat.len() && !chat[end].is_ascii_uppercase() && kind(end) == wanted {
         end += 1;
      }
      Some(Run {
         first,
         first_id: 100 + first as u64,
         count: end - first,
         kind: wanted,
      })
   }

   /// The first message and count of the joined run of `index` in `chat`.
   fn join(chat: &str, index: usize, exact: bool) -> (usize, usize) {
      let chat = chat.as_bytes();
      let run = joined(
         natural(chat, index).unwrap(),
         chat.len(),
         exact,
         |index| natural(chat, index),
         |index| chat[index].is_ascii_uppercase(),
      );
      assert_eq!(run.first_id, 100 + run.first as u64);
      assert_eq!(Some(run.kind), natural(chat, index).map(|run| run.kind));
      (run.first, run.count)
   }

   #[test]
   fn joins_each_kind_over_the_other() {
      let chat = "-bbibi-b";
      for index in [1, 2, 4] {
         assert_eq!(join(chat, index, true), (1, 3));
         assert_eq!(join(chat, index, false), (1, 4));
      }
      for index in [3, 5] {
         assert_eq!(join(chat, index, true), (3, 2));
         assert_eq!(join(chat, index, false), (3, 3));
      }
      assert_eq!(join(chat, 7, true), (7, 1));
   }

   #[test]
   fn stops_at_shown_messages_dividers_and_spam() {
      assert_eq!(join("bi-ib", 0, true), (0, 1));
      assert_eq!(join("biBib", 0, true), (0, 1));
      assert_eq!(join("biBib", 4, true), (2, 2));
      assert_eq!(join("biBib", 1, true), (1, 1));
      assert_eq!(join("bIb", 2, true), (2, 1));
      assert_eq!(join("bsb", 0, true), (0, 1));
      assert_eq!(join("bsb", 2, true), (2, 1));
      assert_eq!(join("sis", 2, true), (2, 1));
   }
}
