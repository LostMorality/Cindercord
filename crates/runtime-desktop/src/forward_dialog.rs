//! Tells plugins which message the forward dialog opens on
//! ([`phoenix_sigs::locate::forward_dialog`]), as nothing in the dialog has the
//! message's ID when all it holds is files.

use std::{
   ffi::c_void,
   sync::OnceLock,
};

use phoenix_hook::image::Image;
use phoenix_runtime::Surface;
use phoenix_sigs::locate::forward_dialog::{
   MESSAGE,
   PICKED,
};

/// The `decorations` event: `{channel, message, picked}`.
pub const KIND: &str = "forward-dialog";

/// `open(state, has_channel, channel, subject, source, source_len, quoted,
/// client, app)`.
type OpenFn = unsafe extern "C" fn(
   *mut c_void,
   u64,
   u64,
   *const u8,
   *const u8,
   usize,
   *const c_void,
   *mut c_void,
   *mut c_void,
) -> usize;

static OPEN: OnceLock<OpenFn> = OnceLock::new();
static PICKED_AT: OnceLock<usize> = OnceLock::new();

pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = match crate::located::FORWARD_DIALOG.get(ix) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("forward dialog: {err}");
         return;
      },
   };
   let _ = PICKED_AT.set(found.picked);
   // SAFETY: runs before Discord's threads, and the detour has the function's
   // ABI.
   if let Some(orig) = unsafe {
      crate::hook::<OpenFn>(
         image,
         found.func,
         open_detour as *const () as usize,
         "forward dialog",
      )
   } {
      let _ = OPEN.set(orig);
      log::info!("forward dialog: hooked @ {:#x}", found.func);
   }
}

pub fn ready() -> bool {
   OPEN.get().is_some()
}

/// Says which message `subject` is, if it is one.
///
/// # Safety
/// `subject` is the opener's own argument.
unsafe fn tell(channel: Option<u64>, subject: *const u8) {
   /// The first ID there can be, far above any address.
   const FIRST: u64 = 1 << 52;
   let listeners = crate::surfaces::of(Surface::Decorations, KIND);
   if listeners.is_empty() {
      return;
   }
   // SAFETY: the subject begins with its tag.
   let tag = unsafe { subject.cast::<u64>().read_unaligned() };
   let at = match tag {
      MESSAGE => Some(8),
      PICKED => PICKED_AT.get().copied(),
      _ => None,
   };
   // SAFETY: one with this tag has the ID there.
   let message = at
      .map(|at| unsafe { subject.add(at).cast::<u64>().read_unaligned() })
      .filter(|message| *message >= FIRST);
   let payload = serde_json::json!({
      "channel": channel.map(|channel| channel.to_string()),
      "message": message.map(|message| message.to_string()),
      "picked": tag == PICKED,
   })
   .to_string();
   for listener in listeners {
      crate::surfaces::fire_event(&listener, &payload);
   }
}

unsafe extern "C" fn open_detour(
   state: *mut c_void,
   has_channel: u64,
   channel: u64,
   subject: *const u8,
   source: *const u8,
   source_len: usize,
   quoted: *const c_void,
   client: *mut c_void,
   app: *mut c_void,
) -> usize {
   let _ = std::panic::catch_unwind(|| {
      if !subject.is_null() {
         // SAFETY: Discord's own argument.
         unsafe { tell((has_channel & 1 != 0).then_some(channel), subject) };
      }
   });
   // SAFETY: forwards Discord's own arguments.
   unsafe {
      OPEN.wait()(
         state,
         has_channel,
         channel,
         subject,
         source,
         source_len,
         quoted,
         client,
         app,
      )
   }
}
