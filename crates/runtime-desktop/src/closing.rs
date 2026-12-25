//! Tells plugins that Discord closes (`stop-handler.stopping`).
//!
//! From the last code of its own the process runs: `RtlExitUserProcess` on
//! Windows,
//! which every exit but a kill or a crash goes through while the other
//! threads still run, and `_exit` elsewhere, with `atexit` for a system
//! where that can't be hooked (macOS, whose loader interposes `_exit`).

use std::{
   sync::atomic::{
      AtomicU32,
      Ordering,
   },
   time::Duration,
};

/// How long closing waits for every plugin together.
const LIMIT: Duration = Duration::from_secs(1);

/// The process that installed this, 0 once its plugins were told. A forked
/// child has the memory and not the threads, and leaves through `_exit` too.
static ARMED: AtomicU32 = AtomicU32::new(0);

/// Tells the plugins, the first time only.
pub fn now() {
   if ARMED
      .compare_exchange(std::process::id(), 0, Ordering::AcqRel, Ordering::Acquire)
      .is_ok()
   {
      let _ = std::panic::catch_unwind(tell);
   }
}

#[cfg(not(test))]
fn tell() {
   phoenix_runtime::closing(LIMIT);
}

pub fn install() {
   ARMED.store(std::process::id(), Ordering::Release);
   #[cfg(unix)]
   {
      unsafe extern "C" {
         fn atexit(callback: extern "C" fn()) -> i32;
      }
      extern "C" fn leaving() {
         now();
      }
      // SAFETY: `leaving` lives as long as the process, which never unloads
      // this library.
      unsafe { atexit(leaving) };
   }
   #[cfg(any(windows, target_os = "linux"))]
   crate::health::record(
      "plugin_stop_on_close",
      crate::health::Kind::Feature,
      exit::hook(),
   );
}

#[cfg(any(windows, target_os = "linux"))]
mod exit {
   use std::{
      ffi::c_void,
      ptr::{
         NonNull,
         null_mut,
      },
      sync::atomic::{
         AtomicPtr,
         Ordering,
      },
   };

   use phoenix_hook::Inline;

   type Exit = unsafe extern "system" fn(i32) -> !;

   static EXIT: AtomicPtr<c_void> = AtomicPtr::new(null_mut());

   #[cfg(windows)]
   fn find() -> *mut c_void {
      #[link(name = "kernel32")]
      unsafe extern "system" {
         fn GetModuleHandleW(name: *const u16) -> *mut c_void;
         fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
      }
      let ntdll: Vec<u16> = "ntdll.dll".encode_utf16().chain([0]).collect();
      // SAFETY: NUL-terminated names; every process has ntdll.
      unsafe {
         GetProcAddress(
            GetModuleHandleW(ntdll.as_ptr()),
            c"RtlExitUserProcess".as_ptr().cast(),
         )
      }
   }

   #[cfg(target_os = "linux")]
   fn find() -> *mut c_void {
      // SAFETY: a NUL-terminated name.
      unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"_exit".as_ptr()) }
   }

   pub fn hook() -> Result<(), String> {
      let target = NonNull::new(find()).ok_or("the system has no exit function to hook")?;
      let detour = NonNull::new((detour as *const ()).cast_mut().cast()).ok_or("no detour")?;
      // SAFETY: the detour has the function's ABI on every system (one word
      // in, no return) and reads the original from the slot sunhook fills
      // before the jump goes in.
      unsafe { Inline::attach_into(target, detour, &EXIT) }
         .map(drop)
         .map_err(|err| err.to_string())
   }

   unsafe extern "system" fn detour(status: i32) -> ! {
      super::now();
      // SAFETY: sunhook stores the original before the jump goes in.
      let original =
         unsafe { std::mem::transmute::<*mut c_void, Exit>(EXIT.load(Ordering::Acquire)) };
      // SAFETY: forwards the caller's argument unchanged.
      unsafe { original(status) }
   }
}

#[cfg(test)]
const MARK: &str = "SUNBIRD_TEST_CLOSING";

/// Leaves a mark in place of telling plugins, which a test process has none of.
#[cfg(test)]
fn tell() {
   if let Some(mark) = std::env::var_os(MARK) {
      let _ = std::fs::write(mark, LIMIT.as_millis().to_string());
   }
}

#[cfg(all(test, any(windows, target_os = "linux")))]
mod tests {
   use std::process::Command;

   use super::*;

   /// Run by the test below in a process of its own, which it ends.
   #[test]
   fn child() {
      if std::env::var_os(MARK).is_some() {
         exit::hook().expect("the exit function takes a hook");
         ARMED.store(std::process::id(), Ordering::Release);
         std::process::exit(7);
      }
   }

   #[test]
   fn a_process_that_exits_tells_first() {
      let mark = std::env::temp_dir().join(format!("sunbird-closing-{}", std::process::id()));
      let status = Command::new(std::env::current_exe().expect("the test's own path"))
         .args(["--exact", "closing::tests::child"])
         .env(MARK, &mark)
         .output()
         .expect("the child runs")
         .status;
      let told = std::fs::read_to_string(&mark);
      let _ = std::fs::remove_file(&mark);
      assert_eq!(status.code(), Some(7));
      assert_eq!(told.ok().as_deref(), Some("1000"));
   }
}
