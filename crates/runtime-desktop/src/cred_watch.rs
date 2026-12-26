//! Notes every saved-login delete and write Discord makes in Credential
//! Manager to `cred-events.log` in the data home, with the code that asked
//! for it, so a login that vanishes can be traced. Only target names are
//! written, never the stored secret. Off unless `CINDERCORD_CRED_WATCH` is
//! set.

#[cfg(not(windows))]
#[cfg_attr(not(windows), expect(clippy::missing_const_for_fn, reason = "Windows watches the credential files"))]
pub fn install(_home: &std::path::Path) {}

#[cfg(windows)]
pub use imp::install;

#[cfg(windows)]
mod imp {
   use std::{
      ffi::{
         CStr,
         c_void,
      },
      fs::OpenOptions,
      io::Write,
      path::{
         Path,
         PathBuf,
      },
      ptr::{
         NonNull,
         null_mut,
      },
      sync::{
         OnceLock,
         atomic::{
            AtomicPtr,
            Ordering,
         },
      },
      time::{
         SystemTime,
         UNIX_EPOCH,
      },
   };

   use phoenix_hook::Inline;

   const LOG_FILE: &str = "cred-events.log";
   /// Past this the log starts over, so it can't grow without end.
   const MAX_LOG: u64 = 256 * 1024;
   const FRAMES: usize = 12;
   const FROM_ADDRESS: u32 = 0x4;
   const UNCHANGED_REFCOUNT: u32 = 0x2;

   type CredDelete = unsafe extern "system" fn(*const u16, u32, u32) -> i32;
   type CredWrite = unsafe extern "system" fn(*const Credential, u32) -> i32;

   /// The head of `CREDENTIALW`, up to the target name.
   #[repr(C)]
   struct Credential {
      flags:       u32,
      kind:        u32,
      target_name: *const u16,
   }

   static HOME: OnceLock<PathBuf> = OnceLock::new();
   static DELETE: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
   static WRITE: AtomicPtr<c_void> = AtomicPtr::new(null_mut());

   #[link(name = "kernel32")]
   unsafe extern "system" {
      fn LoadLibraryW(name: *const u16) -> *mut c_void;
      fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
      fn GetModuleHandleExW(flags: u32, name: *const u16, module: *mut *mut c_void) -> i32;
      fn GetModuleFileNameW(module: *mut c_void, name: *mut u16, size: u32) -> u32;
      fn GetLastError() -> u32;
      fn RtlCaptureStackBackTrace(skip: u32, count: u32, frames: *mut *mut c_void, hash: *mut u32) -> u16;
   }

   pub fn install(home: &Path) {
      if std::env::var_os("CINDERCORD_CRED_WATCH").is_none() {
         return;
      }
      if HOME.set(home.to_path_buf()).is_err() {
         return;
      }
      attach(c"CredDeleteW", delete_detour as *const (), &DELETE);
      attach(c"CredWriteW", write_detour as *const (), &WRITE);
   }

   fn attach(name: &CStr, detour: *const (), original: &'static AtomicPtr<c_void>) {
      let dll: Vec<u16> = "advapi32.dll".encode_utf16().chain([0]).collect();
      // SAFETY: plain Win32 calls with NUL-terminated names.
      let target = unsafe {
         let module = LoadLibraryW(dll.as_ptr());
         if module.is_null() {
            null_mut()
         } else {
            GetProcAddress(module, name.as_ptr().cast())
         }
      };
      let (Some(target), Some(detour)) = (NonNull::new(target), NonNull::new(detour.cast_mut().cast())) else {
         log::warn!("cred watch: {} not found", name.to_string_lossy());
         return;
      };
      // SAFETY: the detour has the export's exact signature and reads its
      // original from the slot the hook fills before the jump goes in.
      match unsafe { Inline::attach_into(target, detour, original) } {
         Ok(_) => log::info!("cred watch: watching {}", name.to_string_lossy()),
         Err(err) => log::warn!("cred watch: hooking {}: {err}", name.to_string_lossy()),
      }
   }

   unsafe extern "system" fn delete_detour(target: *const u16, kind: u32, flags: u32) -> i32 {
      let original = DELETE.load(Ordering::Acquire);
      // SAFETY: the hook stored the original before routing calls here.
      let result = unsafe { std::mem::transmute::<*mut c_void, CredDelete>(original)(target, kind, flags) };
      // SAFETY: read before anything else can overwrite the thread's error.
      let error = if result == 0 { unsafe { GetLastError() } } else { 0 };
      let _ = std::panic::catch_unwind(|| {
         // SAFETY: Credential Manager names are NUL-terminated UTF-16.
         let name = unsafe { wide_str(target) };
         note(&format!("DELETE {name} type={kind} ok={} err={error}", result != 0));
      });
      result
   }

   unsafe extern "system" fn write_detour(credential: *const Credential, flags: u32) -> i32 {
      let original = WRITE.load(Ordering::Acquire);
      // SAFETY: the hook stored the original before routing calls here.
      let result = unsafe { std::mem::transmute::<*mut c_void, CredWrite>(original)(credential, flags) };
      let _ = std::panic::catch_unwind(|| {
         if credential.is_null() {
            return;
         }
         // SAFETY: the caller passed a live CREDENTIALW.
         let name = unsafe { wide_str((*credential).target_name) };
         if name.to_ascii_lowercase().contains("discord") {
            note(&format!("WRITE {name} ok={}", result != 0));
         }
      });
      result
   }

   /// # Safety
   /// `text` is null or a NUL-terminated UTF-16 string.
   unsafe fn wide_str(text: *const u16) -> String {
      if text.is_null() {
         return "(null)".to_owned();
      }
      let mut len = 0;
      // SAFETY: walks up to the terminator the caller promises.
      while len < 1024 && unsafe { *text.add(len) } != 0 {
         len += 1;
      }
      // SAFETY: `len` units were just read.
      String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, len) })
   }

   /// `module+offset` for each caller frame outside this DLL's detours.
   fn callers() -> String {
      let mut frames = [null_mut::<c_void>(); FRAMES];
      // SAFETY: the buffer holds FRAMES entries.
      let count = unsafe { RtlCaptureStackBackTrace(2, u32::try_from(FRAMES).unwrap_or(u32::MAX), frames.as_mut_ptr(), null_mut()) };
      frames[..usize::from(count)].iter().map(|&frame| place(frame)).collect::<Vec<_>>().join(" < ")
   }

   fn place(addr: *mut c_void) -> String {
      let mut module = null_mut();
      // SAFETY: FROM_ADDRESS reads `addr` as an address inside a module.
      let found = unsafe { GetModuleHandleExW(FROM_ADDRESS | UNCHANGED_REFCOUNT, addr.cast(), &raw mut module) };
      if found == 0 || module.is_null() {
         return format!("{addr:p}");
      }
      let mut name = [0u16; 260];
      // SAFETY: the buffer holds 260 units.
      let len = unsafe { GetModuleFileNameW(module, name.as_mut_ptr(), 260) } as usize;
      let path = String::from_utf16_lossy(&name[..len.min(260)]);
      let file = path.rsplit(['\\', '/']).next().unwrap_or(&path).to_owned();
      format!("{file}+{:#x}", addr as usize - module as usize)
   }

   fn note(line: &str) {
      let Some(home) = HOME.get() else {
         return;
      };
      let path = home.join(LOG_FILE);
      let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs());
      let fresh = std::fs::metadata(&path).is_ok_and(|meta| meta.len() > MAX_LOG);
      let file = OpenOptions::new().create(true).append(!fresh).write(true).truncate(fresh).open(&path);
      if let Ok(mut file) = file {
         let _ = writeln!(file, "{stamp} pid={} {line} from {}", std::process::id(), callers());
      }
      log::warn!("cred watch: {line}");
   }
}
