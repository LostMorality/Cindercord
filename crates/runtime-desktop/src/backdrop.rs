//! Keeps a theme with a background shader from leaving Discord see-through.
//!
//! Such a theme makes its surfaces translucent for shader-background's
//! shader under them. Where nothing draws there, GPUI's window clears to
//! transparent and the desktop shows through, so [`drawn`] lets
//! `mana_theme` show the surfaces opaque until a native library says it
//! draws, and [`check`] tells the user once why none does.
//!
//! A theme that asks for a wallpaper picture (`--background-image`) gets it
//! painted under GPUI's quads by [`wallpaper`] and [`d3d`], the way
//! `ClearVision` paints `body` on Electron; until it has been painted once,
//! its surfaces stay opaque, and [`check`] says why if it can't be. A plugin
//! can show its own picture or a window material (Mica, acrylic) through the
//! `backdrop` surface in [`surface`].

use std::{
   collections::BTreeSet,
   sync::{
      Mutex,
      PoisonError,
      atomic::{
         AtomicBool,
         AtomicU32,
         Ordering,
      },
   },
};

use phoenix_runtime::{
   Surface,
   native::{
      self,
      Backdrop,
   },
};
use phoenix_themes::Wallpaper;

use crate::notices;

pub mod d3d;
pub mod material;
pub mod surface;
pub mod wallpaper;

/// The plugin that draws theme background shaders.
const SHADER_PLUGIN: &str = "shader-background";

/// Why no shader draws, each shown once a run.
static SHOWN: Mutex<BTreeSet<Reason>> = Mutex::new(BTreeSet::new());
/// The name of the theme showing, once one was seen: `Some(None)` for none.
#[expect(clippy::option_option, reason = "outer None is \"no theme seen yet\", inner None is \"no theme\"")]
static THEME: Mutex<Option<Option<String>>> = Mutex::new(None);
/// Renderer draws since the frame pump was last asked to keep running for an
/// animated wallpaper.
static ANIMATED_DRAWS: AtomicU32 = AtomicU32::new(0);
/// Draws between those asks, so a native library turning the pump off doesn't
/// freeze the picture for long.
const ANIMATE_EVERY: u32 = 120;

/// `WS_EX_TOPMOST`.
#[cfg_attr(not(windows), allow(dead_code))]
const EX_TOPMOST: u32 = 0x8;
/// `WS_EX_TRANSPARENT`: clicks pass through.
#[cfg_attr(not(windows), allow(dead_code))]
const EX_TRANSPARENT: u32 = 0x20;
/// `WS_EX_TOOLWINDOW`.
#[cfg_attr(not(windows), allow(dead_code))]
const EX_TOOLWINDOW: u32 = 0x80;
/// `WS_EX_NOACTIVATE`.
#[cfg_attr(not(windows), allow(dead_code))]
const EX_NOACTIVATE: u32 = 0x0800_0000;

/// Whether a GPUI window with extended style `ex_style` gets the theme's
/// wallpaper and window material. Discord's in-game overlay (the keybind
/// hint, "Discord sees your game", chat toasts) is a click-through,
/// never-activated, topmost tool window drawn over the game: painting it
/// would put an opaque wallpaper block over the game. The main window and
/// popouts are ordinary activatable windows.
#[must_use]
#[cfg_attr(not(windows), allow(dead_code))]
pub const fn themes_window(ex_style: u32) -> bool {
   let overlay_tool = EX_TOOLWINDOW | EX_TOPMOST;
   ex_style & (EX_TRANSPARENT | EX_NOACTIVATE) == 0 && ex_style & overlay_tool != overlay_tool
}

/// JS plugins can apply a shader theme before wasm plugins are registered.
static LOADED: AtomicBool = AtomicBool::new(false);

/// Whether a native library draws behind the window, so translucent
/// surfaces have something opaque under them.
pub fn drawn() -> bool {
   native::backdrop() == Backdrop::Drawn
}

/// Whether something Cindercord draws itself shows under the surfaces: a
/// loaded wallpaper picture, or a window material.
///
/// A loaded picture counts before its first paint: the renderer skips the
/// clear the picture is painted after wherever opaque surfaces cover the
/// damage, so solid surfaces would keep it from ever painting. One that
/// can't paint is dropped after a few draws, and the surfaces turn solid.
pub fn painted() -> bool {
   wallpaper::shown().is_some() || material::active()
}

/// The loaded wallpaper's average colour, which popouts are laid over as the
/// original lays them over the picture itself.
pub fn tint() -> Option<[u8; 3]> {
   wallpaper::shown().map(|shown| shown.tint)
}

/// Whether the renderer must clear every damaged rect, even ones an opaque
/// quad covers, because the picture is painted after that clear and a frame
/// grab reads the buffer before it.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn wants_clear() -> bool {
   wallpaper::shown().is_some() || d3d::grab_waiting()
}

/// Whether a plugin asked for a window material.
pub fn material_set() -> bool {
   material::wanted() != material::Material::None
}

/// The theme showing is `name` (`None` for none) and wants `picture` behind
/// the window. Called under `mana_theme`'s lock on every apply, so it only
/// stores and hands work to other threads.
pub fn themed(name: Option<&str>, picture: Option<&Wallpaper>) {
   wallpaper::themed(picture);
   material::reapply_soon();
   let mut theme = THEME.lock().unwrap_or_else(PoisonError::into_inner);
   let now = name.map(str::to_owned);
   if theme.as_ref() == Some(&now) {
      return;
   }
   let first = theme.is_none();
   *theme = Some(now.clone());
   drop(theme);
   if first && now.is_none() {
      return;
   }
   let payload = serde_json::json!({ "theme": now }).to_string();
   // Listeners run plugin code, which never runs under a theme lock.
   if let Err(err) = std::thread::Builder::new()
      .name("sunbird-backdrop-theme".to_owned())
      .spawn(move || crate::surfaces::emit(Surface::Backdrop, "theme-changed", &payload))
   {
      log::warn!("backdrop: {err}");
   }
}

/// The name of the theme showing, if any.
pub fn theme_name() -> Option<String> {
   THEME
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .clone()
      .flatten()
}

/// The outermost renderer draw `serial` of this thread ended.
pub fn draw_ended(serial: u64) {
   wallpaper::draw_ended(d3d::cleared_in(serial));
   if wallpaper::shown().is_some_and(|shown| shown.picture.animated()) {
      if ANIMATED_DRAWS.fetch_add(1, Ordering::Relaxed).is_multiple_of(ANIMATE_EVERY) {
         crate::frames::set_animating_by(crate::frames::Animator::Backdrop, true);
      }
      crate::frames::present_again(true);
   } else if let Some(ms) = wallpaper::next_beat() {
      crate::frames::present_in(ms);
   }
}

/// Keeps window frames coming while an animated picture shows, or lets them
/// stop. Frames are left running while a native library draws, which may
/// animate too.
fn animate(on: bool) {
   if on {
      ANIMATED_DRAWS.store(1, Ordering::Relaxed);
      if !crate::frames::set_animating_by(crate::frames::Animator::Backdrop, true) {
         log::info!("backdrop: window frames can't be kept running, the picture moves on redraws");
      }
   } else if !drawn() {
      crate::frames::set_animating_by(crate::frames::Animator::Backdrop, false);
   }
}

/// What changed under the surfaces, told on a thread of its own so callers
/// holding a theme, wallpaper or Direct3D lock never wait on `mana_theme`.
fn notify() {
   if cfg!(test) {
      return;
   }
   if let Err(err) = std::thread::Builder::new()
      .name("sunbird-backdrop-changed".to_owned())
      .spawn(changed)
   {
      log::warn!("backdrop: {err}");
   }
}

/// The main screen's size in pixels and its display scale, which a CSS
/// `blur()` radius is measured against.
#[cfg(windows)]
fn screen() -> (u32, u32, f32) {
   #[link(name = "user32")]
   unsafe extern "system" {
      fn GetSystemMetrics(index: i32) -> i32;
      fn GetDpiForSystem() -> u32;
   }
   // SAFETY: plain queries without arguments to check.
   let (w, h, dpi) = unsafe { (GetSystemMetrics(0), GetSystemMetrics(1), GetDpiForSystem()) };
   let side = |value: i32, fallback: u32| u32::try_from(value).ok().filter(|v| *v > 0).unwrap_or(fallback);
   #[expect(clippy::cast_precision_loss, reason = "a DPI is a few hundred, exact in f32")]
   let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
   (side(w, 1920), side(h, 1080), scale)
}

/// Whether Windows is set to show animations, which a page asks as
/// `prefers-reduced-motion`.
#[cfg(windows)]
pub fn moves() -> bool {
   /// `SPI_GETCLIENTAREAANIMATION`.
   const CLIENT_AREA_ANIMATION: u32 = 0x1042;
   #[link(name = "user32")]
   unsafe extern "system" {
      fn SystemParametersInfoW(action: u32, param: u32, value: *mut i32, update: u32) -> i32;
   }
   let mut on = 1;
   // SAFETY: the action writes one BOOL, into `on`.
   let read = unsafe { SystemParametersInfoW(CLIENT_AREA_ANIMATION, 0, &raw mut on, 0) };
   read == 0 || on != 0
}

#[cfg(not(windows))]
pub const fn moves() -> bool {
   true
}

/// Whether any of Discord's windows can be seen: not minimized, and with some
/// spot of it on top.
#[cfg(windows)]
fn in_sight() -> bool {
   #[repr(C)]
   #[derive(Clone, Copy, Default)]
   struct Point {
      x: i32,
      y: i32,
   }
   #[link(name = "user32")]
   unsafe extern "system" {
      fn FindWindowExW(parent: isize, after: isize, class: *const u16, title: *const u16) -> isize;
      fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
      fn IsWindowVisible(hwnd: isize) -> i32;
      fn IsIconic(hwnd: isize) -> i32;
      fn GetWindowRect(hwnd: isize, rect: *mut [i32; 4]) -> i32;
      fn WindowFromPoint(point: Point) -> isize;
      fn GetAncestor(hwnd: isize, flags: u32) -> isize;
   }
   /// `GA_ROOT`.
   const ROOT: u32 = 2;
   /// Spots looked at along each side, the outer ones just inside the edges.
   const SPOTS: i32 = 8;
   const INSET: i32 = 12;
   let class: Vec<u16> = "Zed::Window".encode_utf16().chain([0]).collect();
   let mut hwnd = 0;
   loop {
      // SAFETY: window queries that take any handle, with a NUL-terminated
      // class name and out pointers that live for each call.
      unsafe {
         hwnd = FindWindowExW(0, hwnd, class.as_ptr(), std::ptr::null());
         if hwnd == 0 {
            return false;
         }
         let (mut pid, mut rect) = (0, [0; 4]);
         GetWindowThreadProcessId(hwnd, &raw mut pid);
         if pid != std::process::id()
            || IsWindowVisible(hwnd) == 0
            || IsIconic(hwnd) != 0
            || GetWindowRect(hwnd, &raw mut rect) == 0
         {
            continue;
         }
         let [left, top, right, bottom] = rect;
         let along = |from: i32, to: i32, spot: i32| {
            let inset = INSET.min((to - from) / 4);
            from + inset + (to - from - 2 * inset) * spot / (SPOTS - 1)
         };
         let seen = (0..SPOTS * SPOTS).any(|spot| {
            let point = Point {
               x: along(left, right, spot % SPOTS),
               y: along(top, bottom, spot / SPOTS),
            };
            GetAncestor(WindowFromPoint(point), ROOT) == hwnd
         });
         if seen {
            return true;
         }
      }
   }
}

#[cfg(not(windows))]
const fn in_sight() -> bool {
   true
}

#[cfg(not(windows))]
const fn screen() -> (u32, u32, f32) {
   (1920, 1080, 1.0)
}

/// After a native library said whether it draws, or the user answered its
/// plugin's native code question.
pub fn changed() {
   crate::mana_theme::backdrop_changed();
   check();
}

pub fn started() {
   LOADED.store(true, Ordering::Release);
   check();
}

/// [`check`] on a thread of its own, for callers that hold Discord's UI
/// thread or a theme lock.
pub fn check_soon() {
   if let Err(err) = std::thread::Builder::new()
      .name("sunbird-backdrop-check".to_owned())
      .spawn(check)
   {
      log::warn!("backdrop: {err}");
   }
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Reason {
   /// shader-background is off or not installed.
   PluginOff,
   /// The user didn't let shader-background run its native code.
   Declined,
   /// shader-background failed to start, with its error.
   Failed(String),
   /// Its library stopped drawing, with the reason it gave.
   Stopped(String),
   /// The theme's wallpaper picture can't be shown, with why.
   Wallpaper(String),
}

impl Reason {
   const fn title(&self) -> &'static str {
      match self {
         Self::Wallpaper(_) => "Theme background picture isn't drawn",
         _ => "Theme shader isn't drawing",
      }
   }

   fn body(&self) -> String {
      if let Self::Wallpaper(why) = self {
         return format!(
            "The background picture can't be shown: {why}. The theme shows its surfaces solid \
             over Discord's own background instead."
         );
      }
      let why = match self {
         Self::PluginOff => {
            "shader-background is off, and it draws this theme's background shader.".to_owned()
         },
         Self::Declined => {
            "shader-background's native code isn't allowed, and it draws this theme's background \
             shader."
               .to_owned()
         },
         Self::Failed(err) => format!("shader-background didn't start: {err}"),
         Self::Stopped(reason) => format!("The background shader stopped drawing. {reason}"),
         Self::Wallpaper(_) => String::new(),
      };
      format!("{why} Until it draws, the theme shows its surfaces opaque.")
   }
}

/// Why no shader draws under the theme showing, when one should and a
/// reason is known. `None` while one draws or is still starting.
fn reason() -> Option<Reason> {
   if !LOADED.load(Ordering::Acquire) {
      return None;
   }
   if !crate::mana_theme::background_shader() {
      return wallpaper::failure().map(Reason::Wallpaper);
   }
   if drawn() {
      return None;
   }
   let plugin = phoenix_runtime::plugins()
      .into_iter()
      .find(|plugin| plugin.name == SHADER_PLUGIN);
   let Some(plugin) = plugin.filter(|plugin| plugin.state.is_on()) else {
      return Some(Reason::PluginOff);
   };
   if native::declined(SHADER_PLUGIN) {
      return Some(Reason::Declined);
   }
   if let Some(err) = plugin.state.error() {
      return Some(Reason::Failed(err.to_owned()));
   }
   match native::backdrop() {
      Backdrop::Stopped(reason) => Some(Reason::Stopped(reason)),
      Backdrop::Drawn | Backdrop::Waiting => None,
   }
}

/// Shows why the theme's background shader doesn't draw, once a run for each
/// reason, in a banner that stays until it is closed.
pub fn check() {
   let Some(reason) = reason() else {
      return;
   };
   if !SHOWN
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .insert(reason.clone())
   {
      return;
   }
   log::info!("backdrop: {}", reason.body());
   let actions = match reason {
      Reason::Declined => {
         vec![notices::NoticeAction::new(
            "Allow Native Code",
            true,
            || {
               native::ask_again(SHADER_PLUGIN);
            },
         )]
      },
      _ => Vec::new(),
   };
   let shown = notices::show(notices::Notice {
      source: "Cindercord".to_owned(),
      title: reason.title().to_owned(),
      body: Some(reason.body()),
      accent: None,
      duration: None,
      pressable: false,
      picture: None,
      actions,
   });
   if shown.is_none() {
      // Banners can't draw yet, so the next check tries again.
      SHOWN
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .remove(&reason);
   }
}

#[cfg(test)]
mod tests {
   use super::themes_window;

   #[test]
   fn overlay_windows_are_not_themed() {
      // Styles read off a live client: the main window, then the in-game
      // overlay (topmost, tool, transparent, layered, no-activate).
      assert!(themes_window(0x0024_0100));
      assert!(!themes_window(0x0828_00a8));
      // Any one overlay trait alone is enough to skip, bar topmost or tool.
      assert!(!themes_window(0x20));
      assert!(!themes_window(0x0800_0000));
      assert!(!themes_window(0x88));
      assert!(themes_window(0x8));
      assert!(themes_window(0x80));
      assert!(themes_window(0));
   }
}
