//! Keeps Discord's local RPC server from starting, for the `no-rpc` tweak
//! ([`phoenix_sigs::locate::rpc_server`]).
//!
//! The server is one async block an account. While held its `Future::poll`
//! answers `Poll::Ready(())`, as it does on its own where no pipe or port is
//! free, so neither opens. A server already running ends the same way when it is
//! next polled, by the next connection at the latest, which it never answers,
//! and dropping it lets go of what it opened. Discord starts it once an account
//! signs in and never again, so letting go of the hold needs a restart.

use std::{
   ffi::c_void,
   sync::{
      OnceLock,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
};

use phoenix_hook::image::Image;
use phoenix_sigs::locate::rpc_server;

/// `fn(this, cx) -> Poll<()>`.
type PollFn = unsafe extern "C-unwind" fn(*mut c_void, *mut c_void) -> u8;

/// `Poll::Ready(())`.
const READY: u8 = 0;

static ORIGINAL: OnceLock<PollFn> = OnceLock::new();
static ON: AtomicBool = AtomicBool::new(false);

pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let poll = match crate::located::get("rpc_server::server_poll", || rpc_server::server_poll(ix)) {
      Ok(poll) => poll,
      Err(err) => return log::warn!("no rpc: {err}"),
   };
   // SAFETY: runs before Discord's threads, and the detour has a poll's ABI.
   let hooked = unsafe { crate::hook::<PollFn>(image, poll, detour as *const () as usize, "no rpc") };
   if let Some(original) = hooked {
      let _ = ORIGINAL.set(original);
      log::info!("no rpc: hooked the local RPC server @ {poll:#x}");
   }
}

pub fn ready() -> bool {
   ORIGINAL.get().is_some()
}

pub fn enable(on: bool) {
   ON.store(on, Ordering::Release);
}

unsafe extern "C-unwind" fn detour(this: *mut c_void, cx: *mut c_void) -> u8 {
   if ON.load(Ordering::Acquire) {
      return READY;
   }
   // SAFETY: the trampoline runs the original poll with its arguments.
   unsafe { ORIGINAL.wait()(this, cx) }
}
