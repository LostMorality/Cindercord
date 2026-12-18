//! The `presence` surface (B10): presence and activities, identify
//! properties, voice state and member requests. Needs `hooks`. See
//! `work/w2-contract.md` for its operations and events.

use phoenix_runtime::{
   Surface,
   SurfaceCall,
   SurfaceError,
   SurfaceListener,
};

use crate::surfaces::unhooked;

/// Runs `call`, answering JSON.
pub fn call(call: &SurfaceCall<'_>) -> Result<String, SurfaceError> {
   Err(unhooked(Surface::Presence, call.op))
}

/// Starts `listener`'s events, refusing kinds this build does not hook.
pub fn listened(listener: &SurfaceListener) -> Result<(), SurfaceError> {
   Err(unhooked(Surface::Presence, &listener.kind))
}

/// Stops what [`listened`] started.
pub const fn unlistened(_listener: &SurfaceListener) {}
