//! `CINDERCORD_QUIET` keeps a test run behind the windows in use: Discord's
//! calls that raise its window do nothing, and Windows may not activate it
//! unless the mouse really clicks it.

use std::ffi::{
   CStr,
   c_void,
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

/// Stands in for both calls: no window was raised.
const extern "system" fn refuse(_window: isize) -> isize {
   0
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
      Self::thread(unsafe {
         GetWindowThreadProcessId(
            window.expose_provenance().cast_signed(),
            std::ptr::null_mut(),
         )
      })
   }

   fn thread(thread: u32) -> Self {
      if thread == 0 {
         return Self(std::ptr::null_mut());
      }
      // SAFETY: a thread of this process, and a callback that outlives it.
      Self(unsafe { SetWindowsHookExW(WH_CBT, stay_behind, std::ptr::null_mut(), thread) })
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
   if std::env::var_os("CINDERCORD_QUIET").is_none() {
      return;
   }
   // Discord opens its windows on the thread that loads it.
   // SAFETY: no preconditions.
   let behind = Behind::thread(unsafe { GetCurrentThreadId() });
   log::info!("[quiet] staying behind: {}", !behind.0.is_null());
   // Held for the whole run.
   std::mem::forget(behind);
   let user32: Vec<u16> = "user32.dll\0".encode_utf16().collect();
   for name in RAISING {
      // SAFETY: both names are NUL-terminated and live across the calls.
      let target =
         unsafe { GetProcAddress(GetModuleHandleW(user32.as_ptr()), name.as_ptr().cast()) }
            as usize;
      if target == 0 {
         continue;
      }
      let writes: Vec<_> = image
         .pointers_to(target)
         .into_iter()
         .map(|slot| (slot, refuse as *const () as usize))
         .collect();
      // SAFETY: the slots are aligned words holding the import's address, and
      // `refuse` takes the same single argument in the same register.
      match unsafe { phoenix_hook::image::swap_words(&writes) } {
         Ok(old) => log::info!("[quiet] {name:?}: {} import slot(s) held back", old.len()),
         Err(err) => log::warn!("[quiet] {name:?}: {err}"),
      }
   }
}
