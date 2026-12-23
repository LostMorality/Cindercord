//! Mouse and keyboard input for the debug shell on Windows.
//!
//! Everything goes to Discord's window as posted messages, so the window
//! stays where it is, behind whatever is in front, and the user's own
//! pointer and focus are never touched. Positions are client pixels, the
//! pixels `GET /ui/screen` answers with.

use std::{
   cell::Cell,
   collections::VecDeque,
   ffi::c_void,
   io,
   ptr,
   sync::{
      Mutex,
      MutexGuard,
      PoisonError,
      atomic::{
         AtomicBool,
         AtomicU32,
         Ordering,
      },
   },
   thread,
   time::{
      Duration,
      Instant,
   },
};

const WM_MOUSEMOVE: u32 = 0x0200;
const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_NCHITTEST: u32 = 0x0084;
const WM_MOUSEWHEEL: u32 = 0x020A;
const WM_MOUSEHWHEEL: u32 = 0x020E;
const WM_KEYDOWN: u32 = 0x0100;
const WM_KEYUP: u32 = 0x0101;
const WM_CHAR: u32 = 0x0102;
const WM_SYSKEYDOWN: u32 = 0x0104;
const WM_SYSKEYUP: u32 = 0x0105;

/// A key that is held during an input, as bits.
pub mod modifier {
   pub const SHIFT: u8 = 1;
   pub const CONTROL: u8 = 2;
   pub const ALT: u8 = 4;
   /// Right Alt, which a layout holds with Ctrl for some characters.
   pub const ALT_GR: u8 = 8;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Button {
   Left,
   Right,
   Middle,
}

impl Button {
   /// Its button-down message, its button-up message and its `MK_` bit.
   const fn messages(self) -> (u32, u32, usize) {
      match self {
         Self::Left => (0x0201, 0x0202, 0x0001),
         Self::Right => (0x0204, 0x0205, 0x0002),
         Self::Middle => (0x0207, 0x0208, 0x0010),
      }
   }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Point {
   x: i32,
   y: i32,
}

#[link(name = "user32")]
unsafe extern "system" {
   fn PostMessageW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> i32;
   fn PostThreadMessageW(thread: u32, msg: u32, wparam: usize, lparam: isize) -> i32;
   fn ClientToScreen(hwnd: *mut c_void, point: *mut Point) -> i32;
   fn SendMessageTimeoutW(
      hwnd: *mut c_void,
      msg: u32,
      wparam: usize,
      lparam: isize,
      flags: u32,
      timeout: u32,
      result: *mut usize,
   ) -> isize;
   fn ScreenToClient(hwnd: *mut c_void, point: *mut Point) -> i32;
   fn RegisterWindowMessageW(name: *const u16) -> u32;
   fn GetKeyboardState(state: *mut u8) -> i32;
   fn SetKeyboardState(state: *const u8) -> i32;
   fn GetKeyboardLayout(thread: u32) -> *mut c_void;
   fn GetWindowThreadProcessId(hwnd: *mut c_void, pid: *mut u32) -> u32;
   fn MapVirtualKeyExW(code: u32, kind: u32, layout: *mut c_void) -> u32;
   fn VkKeyScanExW(unit: u16, layout: *mut c_void) -> i16;
}

#[link(name = "kernel32")]
unsafe extern "system" {
   fn TrySubmitThreadpoolCallback(
      callback: unsafe extern "system" fn(*mut c_void, *mut c_void),
      context: *mut c_void,
      environment: *const c_void,
   ) -> i32;
}

thread_local! {
   /// The window thread's own keyboard state, while an input holds keys.
   static OWN_STATE: Cell<Option<[u8; 256]>> = const { Cell::new(None) };
}

/// The held-keys message, or 0 until an input has registered it.
static HELD: AtomicU32 = AtomicU32::new(0);

/// The message that sets which modifiers the window's thread sees as held.
/// It is posted around an input, so it takes effect in order with it.
fn held_message() -> Result<u32, String> {
   let known = HELD.load(Ordering::Acquire);
   if known != 0 {
      return Ok(known);
   }
   let name: Vec<u16> = "Cindercord.HeldKeys\0".encode_utf16().collect();
   // SAFETY: `name` is NUL-terminated.
   let id = unsafe { RegisterWindowMessageW(name.as_ptr()) };
   if id == 0 {
      return Err("Windows gave no message for held keys".to_owned());
   }
   // The same name always has the same id, so racing callers agree.
   HELD.store(id, Ordering::Release);
   Ok(id)
}

/// Held for one whole input, so two at once never mix their messages.
fn turn() -> MutexGuard<'static, ()> {
   static TURN: Mutex<()> = Mutex::new(());
   TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Takes the held-keys message on the window's thread, from its message hook.
/// The state set is that thread's alone: no other program sees a key down.
pub(crate) fn take_held(message: u32, wparam: usize) -> bool {
   if message == 0 || message != HELD.load(Ordering::Acquire) {
      return false;
   }
   if wparam == 0 {
      if let Some(state) = OWN_STATE.take() {
         // SAFETY: `state` is the 256 bytes this call reads.
         unsafe { SetKeyboardState(state.as_ptr()) };
      }
      return true;
   }
   let mut state = [0u8; 256];
   // SAFETY: `state` is the 256 bytes this call fills.
   unsafe { GetKeyboardState(state.as_mut_ptr()) };
   if OWN_STATE.get().is_none() {
      OWN_STATE.set(Some(state));
   }
   for (key, bits) in [
      (0x10, modifier::SHIFT),
      (0xA0, modifier::SHIFT),
      (0x11, modifier::CONTROL),
      (0xA2, modifier::CONTROL),
      (0x12, modifier::ALT | modifier::ALT_GR),
      (0xA4, modifier::ALT),
      (0xA5, modifier::ALT_GR),
   ] {
      state[key] = if wparam & usize::from(bits) == 0 {
         0
      } else {
         0x80
      };
   }
   // SAFETY: `state` is the 256 bytes this call reads.
   unsafe { SetKeyboardState(state.as_ptr()) };
   true
}

#[derive(Clone, Copy)]
enum To {
   Window(isize),
   Thread(u32),
}

#[derive(Clone, Copy)]
struct Message {
   to:     To,
   id:     u32,
   wparam: usize,
   lparam: isize,
}

impl Message {
   fn post(self) -> bool {
      // SAFETY: posts plain values; a window or thread gone since answers 0.
      let posted = unsafe {
         match self.to {
            To::Window(hwnd) => {
               PostMessageW(hwnd as *mut c_void, self.id, self.wparam, self.lparam)
            },
            To::Thread(thread) => PostThreadMessageW(thread, self.id, self.wparam, self.lparam),
         }
      };
      posted != 0
   }

   /// Posts it, or finds nothing left that it could reach.
   fn settle(self) -> bool {
      const ERROR_INVALID_WINDOW_HANDLE: i32 = 1400;
      const ERROR_INVALID_THREAD_ID: i32 = 1444;

      self.post()
         || matches!(
            io::Error::last_os_error().raw_os_error(),
            Some(ERROR_INVALID_WINDOW_HANDLE | ERROR_INVALID_THREAD_ID)
         )
   }
}

/// Releases that a full queue refused, oldest first. No input starts until they
/// are through, or a key or button would stay down.
static OWED: Mutex<VecDeque<Message>> = Mutex::new(VecDeque::new());

fn owed() -> MutexGuard<'static, VecDeque<Message>> {
   OWED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Posts what is owed, as far as there is room, and answers whether that was
/// all of it.
fn pay(owed: &mut VecDeque<Message>) -> bool {
   while owed.front().is_some_and(|message| message.settle()) {
      owed.pop_front();
   }
   owed.is_empty()
}

/// Whether something is paying what is owed.
static PAYING: AtomicBool = AtomicBool::new(false);

/// The thread that pays what is owed. It starts once and waits between
/// releases, so a later one needs no new thread.
static WORKER: Mutex<Option<thread::Thread>> = Mutex::new(None);

/// Wakes the paying thread, or starts it the first time.
fn wake_worker() -> Result<(), io::Error> {
   let mut worker = WORKER.lock().unwrap_or_else(PoisonError::into_inner);
   if let Some(worker) = worker.as_ref() {
      worker.unpark();
      return Ok(());
   }
   let handle = thread::Builder::new().name("cindercord-input".to_owned()).spawn(work)?;
   *worker = Some(handle.thread().clone());
   drop(worker);
   Ok(())
}

/// Pays whenever woken with something owed, for as long as Discord runs.
fn work() {
   loop {
      if PAYING.load(Ordering::Acquire) {
         drain_safely();
      }
      thread::park();
   }
}

/// Keeps paying on its own thread, else on the system thread pool. That thread
/// stays once it runs, so only failing to start it at all leaves what is left
/// for the next input.
fn pay_later() {
   if PAYING.swap(true, Ordering::AcqRel) {
      return;
   }
   let Err(error) = wake_worker() else {
      return;
   };
   // SAFETY: `drain_pooled` takes no context and outlives every callback.
   if unsafe { TrySubmitThreadpoolCallback(drain_pooled, ptr::null_mut(), ptr::null()) } != 0 {
      return;
   }
   PAYING.store(false, Ordering::Release);
   log::warn!("input: could not start a thread to finish a press: {error}");
}

/// Pays until nothing is owed.
fn drain() {
   loop {
      thread::sleep(Duration::from_millis(50));
      let mut owed = owed();
      if pay(&mut owed) {
         // Before the lock goes, so a release owed next starts a new drain.
         PAYING.store(false, Ordering::Release);
         return;
      }
   }
}

/// [`drain`], letting a later release start another if this one panics, and
/// never unwinding into the thread pool.
fn drain_safely() {
   if std::panic::catch_unwind(drain).is_err() {
      PAYING.store(false, Ordering::Release);
   }
}

unsafe extern "system" fn drain_pooled(_instance: *mut c_void, _context: *mut c_void) {
   drain_safely();
}

/// Discord's window, as one input found it. All of that input's messages go
/// there, whatever opens since.
struct Target {
   hwnd:   *mut c_void,
   thread: u32,
}

impl Target {
   fn find() -> Result<Self, String> {
      if !pay(&mut owed()) {
         pay_later();
         return Err("the window is still busy with the last input".to_owned());
      }
      let hwnd = window();
      // SAFETY: a lookup for a window, which answers 0 without one.
      let thread = unsafe { GetWindowThreadProcessId(hwnd, ptr::null_mut()) };
      if hwnd.is_null() || thread == 0 {
         return Err("Discord has no window yet".to_owned());
      }
      Ok(Self { hwnd, thread })
   }

   fn to_window(&self, id: u32, wparam: usize, lparam: isize) -> Message {
      Message {
         to: To::Window(self.hwnd as isize),
         id,
         wparam,
         lparam,
      }
   }

   /// The held keys are the thread's, so they go to it and still arrive after
   /// the window is gone.
   const fn to_thread(&self, id: u32, wparam: usize) -> Message {
      Message {
         to: To::Thread(self.thread),
         id,
         wparam,
         lparam: 0,
      }
   }

   fn post(&self, message: u32, wparam: usize, lparam: isize) -> Result<(), String> {
      taken(self.to_window(message, wparam, lparam).post())
   }

   /// Runs `input` with `mods` held for the window's thread.
   fn holding(&self, mods: u8, input: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
      if mods == 0 {
         return input();
      }
      if !crate::webview::hooked() {
         return Err("held keys need the window's message hook, which is not on yet".to_owned());
      }
      let held = held_message()?;
      taken(self.to_thread(held, usize::from(mods)).post())?;
      let done = input();
      let let_go = finish(self.to_thread(held, 0));
      done.and(let_go)
   }

   /// Posts the end of a press that was accepted.
   fn release(&self, message: u32, wparam: usize, lparam: isize) -> Result<(), String> {
      finish(self.to_window(message, wparam, lparam))
   }

   fn mouse(&self, message: u32, keys: usize, x: i32, y: i32) -> Result<(), String> {
      self.post(message, keys, packed(x, y))
   }
}

fn taken(posted: bool) -> Result<(), String> {
   posted
      .then_some(())
      .ok_or_else(|| "the window took no message".to_owned())
}

/// Posts a message that lets something go, or owes it when the queue is full.
fn finish(message: Message) -> Result<(), String> {
   let mut owed = owed();
   if owed.is_empty() && message.post() {
      return Ok(());
   }
   owed.push_back(message);
   drop(owed);
   pay_later();
   taken(false)
}

/// Two 16-bit halves in one message parameter.
const fn packed(low: i32, high: i32) -> isize {
   ((high & 0xFFFF) << 16 | (low & 0xFFFF)) as isize
}

/// The `MK_` bits for the held keys a mouse message reports itself.
const fn mouse_keys(mods: u8) -> usize {
   let shift = if mods & modifier::SHIFT == 0 {
      0
   } else {
      0x0004
   };
   let control = if mods & modifier::CONTROL == 0 {
      0
   } else {
      0x0008
   };
   shift | control
}

/// Long enough for the window to take the last message before the next.
fn settle() {
   thread::sleep(Duration::from_millis(20));
}

/// When a move last came in here, while its hover is kept.
static HOVERED: Mutex<Option<Instant>> = Mutex::new(None);

fn hovered() -> MutexGuard<'static, Option<Instant>> {
   HOVERED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether to keep Windows' word that the pointer left from Discord. Windows
/// sends it straight after a posted move, as the real pointer is elsewhere,
/// which would end the hover before anyone could look at it.
pub(crate) fn keep_hover(message: u32) -> bool {
   const HOLDS: Duration = Duration::from_secs(10);
   message == WM_MOUSELEAVE && hovered().is_some_and(|at| at.elapsed() < HOLDS)
}

/// Moves the pointer Discord sees, which is how something is hovered. The
/// hover stays until the next move; a position left of or above the window
/// ends it.
pub fn hover(x: i32, y: i32) -> Result<(), String> {
   let _turn = turn();
   let target = Target::find()?;
   if x < 0 || y < 0 {
      *hovered() = None;
      return target.post(WM_MOUSELEAVE, 0, 0);
   }
   *hovered() = Some(Instant::now());
   target.mouse(WM_MOUSEMOVE, 0, x, y)
}

/// What part of its frame the window says a position is, which is what Windows
/// asks before it gives a real press to the window.
const fn frame_part(hit: usize) -> Option<&'static str> {
   match hit {
      1 => None,
      2 => Some("the bar that drags the window"),
      8 => Some("the minimize button"),
      9 => Some("the maximize button"),
      20 => Some("the close button"),
      10..=17 => Some("the window's edge"),
      _ => Some("no part of the window's page"),
   }
}

/// Refuses a position where a real press would go to the window's frame and
/// never reach what is drawn there. The pointer has to be there already, as
/// GPUI answers from where it last saw it.
fn reaches(target: &Target, x: i32, y: i32) -> Result<(), String> {
   const SMTO_ABORTIFHUNG: u32 = 2;
   const TRIES: u32 = 8;
   let mut point = Point { x, y };
   // SAFETY: converts `point` in place for a window of this process.
   unsafe { ClientToScreen(target.hwnd, &raw mut point) };
   let mut part = None;
   let mut clear = false;
   // A busy window answers before it has taken the move, so one answer isn't
   // enough either way.
   for _ in 0..TRIES {
      let mut hit = 0;
      // SAFETY: asks a window of this process, which writes `hit` alone.
      let answered = unsafe {
         SendMessageTimeoutW(
            target.hwnd,
            WM_NCHITTEST,
            0,
            packed(point.x, point.y),
            SMTO_ABORTIFHUNG,
            1000,
            &raw mut hit,
         )
      };
      if answered == 0 {
         return Err("the window didn't say what is there".to_owned());
      }
      part = frame_part(hit);
      if part.is_none() && clear {
         return Ok(());
      }
      clear = part.is_none();
      settle();
   }
   Err(part.map_or_else(
      || "the window kept changing its mind on what is there".to_owned(),
      |part| format!("a real click at {x},{y} goes to {part}, not to what is drawn there"),
   ))
}

/// Clicks `count` times at a position, with `mods` held. Fails where a real
/// click would not get through.
pub fn click(x: i32, y: i32, button: Button, count: u8, mods: u8) -> Result<(), String> {
   let _turn = turn();
   let target = Target::find()?;
   let (down, up, bit) = button.messages();
   let keys = mouse_keys(mods);
   target.mouse(WM_MOUSEMOVE, 0, x, y)?;
   settle();
   reaches(&target, x, y)?;
   target.holding(mods, || {
      for _ in 0..count.clamp(1, 3) {
         target.mouse(down, keys | bit, x, y)?;
         target.release(up, keys, packed(x, y))?;
      }
      Ok(())
   })
}

/// Presses at `from`, moves to `to` over `took` and lets go there.
pub fn drag(from: (i32, i32), to: (i32, i32), took: Duration) -> Result<(), String> {
   const STEPS: i32 = 20;
   let _turn = turn();
   let target = Target::find()?;
   let (down, up, bit) = Button::Left.messages();
   target.mouse(WM_MOUSEMOVE, 0, from.0, from.1)?;
   settle();
   target.mouse(down, bit, from.0, from.1)?;
   let moved = (1..=STEPS).try_for_each(|step| {
      thread::sleep(took / 20);
      target.mouse(
         WM_MOUSEMOVE,
         bit,
         between(from.0, to.0, step, STEPS),
         between(from.1, to.1, step, STEPS),
      )
   });
   settle();
   let let_go = target.release(up, 0, packed(to.0, to.1));
   moved.and(let_go)
}

/// Where step `step` of `steps` from `from` to `to` is.
fn between(from: i32, to: i32, step: i32, steps: i32) -> i32 {
   let way = (i64::from(to) - i64::from(from)) * i64::from(step) / i64::from(steps);
   i32::try_from(i64::from(from) + way).unwrap_or(to)
}

/// Turns the wheel over a position. `dy` above zero scrolls toward what is
/// above, and 120 is one notch.
pub fn scroll(x: i32, y: i32, dx: i32, dy: i32) -> Result<(), String> {
   let _turn = turn();
   let target = Target::find()?;
   target.mouse(WM_MOUSEMOVE, 0, x, y)?;
   settle();
   let mut point = Point { x, y };
   // SAFETY: converts `point` in place for a window of this process.
   unsafe { ClientToScreen(target.hwnd, &raw mut point) };
   for (message, mut left) in [(WM_MOUSEWHEEL, dy), (WM_MOUSEHWHEEL, dx)] {
      // One message holds 16 bits of travel.
      while left != 0 {
         let part = left.clamp(-1200, 1200);
         #[expect(
            clippy::cast_sign_loss,
            reason = "the bits are kept, as the message has them"
         )]
         let wparam = packed(0, part) as usize & 0xFFFF_0000;
         target.mouse(message, wparam, point.x, point.y)?;
         left -= part;
      }
   }
   Ok(())
}

/// Types text into whatever has Discord's focus.
pub fn type_text(text: &str) -> Result<(), String> {
   let _turn = turn();
   let target = Target::find()?;
   for unit in text.encode_utf16() {
      target.post(WM_CHAR, usize::from(unit), 1)?;
      thread::sleep(Duration::from_millis(2));
   }
   Ok(())
}

/// The keyboard layout Discord types with, which can differ from this thread's.
fn layout() -> *mut c_void {
   // SAFETY: plain lookups; a window that is gone answers thread 0, which
   // stands for this thread.
   unsafe { GetKeyboardLayout(GetWindowThreadProcessId(window(), ptr::null_mut())) }
}

/// The modifiers a layout asks for, with `AltGr` for its Ctrl+Alt, which would
/// run a shortcut instead of typing the character.
const fn typed_with(mods: u8) -> u8 {
   const CONTROL_ALT: u8 = modifier::CONTROL | modifier::ALT;

   let mods = mods & (modifier::SHIFT | CONTROL_ALT);
   if mods & CONTROL_ALT == CONTROL_ALT {
      mods & !modifier::ALT | modifier::ALT_GR
   } else {
      mods
   }
}

/// The virtual key `name` stands for, with the modifiers its character takes.
#[must_use]
pub fn key(name: &str) -> Option<(u8, u8)> {
   let lower = name.to_ascii_lowercase();
   let named = match lower.as_str() {
      "enter" | "return" => 0x0D,
      "tab" => 0x09,
      "escape" | "esc" => 0x1B,
      "backspace" => 0x08,
      "space" => 0x20,
      "pageup" => 0x21,
      "pagedown" => 0x22,
      "end" => 0x23,
      "home" => 0x24,
      "left" => 0x25,
      "up" => 0x26,
      "right" => 0x27,
      "down" => 0x28,
      "insert" => 0x2D,
      "delete" => 0x2E,
      _ => 0,
   };
   if named != 0 {
      return Some((named, 0));
   }
   if let Some(number) = lower.strip_prefix('f').and_then(|n| n.parse::<u8>().ok())
      && (1..=24).contains(&number)
   {
      return Some((0x6F + number, 0));
   }
   let mut units = name.encode_utf16();
   let (Some(unit), None) = (units.next(), units.next()) else {
      return None;
   };
   // SAFETY: looks one character up in a layout.
   let found = unsafe { VkKeyScanExW(unit, layout()) };
   let [code, mods] = found.to_le_bytes();
   // The layout's own order of shift, control and alt is this module's too.
   (found != -1).then_some((code, typed_with(mods)))
}

/// Presses and lets go of the virtual key `code` with `mods` held.
pub fn press(code: u8, mods: u8) -> Result<(), String> {
   let _turn = turn();
   let target = Target::find()?;
   // SAFETY: a lookup in a layout.
   let scan = unsafe { MapVirtualKeyExW(u32::from(code), 0, layout()) } & 0xFF;
   // Arrows and the block above them are extended keys, or they read as the
   // number pad's.
   let extended = if matches!(code, 0x21..=0x28 | 0x2D | 0x2E) {
      1 << 24
   } else {
      0
   };
   let alt = mods & modifier::ALT != 0 && mods & modifier::CONTROL == 0;
   let (down, up, context) = if alt {
      (WM_SYSKEYDOWN, WM_SYSKEYUP, 1 << 29)
   } else {
      (WM_KEYDOWN, WM_KEYUP, 0)
   };
   let bits = 1 | isize::try_from(scan).unwrap_or(0) << 16 | extended | context;
   target.holding(mods, || {
      target.post(down, usize::from(code), bits)?;
      target.release(up, usize::from(code), bits | 0xC000_0000)
   })
}

/// A screen position in the window's client pixels.
#[must_use]
pub fn to_client(x: i32, y: i32) -> Option<(i32, i32)> {
   let mut point = Point { x, y };
   // SAFETY: converts `point` in place for a window of this process; without
   // one it answers 0.
   (unsafe { ScreenToClient(window(), &raw mut point) } != 0).then_some((point.x, point.y))
}

/// Discord's window handle, or null before it opens.
#[must_use]
pub fn window() -> *mut c_void {
   crate::webview::discord_hwnd()
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn names_keys() {
      assert_eq!(key("Escape"), Some((0x1B, 0)));
      assert_eq!(key("f1"), Some((0x70, 0)));
      assert_eq!(key("F24"), Some((0x87, 0)));
      assert_eq!(key("f25"), None);
      assert_eq!(key("nothing"), None);
      assert_eq!(key(""), None);
   }

   #[test]
   fn only_the_frame_takes_a_press_from_the_page() {
      assert_eq!(frame_part(1), None);
      assert_eq!(frame_part(2), Some("the bar that drags the window"));
      assert_eq!(frame_part(12), Some("the window's edge"));
      assert_eq!(frame_part(20), Some("the close button"));
      assert!(frame_part(0).is_some() && frame_part(usize::MAX).is_some());
   }

   #[test]
   fn a_characters_control_alt_is_alt_gr() {
      use modifier::{
         ALT_GR,
         CONTROL,
         SHIFT,
      };
      assert_eq!(typed_with(7), CONTROL | ALT_GR | SHIFT);
      assert_eq!(typed_with(CONTROL | SHIFT), CONTROL | SHIFT);
   }

   #[test]
   fn drags_between_far_positions() {
      assert_eq!(between(10, 30, 1, 20), 11);
      assert_eq!(between(30, 10, 20, 20), 10);
      assert_eq!(between(i32::MIN, i32::MAX, 20, 20), i32::MAX);
   }

   #[test]
   fn packs_negative_positions() {
      assert_eq!(packed(-1, 2), 0x0002_FFFF);
      assert_eq!(packed(3, 4), 0x0004_0003);
   }
}
