//! The window's own state for the debug shell, and changes to it.

use std::ffi::c_void;

use phoenix_runtime::remote::{
   self,
   Reply,
};

/// A window handle, as this crate declares it everywhere.
type Hwnd = isize;

#[repr(C)]
#[derive(Default)]
struct Rect {
   left:   i32,
   top:    i32,
   right:  i32,
   bottom: i32,
}

/// `PROCESS_MEMORY_COUNTERS_EX`.
#[repr(C)]
#[derive(Default)]
struct Memory {
   size:         u32,
   faults:       u32,
   peak_working: usize,
   working:      usize,
   pools:        [usize; 4],
   commit:       usize,
   peak_commit:  usize,
   private:      usize,
}

#[link(name = "user32")]
unsafe extern "system" {
   fn GetForegroundWindow() -> Hwnd;
   fn SetForegroundWindow(hwnd: Hwnd) -> i32;
   fn GetClientRect(hwnd: Hwnd, rect: *mut Rect) -> i32;
   fn GetDpiForWindow(hwnd: Hwnd) -> u32;
   fn GetWindowTextW(hwnd: Hwnd, text: *mut u16, max: i32) -> i32;
   fn IsIconic(hwnd: Hwnd) -> i32;
   fn IsZoomed(hwnd: Hwnd) -> i32;
   fn IsWindowVisible(hwnd: Hwnd) -> i32;
   fn PostMessageW(hwnd: Hwnd, message: u32, wparam: usize, lparam: isize) -> i32;
   fn ShowWindow(hwnd: Hwnd, how: i32) -> i32;
   fn SetWindowPos(hwnd: Hwnd, after: Hwnd, x: i32, y: i32, w: i32, h: i32, flags: u32) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
   fn GetCurrentProcess() -> *mut c_void;
   fn GetProcessTimes(
      process: *mut c_void,
      created: *mut u64,
      exited: *mut u64,
      kernel: *mut u64,
      user: *mut u64,
   ) -> i32;
   fn GetProcessHandleCount(process: *mut c_void, count: *mut u32) -> i32;
   fn K32GetProcessMemoryInfo(process: *mut c_void, memory: *mut Memory, size: u32) -> i32;
}

#[derive(serde::Serialize)]
struct State {
   title:      String,
   width:      i32,
   height:     i32,
   dpi:        u32,
   /// Any of visible, maximized, minimized and foreground.
   window:     Vec<&'static str>,
   channel:    Option<String>,
   guild:      Option<String>,
   me:         Option<String>,
   pid:        u32,
   /// Processor time used since launch. Two readings give the load between.
   cpu_ms:     u64,
   memory_mb:  usize,
   private_mb: usize,
   handles:    u32,
}

fn discord() -> Hwnd {
   phoenix_ui_desktop::input::window()
      .expose_provenance()
      .cast_signed()
}

/// The main window's title, which names the page that is open.
pub fn title() -> String {
   let mut text = [0u16; 256];
   // SAFETY: writes only into the buffer given with its size. A null window
   // answers zero.
   let length = unsafe { GetWindowTextW(discord(), text.as_mut_ptr(), 256) };
   String::from_utf16_lossy(&text[..usize::try_from(length).unwrap_or(0).min(text.len())])
}

/// `GET /ui/state`.
pub fn state() -> Reply {
   let hwnd = discord();
   let here =
      phoenix_runtime::platform().map_or_else(Default::default, phoenix_runtime::Platform::here);
   let mut rect = Rect::default();
   let size = u32::try_from(size_of::<Memory>()).unwrap_or(0);
   let mut memory = Memory {
      size,
      ..Memory::default()
   };
   let (mut created, mut exited, mut kernel, mut user) = (0, 0, 0, 0);
   let mut handles = 0;
   // SAFETY: queries on this process and its window, each writing only into
   // the buffer given with its size. A null window answers zeroes.
   let state = unsafe {
      GetClientRect(hwnd, &raw mut rect);
      let process = GetCurrentProcess();
      K32GetProcessMemoryInfo(process, &raw mut memory, size);
      GetProcessHandleCount(process, &raw mut handles);
      GetProcessTimes(
         process,
         &raw mut created,
         &raw mut exited,
         &raw mut kernel,
         &raw mut user,
      );
      State {
         title: title(),
         width: rect.right,
         height: rect.bottom,
         dpi: GetDpiForWindow(hwnd),
         window: [
            ("visible", IsWindowVisible(hwnd) != 0),
            ("maximized", IsZoomed(hwnd) != 0),
            ("minimized", IsIconic(hwnd) != 0),
            ("foreground", hwnd != 0 && GetForegroundWindow() == hwnd),
         ]
         .into_iter()
         .filter_map(|(name, is)| is.then_some(name))
         .collect(),
         channel: here.channel,
         guild: here.guild,
         me: here.me,
         pid: std::process::id(),
         // The times count 100 ns each.
         cpu_ms: (kernel + user) / 10_000,
         memory_mb: memory.working >> 20,
         private_mb: memory.private >> 20,
         handles,
      }
   };
   remote::ok_json(&state)
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum Show {
   Maximize,
   Minimize,
   Restore,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
   #[serde(default)]
   show: Option<Show>,
   /// The outer size, which a maximized window is restored for.
   #[serde(default)]
   size: Option<(i32, i32)>,
   /// Puts it under every other window.
   #[serde(default)]
   back: bool,
   /// Has Discord draw as the window in use, or as one that isn't, wherever
   /// it is.
   #[serde(default)]
   active: Option<bool>,
}

/// `POST /ui/window`. Whatever was in front before stays in front.
pub fn change(change: Change) -> Result<Reply, String> {
   const NO_SIZE: u32 = 0x1;
   const NO_MOVE: u32 = 0x2;
   const NO_ORDER: u32 = 0x4;
   const NO_ACTIVATE: u32 = 0x10;
   const MAXIMIZE: i32 = 3;
   const SHOW_BEHIND: i32 = 4;
   const MINIMIZE_BEHIND: i32 = 7;
   const BOTTOM: Hwnd = 1;
   const WM_ACTIVATE: u32 = 0x6;
   let hwnd = discord();
   if hwnd == 0 {
      return Err("Discord has no window yet".to_owned());
   }
   let _behind = crate::quiet::Behind::window(phoenix_ui_desktop::input::window());
   // SAFETY: changes to this process's own window, and the front window's
   // handle is only handed back.
   let placed = unsafe {
      let mut placed = true;
      let front = GetForegroundWindow();
      if let Some(show) = change.show {
         ShowWindow(hwnd, match show {
            Show::Maximize => MAXIMIZE,
            Show::Minimize => MINIMIZE_BEHIND,
            Show::Restore => SHOW_BEHIND,
         });
      }
      if let Some((width, height)) = change.size {
         if IsZoomed(hwnd) != 0 {
            ShowWindow(hwnd, SHOW_BEHIND);
         }
         let flags = NO_MOVE | NO_ORDER | NO_ACTIVATE;
         placed = SetWindowPos(hwnd, 0, 0, 0, width, height, flags) != 0;
      }
      if front != 0 && front != hwnd && GetForegroundWindow() == hwnd {
         SetForegroundWindow(front);
      }
      if change.back {
         let flags = NO_SIZE | NO_MOVE | NO_ACTIVATE;
         placed &= SetWindowPos(hwnd, BOTTOM, 0, 0, 0, 0, flags) != 0;
      }
      if let Some(active) = change.active {
         placed &= PostMessageW(hwnd, WM_ACTIVATE, usize::from(active), 0) != 0;
      }
      placed
   };
   if placed {
      Ok(state())
   } else {
      Err("Windows would not place the window like that".to_owned())
   }
}
