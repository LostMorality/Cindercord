//! Copy Message Link copies a discord.com link whichever build (PTB, Canary)
//! runs. For the `normalize-message-links` tweak
//! ([`phoenix_sigs::locate::normalize_message_links`]).
//!
//! Redirects the channel link builder's one call that joins the build's web
//! base URL and the `/channels/...` path, so that while held a
//! `canary.discord.com` or `ptb.discord.com` base is joined as
//! `discord.com`. Message links extend the channel link, so they follow.

use std::sync::{
   Mutex,
   OnceLock,
   PoisonError,
   atomic::{
      AtomicBool,
      Ordering,
   },
};

use phoenix_sigs::locate::normalize_message_links;

/// `fn(out: &mut String, base: &str, path: &str) -> &mut String`, the strs
/// split into pointer and length.
type JoinFn = unsafe extern "C" fn(*mut u8, *const u8, usize, *const u8, usize) -> *mut u8;

const SCHEME: &[u8] = b"https://";
const HOST: &[u8] = b"discord.com";
/// The build subdomains the original plugin strips.
const BUILDS: [&[u8]; 2] = [b"canary.", b"ptb."];

static JOIN: OnceLock<JoinFn> = OnceLock::new();
static READY: AtomicBool = AtomicBool::new(false);
static ON: AtomicBool = AtomicBool::new(false);
/// Plugins holding the tweak.
static HOLDERS: Mutex<usize> = Mutex::new(0);

/// Hooks this build's join, from [`crate::prepare`].
pub fn install(ix: &crate::located::LazyIndex<'_>) {
   let site = match crate::located::get("normalize_message_links::channel_link_join", || {
      normalize_message_links::channel_link_join(ix)
   }) {
      Ok(site) => site,
      Err(err) => {
         log::warn!("message link host: {err}");
         return;
      },
   };
   let image = match phoenix_runtime::target() {
      Ok(image) => image,
      Err(err) => {
         log::warn!("message link host: {err}");
         return;
      },
   };
   let detour = join_detour as *const () as usize;
   // SAFETY: runs before Discord's threads; `detour` has the join's ABI.
   let Some(join) =
      (unsafe { crate::hook_call::<JoinFn>(&image, site, detour, "message link host") })
   else {
      return;
   };
   let _ = JOIN.set(join);
   READY.store(true, Ordering::Release);
   log::info!("message link host: hooked the join @ {site:#x}");
}

/// Takes a hold. False when this build's join was not hooked.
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

/// Drops a hold [`acquire`] took, copying the build's own host after the last.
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

/// `base` with a PTB or Canary subdomain dropped, or `None` when it has none.
fn normalized(base: &[u8]) -> Option<Vec<u8>> {
   let host = base.strip_prefix(SCHEME)?;
   let rest = BUILDS
      .iter()
      .find_map(|build| host.strip_prefix(*build))
      .filter(|rest| rest.starts_with(HOST))?;
   let after = &rest[HOST.len()..];
   if !matches!(after.first(), None | Some(b'/' | b':')) {
      return None;
   }
   Some([SCHEME, rest].concat())
}

unsafe extern "C" fn join_detour(
   out: *mut u8,
   base: *const u8,
   base_len: usize,
   path: *const u8,
   path_len: usize,
) -> *mut u8 {
   let join = *JOIN.wait();
   if ON.load(Ordering::Acquire) && !base.is_null() {
      // SAFETY: the join's base is a `&str` Discord passes as pointer and
      // length.
      let bytes = unsafe { std::slice::from_raw_parts(base, base_len) };
      if let Some(base) = normalized(bytes) {
         // SAFETY: Discord's join with its own arguments and a valid UTF-8
         // base, which it only reads during the call.
         return unsafe { join(out, base.as_ptr(), base.len(), path, path_len) };
      }
   }
   // SAFETY: forwards to Discord's join with its arguments.
   unsafe { join(out, base, base_len, path, path_len) }
}

#[cfg(test)]
mod tests {
   use super::normalized;

   #[test]
   fn drops_build_subdomains() {
      assert_eq!(
         normalized(b"https://canary.discord.com").as_deref(),
         Some(&b"https://discord.com"[..])
      );
      assert_eq!(
         normalized(b"https://ptb.discord.com/").as_deref(),
         Some(&b"https://discord.com/"[..])
      );
   }

   #[test]
   fn keeps_other_hosts() {
      assert_eq!(normalized(b"https://discord.com"), None);
      assert_eq!(normalized(b"https://canary.discord.company"), None);
      assert_eq!(normalized(b"https://staging.discord.co"), None);
      assert_eq!(normalized(b"http://ptb.discord.com"), None);
   }
}
