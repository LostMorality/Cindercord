//! `CINDERCORD_QUIET` keeps a test run behind the windows in use: Discord's
//! calls that raise its window do nothing, and Windows may not activate it
//! unless the mouse really clicks it.
//!
//! A number of seconds holds it back only that long, for a copy its user goes
//! back to from the taskbar. Any other value holds it for the whole run. What
//! the debug shell does later holds it back again for a moment, since Discord
//! comes to the front for a link.

use std::{
   ffi::{
      CStr,
      c_void,
   },
   sync::{
      LazyLock,
      atomic::{
         AtomicU64,
         AtomicUsize,
         Ordering,
      },
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_hook::image::Image;

/// The user32 calls that bring a window to the front.
const RAISING: [&CStr; 2] = [c"SetForegroundWindow", c"SetActiveWindow"];

/// The hook Windows asks before it activates, moves or closes a window.
const WH_CBT: i32 = 5;
const HCBT_ACTIVATE: i32 = 5;

type HookProc = unsafe extern "system" fn(i32, usize, isize) -> isize;

/// `CBTACTIVATESTRUCT`.
#[repr(C)]
struct Activation {
   by_mouse: i32,
   active:   isize,
}

#[link(name = "user32")]
unsafe extern "system" {
   fn SetWindowsHookExW(id: i32, proc: HookProc, module: *mut c_void, thread: u32) -> *mut c_void;
   fn UnhookWindowsHookEx(hook: *mut c_void) -> i32;
   fn CallNextHookEx(hook: *mut c_void, code: i32, wparam: usize, lparam: isize) -> isize;
   fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
   fn GetCurrentThreadId() -> u32;
   fn GetModuleHandleW(name: *const u16) -> *mut c_void;
   fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
}

static START: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Milliseconds after [`START`] at which Discord stops being held back.
static UNTIL: AtomicU64 = AtomicU64::new(0);

/// The two calls themselves, in the order of [`RAISING`].
static REAL: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];

fn millis(time: Duration) -> u64 {
   u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
}

fn over() -> bool {
   millis(START.elapsed()) >= UNTIL.load(Ordering::Acquire)
}

/// Holds Discord back `time` from now at least, in a run that started so.
pub fn hold(time: Duration) {
   let until = millis(START.elapsed()).saturating_add(millis(time));
   UNTIL.fetch_max(until, Ordering::AcqRel);
}

/// Stands in for the call at `CALL` in [`RAISING`]: no window is raised while
/// the run is held back.
extern "system" fn refuse<const CALL: usize>(window: isize) -> isize {
   let real = REAL[CALL].load(Ordering::Acquire);
   if real == 0 || !over() {
      return 0;
   }
   // SAFETY: user32's own function, which takes one window handle.
   let real =
      unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(isize) -> isize>(real) };
   // SAFETY: the caller's own argument.
   unsafe { real(window) }
}

/// Refuses any activation the mouse didn't ask for, while the run is held
/// back.
unsafe extern "system" fn stay_behind_start(code: i32, wparam: usize, lparam: isize) -> isize {
   if over() {
      // SAFETY: passes the call on unchanged; Windows ignores the hook handle.
      return unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) };
   }
   // SAFETY: the same call, forwarded.
   unsafe { stay_behind(code, wparam, lparam) }
}

/// Refuses any activation the mouse didn't ask for.
unsafe extern "system" fn stay_behind(code: i32, wparam: usize, lparam: isize) -> isize {
   if code == HCBT_ACTIVATE && lparam != 0 {
      // SAFETY: for this code `lparam` points at a `CBTACTIVATESTRUCT`.
      let activation = unsafe { &*(lparam as *const Activation) };
      if activation.by_mouse == 0 {
         return 1;
      }
   }
   // SAFETY: passes the call on unchanged; Windows ignores the hook handle.
   unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

/// Keeps a thread's windows from being activated until dropped.
pub struct Behind(*mut c_void);

impl Behind {
   /// For the thread `window` belongs to. A null window holds nothing.
   pub fn window(window: *mut c_void) -> Self {
      // SAFETY: a query, with no process id asked for.
      let thread = unsafe {
         GetWindowThreadProcessId(
            window.expose_provenance().cast_signed(),
            std::ptr::null_mut(),
         )
      };
      Self::thread(thread, stay_behind)
   }

   fn thread(thread: u32, proc: HookProc) -> Self {
      if thread == 0 {
         return Self(std::ptr::null_mut());
      }
      // SAFETY: a thread of this process, and a callback that outlives it.
      Self(unsafe { SetWindowsHookExW(WH_CBT, proc, std::ptr::null_mut(), thread) })
   }
}

impl Drop for Behind {
   fn drop(&mut self) {
      if !self.0.is_null() {
         // SAFETY: the hook this set, removed once.
         unsafe { UnhookWindowsHookEx(self.0) };
      }
   }
}

pub fn install(image: &Image<'_>) {
   let Some(quiet) = std::env::var_os("CINDERCORD_QUIET") else {
      return;
   };
   let seconds = quiet
      .to_str()
      .and_then(|value| value.parse().ok())
      .filter(|seconds| *seconds > 1);
   hold(seconds.map_or(Duration::MAX, Duration::from_secs));
   // Discord opens its windows on the thread that loads it.
   // SAFETY: no preconditions.
   let behind = Behind::thread(unsafe { GetCurrentThreadId() }, stay_behind_start);
   log::info!("[quiet] staying behind: {}", !behind.0.is_null());
   // Held for the whole run.
   std::mem::forget(behind);
   let user32: Vec<u16> = "user32.dll\0".encode_utf16().collect();
   let stand_ins = [refuse::<0> as *const () as usize, refuse::<1> as *const () as usize];
   for ((name, stand_in), real) in RAISING.into_iter().zip(stand_ins).zip(&REAL) {
      // SAFETY: both names are NUL-terminated and live across the calls.
      let target =
         unsafe { GetProcAddress(GetModuleHandleW(user32.as_ptr()), name.as_ptr().cast()) }
            as usize;
      if target == 0 {
         continue;
      }
      real.store(target, Ordering::Release);
      let writes: Vec<_> = image
         .pointers_to(target)
         .into_iter()
         .map(|slot| (slot, stand_in))
         .collect();
      // SAFETY: the slots are aligned words holding the import's address, and
      // the stand-in takes the same single argument in the same register.
      match unsafe { phoenix_hook::image::swap_words(&writes) } {
         Ok(old) => log::info!("[quiet] {name:?}: {} import slot(s) held back", old.len()),
         Err(err) => log::warn!("[quiet] {name:?}: {err}"),
      }
   }
}
