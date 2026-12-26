//! The `games` surface: how many running games Discord's own game detection
//! has, each time that changes.
//!
//! Detection scans the processes and hands what it found to the client's
//! store, whose update answers whether the games changed. The detour reads the
//! store's count after it. The update runs under the client's lock, so the
//! listeners hear of it from a thread of their own.

use std::{
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicUsize,
         Ordering,
      },
      mpsc,
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_hook::image::Image;
use phoenix_runtime::{
   Surface,
   SurfaceCall,
   SurfaceError,
   SurfaceListener,
};

use crate::surfaces;

const CHANGED: &str = "changed";
/// More games than anyone runs, so a count read from the wrong place is not
/// passed on.
const MOST: usize = 4096;
/// The first scan can beat the plugins that start with Discord, so one that
/// listens this soon after hears of the games it missed.
const STARTUP: Duration = Duration::from_secs(60);

/// `fn(store, snapshot) -> bool`.
type ApplyFn = unsafe extern "C" fn(*mut u8, *const u8) -> u8;

/// The original update and the count's offset in the store.
static APPLY: OnceLock<(ApplyFn, usize)> = OnceLock::new();
/// When the hook went in, as Discord started.
static STARTED: OnceLock<Instant> = OnceLock::new();
/// The count last seen.
static RUNNING: AtomicUsize = AtomicUsize::new(0);

pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = match crate::located::RUNNING_GAMES.get(ix) {
      Ok(found) => found,
      Err(err) => return log::warn!("running games: {err}"),
   };
   // SAFETY: runs before Discord's threads, and the detour has the update's
   // two-argument ABI.
   let original = unsafe {
      crate::hook::<ApplyFn>(
         image,
         found.apply,
         apply as *const () as usize,
         "running games",
      )
   };
   if let Some(original) = original {
      let _ = APPLY.set((original, found.count));
      let _ = STARTED.set(Instant::now());
   }
}

/// Whether `CINDERCORD_NO_GAMES` is set, which test runs start with: no game is
/// ever running there, so none shows on the account and Discord's in-game
/// overlay has none to open over.
fn off() -> bool {
   static OFF: OnceLock<bool> = OnceLock::new();
   *OFF.get_or_init(|| std::env::var_os("CINDERCORD_NO_GAMES").is_some())
}

extern "C" fn apply(store: *mut u8, snapshot: *const u8) -> u8 {
   if off() {
      // What the scan found stays allocated, which a short run can afford.
      return 0;
   }
   let &(original, count) = APPLY.wait();
   // SAFETY: the trampoline runs the original update with Discord's arguments.
   let changed = unsafe { original(store, snapshot) };
   // SAFETY: the update just wrote its store, which holds the list's length at
   // the offset the locator read from it.
   let running = unsafe { store.add(count).cast::<usize>().read_unaligned() };
   if news(&RUNNING, running) && surfaces::any(Surface::Games, CHANGED) {
      report(None);
   }
   changed
}

/// Whether `running` is a count that differs from the one `seen` holds, which
/// it then replaces.
fn news(seen: &AtomicUsize, running: usize) -> bool {
   running <= MOST && seen.swap(running, Ordering::AcqRel) != running
}

/// A count and the one listener to tell, `None` for all.
type Told = (usize, Option<SurfaceListener>);

/// Hands the count `seen` holds to the worker. It is read under the lock, so
/// none that is queued is older than the one before it.
fn queue(
   tell: &Mutex<Option<mpsc::Sender<Told>>>,
   seen: &AtomicUsize,
   only: Option<SurfaceListener>,
) {
   let mut tell = tell.lock().unwrap_or_else(PoisonError::into_inner);
   let running = seen.load(Ordering::Acquire);
   if tell.as_ref().is_some_and(|tell| tell.send((running, only)).is_err()) {
      *tell = None;
   }
}

/// Tells `only`, or every listener, the count off Discord's thread.
fn report(only: Option<SurfaceListener>) {
   static TELL: Mutex<Option<mpsc::Sender<Told>>> = Mutex::new(None);
   let mut tell = TELL.lock().unwrap_or_else(PoisonError::into_inner);
   if tell.is_none() {
      let (tx, rx) = mpsc::channel::<Told>();
      let worker = std::thread::Builder::new()
         .name("sunbird-games".to_owned())
         .spawn(move || {
            while let Ok((running, only)) = rx.recv() {
               match only {
                  Some(listener) => surfaces::fire_event(&listener, &payload(running)),
                  None => surfaces::emit(Surface::Games, CHANGED, &payload(running)),
               }
            }
         });
      match worker {
         Ok(_) => *tell = Some(tx),
         Err(err) => return log::warn!("running games: no worker: {err}"),
      }
   }
   drop(tell);
   queue(&TELL, &RUNNING, only);
}

fn payload(running: usize) -> String {
   serde_json::json!({ "running": running }).to_string()
}

/// The area has no operations.
pub fn call(call: &SurfaceCall<'_>) -> Result<String, SurfaceError> {
   Err(surfaces::unhooked(Surface::Games, call.op))
}

/// Starts `listener`'s events, refusing kinds this build does not hook.
pub fn listened(listener: &SurfaceListener) -> Result<(), SurfaceError> {
   if listener.kind != CHANGED || APPLY.get().is_none() {
      return Err(surfaces::unhooked(Surface::Games, &listener.kind));
   }
   if RUNNING.load(Ordering::Acquire) > 0 && STARTED.get().is_some_and(|at| at.elapsed() < STARTUP) {
      report(Some(listener.clone()));
   }
   Ok(())
}

/// Nothing to stop, since the detour only reports to listeners there are.
pub const fn unlistened(_listener: &SurfaceListener) {}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn only_a_changed_count_is_news() {
      let seen = AtomicUsize::new(0);
      assert!(!news(&seen, 0));
      assert!(news(&seen, 1));
      assert!(!news(&seen, 1));
      assert!(news(&seen, 2));
      assert!(!news(&seen, MOST + 1));
      assert!(news(&seen, 0));
   }

   #[test]
   fn a_count_that_waited_is_the_newest() {
      let (tx, rx) = mpsc::channel();
      let (tell, seen) = (Mutex::new(Some(tx)), AtomicUsize::new(1));
      std::thread::scope(|scope| {
         let held = tell.lock().unwrap();
         scope.spawn(|| queue(&tell, &seen, None));
         // Long enough for the other thread to wait at the lock.
         std::thread::sleep(Duration::from_millis(50));
         seen.store(0, Ordering::Release);
         drop(held);
      });
      assert_eq!(rx.recv().map(|(running, _)| running), Ok(0));
   }

   #[test]
   fn the_payload_names_the_count() {
      assert_eq!(payload(2), r#"{"running":2}"#);
   }
}
