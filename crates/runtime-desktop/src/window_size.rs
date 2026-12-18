//! Keeps GPUI's drawable size in step with its Win32 window.
//!
//! Discord can open at its saved restored size and maximize a moment later,
//! and now and then the renderer keeps the first size: the window is
//! 1920x1040 but only the old 1260x800 corner is drawn and the rest stays
//! black until the next resize. Posting `WM_SIZE` with the real client size
//! repaints it at full size, so this re-posts the size once when the UI
//! thread is first seen and again whenever a `Zed::Window` on that thread
//! changes size or comes back from minimized.

use std::{
   cell::RefCell,
   ffi::c_void,
   ptr,
   sync::atomic::{
      AtomicBool,
      Ordering,
   },
};

const WM_SIZE: u32 = 0x0005;
const SIZE_RESTORED: usize = 0;
const SIZE_MAXIMIZED: usize = 2;
const EVENT_SYSTEM_MINIMIZEEND: u32 = 0x0017;
const EVENT_OBJECT_LOCATIONCHANGE: u32 = 0x800B;
const WINEVENT_OUTOFCONTEXT: u32 = 0;
const OBJID_WINDOW: i32 = 0;
const CHILDID_SELF: i32 = 0;
const CLASS: &str = "Zed::Window";
const MAX_WINDOWS: usize = 16;
/// Wait for the size to settle so a drag resize posts once, not every frame.
const SETTLE_MS: u32 = 150;

static WATCHING: AtomicBool = AtomicBool::new(false);

thread_local! {
   /// The client size last posted per window, so repeated location events for
   /// an unchanged size post nothing.
   static POSTED: RefCell<Vec<(isize, i32, i32)>> = const { RefCell::new(Vec::new()) };
   /// The pending settle timer on this thread, 0 when none.
   static TIMER: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[repr(C)]
#[derive(Default)]
struct Rect {
   left:   i32,
   top:    i32,
   right:  i32,
   bottom: i32,
}

type WinEventProc = unsafe extern "system" fn(isize, u32, isize, i32, i32, u32, u32);

#[link(name = "kernel32")]
unsafe extern "system" {
   fn GetCurrentThreadId() -> u32;
   fn GetCurrentProcessId() -> u32;
}

#[link(name = "user32")]
unsafe extern "system" {
   fn SetWinEventHook(
      min: u32,
      max: u32,
      module: *mut c_void,
      proc: WinEventProc,
      process: u32,
      thread: u32,
      flags: u32,
   ) -> isize;
   fn EnumThreadWindows(
      thread: u32,
      proc: unsafe extern "system" fn(isize, isize) -> i32,
      param: isize,
   ) -> i32;
   fn GetClassNameW(hwnd: isize, name: *mut u16, len: i32) -> i32;
   fn GetClientRect(hwnd: isize, rect: *mut Rect) -> i32;
   fn IsIconic(hwnd: isize) -> i32;
   fn IsZoomed(hwnd: isize) -> i32;
   fn IsWindowVisible(hwnd: isize) -> i32;
   fn PostMessageW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> i32;
   fn SetTimer(
      hwnd: isize,
      id: usize,
      elapsed: u32,
      proc: Option<unsafe extern "system" fn(isize, u32, usize, u32)>,
   ) -> usize;
   fn KillTimer(hwnd: isize, id: usize) -> i32;
}

/// Starts watching the calling thread's GPUI windows. Call it from the GPUI
/// UI thread; the hook's callbacks are delivered through that thread's
/// message loop. Later calls do nothing.
pub fn watch() {
   if WATCHING.swap(true, Ordering::AcqRel) {
      return;
   }
   // SAFETY: plain Win32 queries and hook registration for this thread; the
   // callback is a static function and the hook lives as long as the process.
   unsafe {
      let thread = GetCurrentThreadId();
      let process = GetCurrentProcessId();
      let hook = SetWinEventHook(
         EVENT_SYSTEM_MINIMIZEEND,
         EVENT_SYSTEM_MINIMIZEEND,
         ptr::null_mut(),
         on_event,
         process,
         thread,
         WINEVENT_OUTOFCONTEXT,
      );
      let moved = SetWinEventHook(
         EVENT_OBJECT_LOCATIONCHANGE,
         EVENT_OBJECT_LOCATIONCHANGE,
         ptr::null_mut(),
         on_event,
         process,
         thread,
         WINEVENT_OUTOFCONTEXT,
      );
      if hook == 0 || moved == 0 {
         log::warn!("window size: could not watch the window (hooks {hook:#x}, {moved:#x})");
      }
      EnumThreadWindows(thread, on_window, 0);
   }
}

unsafe extern "system" fn on_window(hwnd: isize, _: isize) -> i32 {
   // SAFETY: Win32 passes a live window of the enumerated thread.
   unsafe { sync(hwnd) };
   1
}

unsafe extern "system" fn on_event(
   _hook: isize,
   _event: u32,
   hwnd: isize,
   object: i32,
   child: i32,
   _thread: u32,
   _time: u32,
) {
   if hwnd == 0 || object != OBJID_WINDOW || child != CHILDID_SELF {
      return;
   }
   // SAFETY: out-of-context events run on the hooking thread's message loop,
   // so the thread timer below fires on it too. Passing the pending id back
   // restarts that timer instead of adding another.
   let id = unsafe { SetTimer(0, TIMER.get(), SETTLE_MS, Some(on_settled)) };
   TIMER.set(id);
}

unsafe extern "system" fn on_settled(_: isize, _: u32, id: usize, _: u32) {
   // SAFETY: the timer belongs to this thread; the enumeration only visits
   // this thread's windows.
   unsafe {
      KillTimer(0, id);
      TIMER.set(0);
      EnumThreadWindows(GetCurrentThreadId(), on_window, 0);
   }
}

/// Posts the window's real client size when it differs from the last one
/// posted for it.
unsafe fn sync(hwnd: isize) {
   let mut name = [0u16; 32];
   // SAFETY: the buffer and its length match.
   let len = unsafe { GetClassNameW(hwnd, name.as_mut_ptr(), i32::try_from(name.len()).unwrap_or(i32::MAX)) };
   if len <= 0 || String::from_utf16_lossy(&name[..usize::try_from(len).unwrap_or_default()]) != CLASS {
      return;
   }
   // SAFETY: hwnd is a live window; the rect is a valid out pointer.
   let (visible, minimized, zoomed, rect) = unsafe {
      let mut rect = Rect::default();
      let ok = GetClientRect(hwnd, &raw mut rect);
      (IsWindowVisible(hwnd) != 0, IsIconic(hwnd) != 0, IsZoomed(hwnd) != 0, (ok != 0).then_some(rect))
   };
   let Some(rect) = rect else { return };
   let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
   if !visible || minimized || width <= 0 || height <= 0 || width > 0xFFFF || height > 0xFFFF {
      return;
   }
   let changed = POSTED.with_borrow_mut(|posted| {
      match posted.iter_mut().find(|(window, ..)| *window == hwnd) {
         Some(entry) if (entry.1, entry.2) == (width, height) => false,
         Some(entry) => {
            *entry = (hwnd, width, height);
            true
         },
         None => {
            if posted.len() >= MAX_WINDOWS {
               posted.remove(0);
            }
            posted.push((hwnd, width, height));
            true
         },
      }
   });
   if !changed {
      return;
   }
   let kind = if zoomed { SIZE_MAXIMIZED } else { SIZE_RESTORED };
   let size = ((height as isize) << 16) | (width as isize);
   // SAFETY: PostMessage queues WM_SIZE for a window of this thread.
   unsafe { PostMessageW(hwnd, WM_SIZE, kind, size) };
}
