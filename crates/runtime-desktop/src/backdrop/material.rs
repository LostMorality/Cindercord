//! Window materials: Windows 11's Mica and acrylic system backdrops behind
//! Discord's windows, set with `DWMWA_SYSTEMBACKDROP_TYPE`. GPUI clears its
//! `DirectComposition` swap chain to transparent, so the material shows wherever
//! the theme's surfaces are translucent.

use std::sync::{
   Mutex,
   PoisonError,
   atomic::{
      AtomicBool,
      AtomicU8,
      Ordering,
   },
};

/// A system backdrop material.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Material {
   None    = 0,
   Mica    = 1,
   Acrylic = 2,
}

impl Material {
   /// The material named `name` as the `backdrop` surface spells it.
   #[must_use]
   pub fn parse(name: &str) -> Option<Self> {
      match name {
         "none" => Some(Self::None),
         "mica" => Some(Self::Mica),
         "acrylic" => Some(Self::Acrylic),
         _ => None,
      }
   }

   #[must_use]
   pub const fn name(self) -> &'static str {
      match self {
         Self::None => "none",
         Self::Mica => "mica",
         Self::Acrylic => "acrylic",
      }
   }

   const fn from_u8(value: u8) -> Self {
      match value {
         1 => Self::Mica,
         2 => Self::Acrylic,
         _ => Self::None,
      }
   }
}

/// What a plugin asked for.
static WANTED: AtomicU8 = AtomicU8::new(Material::None as u8);
/// Whether the wanted material was set on at least one window.
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// Whether windows were ever given a material, so `none` puts them back.
static TOUCHED: AtomicBool = AtomicBool::new(false);
/// The plugin that asked for the material, which goes when it stops.
static OWNER: Mutex<Option<String>> = Mutex::new(None);

/// The material a plugin asked for.
#[must_use]
pub fn wanted() -> Material {
   Material::from_u8(WANTED.load(Ordering::Acquire))
}

/// Whether a material other than `none` shows behind Discord's windows.
#[must_use]
pub fn active() -> bool {
   ACTIVE.load(Ordering::Acquire)
}

/// Whether this Windows has system backdrop materials (Windows 11 22H2,
/// build 22621, or later).
#[must_use]
#[cfg_attr(not(windows), expect(clippy::missing_const_for_fn, reason = "Windows asks the system for backdrop support"))]
pub fn supported() -> bool {
   imp::supported()
}

/// Shows `material` behind every Discord window, now and on windows that
/// open later (each theme apply sets it again), for as long as plugin
/// `owner` runs. Fails when no window took it.
pub fn set(material: Material, owner: Option<&str>) -> Result<(), String> {
   if material != Material::None && !supported() {
      return Err("window materials need Windows 11 22H2 or later".to_owned());
   }
   *OWNER.lock().unwrap_or_else(PoisonError::into_inner) =
      owner.filter(|_| material != Material::None).map(str::to_owned);
   let before = WANTED.swap(material as u8, Ordering::AcqRel);
   let applied = apply(material);
   if before != material as u8 {
      super::notify();
   }
   applied
}

fn apply(material: Material) -> Result<(), String> {
   if material == Material::None && !TOUCHED.load(Ordering::Acquire) {
      ACTIVE.store(false, Ordering::Release);
      return Ok(());
   }
   TOUCHED.store(true, Ordering::Release);
   let windows = imp::apply(material)?;
   ACTIVE.store(material != Material::None && windows > 0, Ordering::Release);
   if windows == 0 && material != Material::None {
      return Err("no Discord window is open".to_owned());
   }
   Ok(())
}

/// Sets the wanted material again on a thread of its own, for windows opened
/// since; called on theme applies, under theme locks.
pub fn reapply_soon() {
   let material = wanted();
   if material == Material::None {
      return;
   }
   if let Err(err) = std::thread::Builder::new()
      .name("sunbird-window-material".to_owned())
      .spawn(move || {
         let owner = OWNER.lock().unwrap_or_else(PoisonError::into_inner).clone();
         if owner.is_some_and(|owner| !super::wallpaper::plugin_running(&owner)) {
            if let Err(why) = set(Material::None, None) {
               log::warn!("backdrop: window material off: {why}");
            }
            return;
         }
         if let Err(why) = apply(material) {
            log::warn!("backdrop: window material {}: {why}", material.name());
         }
      })
   {
      log::warn!("backdrop: {err}");
   }
}

#[cfg(windows)]
mod imp {
   use std::ffi::c_void;

   use super::Material;

   /// `DWMWA_SYSTEMBACKDROP_TYPE`.
   const BACKDROP_TYPE: u32 = 38;
   /// `DWMSBT_NONE`, `DWMSBT_MAINWINDOW` (Mica), `DWMSBT_TRANSIENTWINDOW`
   /// (acrylic).
   const SBT_NONE: u32 = 1;
   const SBT_MICA: u32 = 2;
   const SBT_ACRYLIC: u32 = 3;
   /// The first build with `DWMWA_SYSTEMBACKDROP_TYPE`.
   const FIRST_BUILD: u32 = 22621;

   #[repr(C)]
   struct Margins {
      left:   i32,
      right:  i32,
      top:    i32,
      bottom: i32,
   }

   #[repr(C)]
   struct OsVersionInfo {
      size:     u32,
      major:    u32,
      minor:    u32,
      build:    u32,
      platform: u32,
      service:  [u16; 128],
   }

   #[link(name = "ntdll")]
   unsafe extern "system" {
      fn RtlGetVersion(info: *mut OsVersionInfo) -> i32;
   }

   #[link(name = "user32")]
   unsafe extern "system" {
      fn EnumWindows(cb: unsafe extern "system" fn(isize, isize) -> i32, lparam: isize) -> i32;
      fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
      fn GetClassNameW(hwnd: isize, name: *mut u16, max: i32) -> i32;
      fn GetWindowLongPtrW(hwnd: isize, index: i32) -> isize;
   }

   const GWL_EXSTYLE: i32 = -20;

   #[link(name = "kernel32")]
   unsafe extern "system" {
      fn LoadLibraryW(name: *const u16) -> *mut c_void;
      fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
   }

   type SetAttribute = unsafe extern "system" fn(isize, u32, *const c_void, u32) -> i32;
   type ExtendFrame = unsafe extern "system" fn(isize, *const Margins) -> i32;

   pub fn supported() -> bool {
      let mut info = OsVersionInfo {
         size:     u32::try_from(size_of::<OsVersionInfo>()).unwrap_or_default(),
         major:    0,
         minor:    0,
         build:    0,
         platform: 0,
         service:  [0; 128],
      };
      // SAFETY: `info` is an `OSVERSIONINFOW` with its size filled in.
      unsafe { RtlGetVersion(&raw mut info) };
      info.major > 10 || (info.major == 10 && info.build >= FIRST_BUILD)
   }

   /// `dwmapi`'s two calls, loaded on first use.
   fn dwm() -> Result<(SetAttribute, ExtendFrame), String> {
      let name: Vec<u16> = "dwmapi.dll\0".encode_utf16().collect();
      // SAFETY: a NUL-terminated name; dwmapi ships with every Windows.
      let module = unsafe { LoadLibraryW(name.as_ptr()) };
      if module.is_null() {
         return Err("dwmapi.dll didn't load".to_owned());
      }
      // SAFETY: a loaded module and NUL-terminated names.
      let (set, extend) = unsafe {
         (
            GetProcAddress(module, c"DwmSetWindowAttribute".as_ptr().cast()),
            GetProcAddress(module, c"DwmExtendFrameIntoClientArea".as_ptr().cast()),
         )
      };
      if set.is_null() || extend.is_null() {
         return Err("dwmapi.dll lacks the window attribute calls".to_owned());
      }
      // SAFETY: both exports have these documented signatures.
      Ok(unsafe {
         (
            std::mem::transmute::<*mut c_void, SetAttribute>(set),
            std::mem::transmute::<*mut c_void, ExtendFrame>(extend),
         )
      })
   }

   struct Walk {
      pid:     u32,
      windows: Vec<isize>,
   }

   unsafe extern "system" fn collect(hwnd: isize, lparam: isize) -> i32 {
      // SAFETY: `lparam` is the `Walk` `apply` passed, alive for the call.
      let walk = unsafe { &mut *(lparam as *mut Walk) };
      let mut pid = 0u32;
      let mut class = [0u16; 32];
      // SAFETY: Win32 queries on a handle EnumWindows passed, into buffers
      // sized as stated.
      let n = unsafe {
         GetWindowThreadProcessId(hwnd, &raw mut pid);
         GetClassNameW(hwnd, class.as_mut_ptr(), 32)
      };
      let n = usize::try_from(n).unwrap_or_default();
      // SAFETY: a Win32 query on a handle EnumWindows passed.
      #[expect(
         clippy::cast_possible_truncation,
         clippy::cast_sign_loss,
         reason = "the extended style is a DWORD stored in a LONG_PTR; its low 32 bits are the value"
      )]
      let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
      // Discord's in-game overlay stays clear over the game.
      if pid == walk.pid
         && crate::backdrop::themes_window(ex)
         && class
            .get(..n)
            .is_some_and(|name| String::from_utf16_lossy(name) == "Zed::Window")
      {
         walk.windows.push(hwnd);
      }
      1
   }

   /// Sets `material` on this process's GPUI windows, answering how many
   /// took it.
   pub fn apply(material: Material) -> Result<usize, String> {
      let (set, extend) = dwm()?;
      let mut walk = Walk {
         pid:     std::process::id(),
         windows: Vec::new(),
      };
      // SAFETY: `collect` reads `walk` only during this call.
      unsafe { EnumWindows(collect, (&raw mut walk).addr().cast_signed()) };
      let kind = match material {
         Material::None => SBT_NONE,
         Material::Mica => SBT_MICA,
         Material::Acrylic => SBT_ACRYLIC,
      };
      let margin = if material == Material::None { 0 } else { -1 };
      let margins = Margins {
         left:   margin,
         right:  margin,
         top:    margin,
         bottom: margin,
      };
      let mut took = 0;
      let mut last_error = 0;
      for hwnd in walk.windows {
         // SAFETY: documented DWM attributes with values of the sizes given,
         // on a window of this process.
         let result = unsafe {
            extend(hwnd, &raw const margins);
            set(hwnd, BACKDROP_TYPE, (&raw const kind).cast(), 4)
         };
         if result >= 0 {
            took += 1;
         } else {
            last_error = result;
         }
      }
      if took == 0 && last_error != 0 {
         return Err(format!("DWM refused the material ({last_error:#x})"));
      }
      Ok(took)
   }
}

#[cfg(not(windows))]
mod imp {
   use super::Material;

   pub const fn supported() -> bool {
      false
   }

   pub fn apply(_material: Material) -> Result<usize, String> {
      Err("window materials are a Windows feature".to_owned())
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn names_round_trip() {
      for material in [Material::None, Material::Mica, Material::Acrylic] {
         assert_eq!(Material::parse(material.name()), Some(material));
         assert_eq!(Material::from_u8(material as u8), material);
      }
      assert_eq!(Material::parse("glass"), None);
   }

   #[test]
   fn none_without_windows_is_fine() {
      assert!(set(Material::None, None).is_ok());
      assert!(!active());
   }
}
