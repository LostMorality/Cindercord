//! The `menus` surface's `open-link` filter: a web link Discord opens through
//! `ShellExecuteW`, like a clicked link in a message, goes to the listeners
//! first, and one may answer an app link (`apps.open-app-url`'s list) to open
//! instead, as Equicord's `OpenInApp` sends Spotify links to Spotify.
//!
//! Without listeners every call passes straight through. With them, the link
//! is opened from a thread of its own after the plugins answer, so Discord's
//! thread never waits on a plugin.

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
use phoenix_runtime::Surface;
use serde::Deserialize;

pub const KIND: &str = "open-link";

type ShellExecuteW = unsafe extern "system" fn(
   hwnd: *mut c_void,
   operation: *const u16,
   file: *const u16,
   parameters: *const u16,
   directory: *const u16,
   show_cmd: i32,
) -> isize;

static SHELL_EXECUTE: AtomicPtr<c_void> = AtomicPtr::new(null_mut());

/// What `ShellExecuteW` answers for success: anything above 32.
const OPENED: isize = 42;

#[link(name = "kernel32")]
unsafe extern "system" {
   fn LoadLibraryW(name: *const u16) -> *mut c_void;
   fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
}

#[link(name = "ole32")]
unsafe extern "system" {
   fn CoInitializeEx(reserved: *const c_void, coinit: u32) -> i32;
   fn CoUninitialize();
}

pub fn install() {
   let shell32: Vec<u16> = "shell32.dll".encode_utf16().chain([0]).collect();
   // SAFETY: a NUL-terminated name; Discord imports shell32, so this only
   // takes another reference.
   let module = unsafe { LoadLibraryW(shell32.as_ptr()) };
   if module.is_null() {
      log::warn!("link open: shell32 is not loaded, links open as Discord opens them");
      return;
   }
   // SAFETY: a live module and a NUL-terminated name.
   let target = NonNull::new(unsafe { GetProcAddress(module, c"ShellExecuteW".as_ptr().cast()) });
   let detour = NonNull::new((shell_execute_detour as *const ()).cast_mut().cast());
   let (Some(target), Some(detour)) = (target, detour) else {
      log::warn!("link open: no ShellExecuteW in shell32");
      return;
   };
   // SAFETY: the detour has ShellExecuteW's signature and reads the original
   // from the slot sunhook fills before the jump goes in.
   if let Err(err) = unsafe { Inline::attach_into(target, detour, &SHELL_EXECUTE) } {
      log::warn!("link open: could not hook ShellExecuteW: {err}");
   }
}

fn original() -> ShellExecuteW {
   // SAFETY: sunhook stores the original before the jump goes in.
   unsafe { std::mem::transmute::<*mut c_void, ShellExecuteW>(SHELL_EXECUTE.load(Ordering::Acquire)) }
}

/// # Safety
///
/// `text` is null or NUL-terminated UTF-16.
unsafe fn read(text: *const u16) -> Option<String> {
   if text.is_null() {
      return None;
   }
   let mut len = 0;
   // SAFETY: NUL-terminated per the caller.
   while unsafe { *text.add(len) } != 0 {
      len += 1;
   }
   // SAFETY: `len` units were just read.
   String::from_utf16(unsafe { std::slice::from_raw_parts(text, len) }).ok()
}

/// A web link a plugin may see: not a loopback one, which can carry a local
/// token (the `DevTools` URL does).
fn is_web(url: &str) -> bool {
   let lower = url.to_ascii_lowercase();
   let Some(rest) = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://")) else {
      return false;
   };
   let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
   let host = authority.rsplit('@').next().unwrap_or("");
   let host = if host.starts_with('[') {
      host.split(']').next().map_or("", |inner| inner.trim_start_matches('['))
   } else {
      host.split(':').next().unwrap_or("")
   };
   !(host.is_empty()
      || host == "localhost"
      || host.ends_with(".localhost")
      || host.starts_with("127.")
      || host == "::1"
      || host == "0.0.0.0")
}

/// Whether the call comes from phoenix's own opener (`sunbird-open`), whose
/// links a plugin asked for as they are.
fn ours() -> bool {
   std::thread::current().name() == Some("sunbird-open")
}

unsafe extern "system" fn shell_execute_detour(
   hwnd: *mut c_void,
   operation: *const u16,
   file: *const u16,
   parameters: *const u16,
   directory: *const u16,
   show_cmd: i32,
) -> isize {
   let pass = || {
      // SAFETY: the caller's own arguments, unchanged.
      unsafe { original()(hwnd, operation, file, parameters, directory, show_cmd) }
   };
   if !crate::surfaces::any(Surface::Menus, KIND) || !parameters.is_null() || ours() {
      return pass();
   }
   // SAFETY: ShellExecuteW takes NUL-terminated strings or null.
   let operation = unsafe { read(operation) };
   if operation.as_deref().is_some_and(|op| !op.eq_ignore_ascii_case("open")) {
      return pass();
   }
   // SAFETY: as above.
   let Some(url) = (unsafe { read(file) }).filter(|url| is_web(url)) else {
      return pass();
   };
   let spawned = std::thread::Builder::new()
      .name("sunbird-link-open".to_owned())
      .spawn(move || open(&url, show_cmd));
   match spawned {
      Ok(_) => OPENED,
      Err(_) => pass(),
   }
}

#[derive(Deserialize)]
struct Answer {
   url: String,
}

/// The app link a listener answers for `url`, if one does.
fn rewritten(url: &str) -> Option<String> {
   let payload = serde_json::json!({ "url": url }).to_string();
   crate::surfaces::of(Surface::Menus, KIND)
      .iter()
      .filter_map(|listener| crate::surfaces::fire_filter(listener, &payload))
      .filter_map(|answer| serde_json::from_str::<Answer>(&answer).ok())
      .map(|answer| answer.url)
      .find(|link| link != url && phoenix_ui_desktop::app_link(link))
}

/// Opens `url`, or the app link a plugin answers for it, as Discord asked.
fn open(url: &str, show_cmd: i32) {
   /// `COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE`.
   const COINIT: u32 = 0x2 | 0x4;
   let target = rewritten(url).unwrap_or_else(|| url.to_owned());
   let operation: Vec<u16> = "open".encode_utf16().chain([0]).collect();
   let file: Vec<u16> = target.encode_utf16().chain([0]).collect();
   // SAFETY: initializes COM for this new thread only, undone below when it
   // succeeded.
   let com = unsafe { CoInitializeEx(std::ptr::null(), COINIT) } >= 0;
   // SAFETY: NUL-terminated strings that outlive the call.
   let result = unsafe {
      original()(
         null_mut(),
         operation.as_ptr(),
         file.as_ptr(),
         std::ptr::null(),
         std::ptr::null(),
         show_cmd,
      )
   };
   if com {
      // SAFETY: pairs the successful `CoInitializeEx` above on this thread.
      unsafe { CoUninitialize() };
   }
   if result <= 32 {
      log::warn!("link open: ShellExecuteW failed with code {result}");
   }
}
