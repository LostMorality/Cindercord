//! Dispatches Discord's own GPUI unit actions by name, the ones its keymap
//! binds keystrokes to, read off its action registry with their own vtables
//! ([`phoenix_sigs::locate::gpui_action::actions`]).
//!
//! The main window gets each action the way `App::dispatch_action` hands one
//! to the active window, through `Window::dispatch_action`, which runs it on
//! the focused element once the window's update ends. That needs the live
//! `&mut Window`, so a dispatch waits for the main window's next overlay
//! render, which it asks for. Going through the active window instead would
//! miss a window that has no keyboard focus, as on a compositor without a
//! keyboard.

use std::{
   ffi::c_void,
   mem,
   ptr::{
      self,
      NonNull,
   },
   sync::{
      Mutex,
      MutexGuard,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicU64,
         Ordering,
      },
      mpsc,
   },
   time::Duration,
};

use phoenix_runtime::discord::DiscordError;
use phoenix_sigs::locate::gpui_action::Actions;

/// `Window::dispatch_action(&mut Window, Box<dyn Action>, &mut App)`: the
/// Window, the box's data and vtable, then the App, which every desktop ABI
/// passes in the registers Discord's Rust ABI does.
type DispatchFn = unsafe extern "C" fn(
   window: *mut c_void,
   data: *mut c_void,
   vtable: *const c_void,
   app: *mut c_void,
);

static ACTIONS: OnceLock<(Actions, DispatchFn)> = OnceLock::new();

type Task = Box<dyn FnOnce(*mut c_void, *mut c_void) -> Result<(), DiscordError> + Send>;

struct Pending {
   id:   u64,
   task: Task,
   done: mpsc::Sender<Result<(), DiscordError>>,
}

static PENDING: Mutex<Vec<Pending>> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(0);
/// What the window has focused right now, 0 for nothing.
static NOW: AtomicU64 = AtomicU64::new(0);

/// The focus id the main window had first, which is Discord's own view under
/// everything, then the ones it had last, the newest at the end.
static FOCUSED: Mutex<Vec<u64>> = Mutex::new(Vec::new());
/// How many of them are kept.
const FOCUSED_MAX: usize = 4;

/// How long a dispatch waits for the main window to render.
const WAIT: Duration = Duration::from_secs(5);
/// How long it waits on a targeted redraw before redrawing every window.
const NUDGE: Duration = Duration::from_millis(500);

pub fn install(ix: &crate::located::LazyIndex<'_>) {
   match crate::located::GPUI_ACTIONS.get(ix) {
      Ok(found) => {
         // SAFETY: the located dispatch, whose signature `DispatchFn` spells.
         let dispatch = unsafe { mem::transmute::<usize, DispatchFn>(found.dispatch) };
         log::info!("gpui actions: {found}");
         let _ = ACTIONS.set((found, dispatch));
      },
      Err(err) => log::warn!("gpui actions: {err}"),
   }
}

/// Every unit action Discord registers, by name.
pub fn names() -> Vec<&'static str> {
   ACTIONS.get().map_or_else(Vec::new, |(actions, _)| {
      actions
         .units
         .iter()
         .map(|unit| unit.name.as_str())
         .collect()
   })
}

fn pending() -> MutexGuard<'static, Vec<Pending>> {
   PENDING.lock().unwrap_or_else(PoisonError::into_inner)
}

fn focused() -> MutexGuard<'static, Vec<u64>> {
   FOCUSED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether keys go to something other than the window itself, which is what a
/// text box takes from it.
pub fn typing() -> bool {
   let id = NOW.load(Ordering::Relaxed);
   id != 0 && focused().first() != Some(&id)
}

/// Notes what `window` has focused, for [`dispatch`].
///
/// # Safety
///
/// `window` is a live `&mut Window` in one of its renders.
unsafe fn note_focus(window: *const c_void) {
   // SAFETY: forwarded from the caller.
   let id = unsafe { crate::composer::draft::window_focus(window) };
   NOW.store(id, Ordering::Relaxed);
   let mut kept = focused();
   if id == 0 || kept.last() == Some(&id) {
      return;
   }
   if kept.first() == Some(&id) {
      return;
   }
   kept.retain(|&old| old != id);
   kept.push(id);
   if kept.len() > FOCUSED_MAX {
      kept.remove(1);
   }
}

/// Hands the main window the unit action `name` and returns once it has it.
/// Its handlers run when the window's update ends.
///
/// Discord handles its actions below the root, and a press on something that
/// takes no focus, such as a modal of ours, leaves the window with none, so
/// the action would reach nobody. The last focus is given back then.
pub fn dispatch(name: &str) -> Result<(), DiscordError> {
   dispatch_from(name, &[]).map(|_| ())
}

/// [`dispatch`] from the last focus that is not in `tried`, and says which
/// that was. An element that is gone by now takes no action, so a caller that
/// sees nothing happen adds the focus to `tried` and goes again.
///
/// `None` is a window that had no other focus. With `tried` empty the action
/// still went out, from whatever has focus.
pub fn dispatch_from(name: &str, tried: &[u64]) -> Result<Option<u64>, DiscordError> {
   let (actions, dispatch) = ACTIONS.get().ok_or(DiscordError::NotInBuild {
      what: "GPUI's action dispatch",
   })?;
   let vtable = actions
      .unit(name)
      .ok_or(DiscordError::NotInBuild {
         what: "a unit action by that name",
      })?
      .vtable;
   let tried = tried.to_vec();
   let (used, from) = mpsc::channel();
   with_window(move |window, app| {
      let last = untried(&focused(), &tried);
      let _ = used.send(last);
      match last {
         // SAFETY: the caller's live Window, and an id it had focused.
         Some(last) => unsafe {
            crate::composer::draft::restore_focus(window, last, !tried.is_empty());
         },
         None if !tried.is_empty() => return Ok(()),
         None => {},
      }
      // SAFETY: the caller's live Window and App. A unit's box is a dangling
      // pointer and its vtable, which reports size 0, so the window owns and
      // later drops a box that holds no allocation.
      unsafe {
         dispatch(
            window,
            NonNull::<u8>::dangling().as_ptr().cast(),
            ptr::with_exposed_provenance(vtable),
            app,
         );
      }
      Ok(())
   })?;
   Ok(from.try_recv().ok().flatten())
}

/// The one of `kept` to go for after `tried`: the newest, then the first,
/// then the rest from the newest back.
fn untried(kept: &[u64], tried: &[u64]) -> Option<u64> {
   let newest = kept.last();
   newest
      .into_iter()
      .chain(kept.first())
      .chain(kept.iter().rev())
      .find(|id| !tried.contains(id))
      .copied()
}

/// Runs one action in the main window's next overlay render.
pub fn with_window(
   task: impl FnOnce(*mut c_void, *mut c_void) -> Result<(), DiscordError> + Send + 'static,
) -> Result<(), DiscordError> {
   let id = NEXT.fetch_add(1, Ordering::Relaxed);
   let (done, taken) = mpsc::channel();
   pending().push(Pending {
      id,
      task: Box::new(task),
      done,
   });
   // macOS has drawn no overlay after the targeted redraw while the
   // shortcuts dialog was open, so a whole-window redraw follows.
   let asked = crate::redraw::invalidate(&[crate::redraw::Target::Overlays]);
   if asked && let Ok(result) = taken.recv_timeout(NUDGE) {
      return result;
   }
   crate::accessories::invalidate_discord_windows();
   if let Ok(result) = taken.recv_timeout(WAIT) {
      return result;
   }
   let mut queue = pending();
   if let Some(at) = queue.iter().position(|action| action.id == id) {
      queue.remove(at);
      return Err(DiscordError::NoWindow);
   }
   // Already claimed on the UI thread. Never report a cancelled share and
   // then start it after the caller gave up.
   drop(queue);
   taken.recv().unwrap_or(Err(DiscordError::NoWindow))
}

/// Hands the main window the actions waiting for it.
///
/// # Safety
///
/// `window` and `app` are the main window's live `&mut Window` and `&mut App`
/// in its overlay render, on GPUI's UI thread.
pub unsafe fn deliver(window: *mut c_void, app: *mut c_void) {
   if window.is_null() || app.is_null() {
      return;
   }
   // SAFETY: the caller's live Window.
   unsafe { note_focus(window) };
   let waiting = mem::take(&mut *pending());
   for Pending { task, done, .. } in waiting {
      let _ = done.send(task(window, app));
   }
}

#[cfg(test)]
mod tests {
   use super::untried;

   #[test]
   fn goes_from_the_newest_focus_to_the_first_then_back() {
      let kept = [1, 2, 3, 4];
      let mut tried = Vec::new();
      while let Some(next) = untried(&kept, &tried) {
         tried.push(next);
      }
      assert_eq!(tried, [4, 1, 3, 2]);
      assert_eq!(untried(&[], &[]), None);
   }
}
