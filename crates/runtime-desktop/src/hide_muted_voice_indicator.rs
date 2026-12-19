//! Muted voice channels stop lighting their server's activity badge. For the
//! `hide-muted-voice-indicator` tweak
//! ([`phoenix_sigs::locate::hide_muted_voice_indicator`]).
//!
//! The server media state already leaves muted channels out of its voice and
//! stream flags. Its embedded activity lookup only asks whether the user can
//! see an activity's channel, so the hook redirects that one call: while held,
//! a channel the user muted fails the test too, through the same
//! `is_channel_muted` the media state calls for voice and streams.

use std::{
   ffi::c_void,
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
};

use phoenix_sigs::locate::hide_muted_voice_indicator;

/// `fn(ctx, channel) -> bool`, the shape of both channel tests: the context
/// the media state selector holds and a channel id, true in `al`.
type ChannelTestFn = unsafe extern "C" fn(*const c_void, u64) -> u8;

static VIEW: OnceLock<ChannelTestFn> = OnceLock::new();
static MUTED: OnceLock<ChannelTestFn> = OnceLock::new();
static READY: AtomicBool = AtomicBool::new(false);
static ON: AtomicBool = AtomicBool::new(false);
/// Plugins holding the tweak.
static HOLDERS: Mutex<usize> = Mutex::new(0);

/// Hooks this build's activity channel test, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   let gate = match crate::located::get("hide_muted_voice_indicator::activity_gate", || {
      hide_muted_voice_indicator::activity_gate(ix)
   }) {
      Ok(gate) => gate,
      Err(err) => {
         log::warn!("muted voice indicator: {err}");
         return;
      },
   };
   let image = match phoenix_runtime::target() {
      Ok(image) => image,
      Err(err) => {
         log::warn!("muted voice indicator: {err}");
         return;
      },
   };
   // SAFETY: `gate.muted` is the selector's own `is_channel_muted`, called
   // with the same context and channel id as `can_view`.
   let muted = unsafe { std::mem::transmute::<usize, ChannelTestFn>(gate.muted) };
   let _ = MUTED.set(muted);
   let detour = view_detour as *const () as usize;
   // SAFETY: runs before Discord's threads; `detour` has `can_view`'s ABI.
   let Some(view) = (unsafe {
      crate::hook_call::<ChannelTestFn>(&image, gate.site, detour, "muted voice indicator")
   }) else {
      return;
   };
   let _ = VIEW.set(view);
   READY.store(true, Ordering::Release);
   log::info!("muted voice indicator: hooked the activity channel test @ {:#x}", gate.site);
}

/// Takes a hold. False when this build's test was not hooked.
pub fn acquire() -> bool {
   if !READY.load(Ordering::Acquire) {
      return false;
   }
   let mut holders = HOLDERS.lock().unwrap_or_else(PoisonError::into_inner);
   *holders += 1;
   ON.store(true, Ordering::Release);
   // Held through the store, so a release cannot turn it off in between.
   drop(holders);
   true
}

/// Drops a hold [`acquire`] took, counting muted channels again after the last.
pub fn release() {
   let mut holders = HOLDERS.lock().unwrap_or_else(PoisonError::into_inner);
   if *holders == 0 {
      return;
   }
   *holders -= 1;
   if *holders == 0 {
      ON.store(false, Ordering::Release);
   }
   drop(holders);
}

/// `can_view`, failing for a muted channel while held.
unsafe extern "C" fn view_detour(ctx: *const c_void, channel: u64) -> u8 {
   let view = *VIEW.wait();
   // SAFETY: forwards to Discord's test with its arguments.
   let visible = unsafe { view(ctx, channel) } & 1;
   if visible == 0 || !ON.load(Ordering::Acquire) {
      return visible;
   }
   let Some(muted) = MUTED.get() else {
      return visible;
   };
   // SAFETY: the selector calls `is_channel_muted` with this context and a
   // channel id right after `can_view` passes, on the same thread.
   let muted = unsafe { muted(ctx, channel) } & 1;
   visible & !muted & 1
}
