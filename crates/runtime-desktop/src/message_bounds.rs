//! Where a message's text is in the window, for the `window` surface.
//!
//! Discord names the element of a message's text `message-content-{message}`,
//! and what it writes in it is painted under that name. So for the frame or
//! two an answer takes, the paint hooks note where that is. Text that is laid
//! out beyond the edge of the chat may not be painted, which leaves nothing.

use std::{
   sync::{
      Mutex,
      MutexGuard,
      PoisonError,
      atomic::{
         AtomicBool,
         AtomicU64,
         Ordering,
      },
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_runtime::SurfaceError;

/// A line of Discord's text is 22px high, 16 of them above where its letters
/// stand.
const ABOVE: f32 = 16.0;
const BELOW: f32 = 6.0;
/// How long the hooks may take to go in and a frame to be painted.
const WAIT: Duration = Duration::from_millis(1500);
const LOOK: Duration = Duration::from_millis(5);
/// How long nothing of the message may be painted before that counts. A frame
/// may reuse the chat as it was drawn before, which paints nothing anew, until
/// the full redraw comes: at most 100ms later, and the time to draw it.
const REDRAWN: Duration = Duration::from_millis(150);

/// The message looked for, 0 for none.
static MESSAGE: AtomicU64 = AtomicU64::new(0);
/// Something was painted since, so the hooks are in.
static PAINTED: AtomicBool = AtomicBool::new(false);
/// The top and bottom of what was painted of it.
static EDGES: Mutex<Option<[f32; 2]>> = Mutex::new(None);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
   mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether text and pictures are to be noted as they are painted.
pub fn wanted() -> bool {
   MESSAGE.load(Ordering::Acquire) != 0
}

fn is_text_of(message: u64, name: &[u8]) -> bool {
   name
      .strip_prefix(b"message-content-")
      .and_then(|id| std::str::from_utf8(id).ok()?.parse::<u64>().ok())
      == Some(message)
}

/// Notes a letter that stands at `y`, or a picture `height` high from there,
/// painted under `names`.
pub fn painted<'a>(mut names: impl Iterator<Item = &'a [u8]>, y: f32, height: Option<f32>) {
   let message = MESSAGE.load(Ordering::Acquire);
   if message == 0 {
      return;
   }
   PAINTED.store(true, Ordering::Release);
   if !names.any(|name| is_text_of(message, name)) {
      return;
   }
   let [top, bottom] = height.map_or([y - ABOVE, y + BELOW], |height| [y, y + height]);
   let mut edges = lock(&EDGES);
   *edges = Some(edges.map_or([top, bottom], |[highest, lowest]| {
      [highest.min(top), lowest.max(bottom)]
   }));
}

fn answer(edges: Option<[f32; 2]>, height: f32) -> String {
   edges.map_or_else(
      || "null".to_owned(),
      |[top, bottom]| {
         serde_json::json!({ "top": top, "bottom": bottom, "height": height }).to_string()
      },
   )
}

/// What a plugin asked for, and the answer once there is one.
struct Asked {
   message: u64,
   at:      Instant,
   answer:  Option<Result<String, SurfaceError>>,
}

/// What was asked for, each message once, oldest first.
struct Queue {
   asked:   Vec<Asked>,
   /// The thread that measures runs.
   running: bool,
}

static QUEUE: Mutex<Queue> = Mutex::new(Queue {
   asked:   Vec::new(),
   running: false,
});
/// How many messages may wait. One past them is turned down until there is
/// room again.
const MOST: usize = 16;
/// An answer nobody came for is of a chat that has moved since.
const FRESH: Duration = Duration::from_millis(500);
const WAITING: &str = r#"{"waiting":true}"#;

impl Queue {
   /// The answer for `message`, which is put in line when there is none and it
   /// isn't yet.
   fn ask(&mut self, message: u64) -> Result<String, SurfaceError> {
      self
         .asked
         .retain(|held| held.answer.is_none() || held.at.elapsed() < FRESH);
      if let Some(at) = self.asked.iter().position(|held| held.message == message) {
         if self.asked[at].answer.is_none() {
            return Ok(WAITING.to_owned());
         }
         return self
            .asked
            .remove(at)
            .answer
            .unwrap_or(Err(SurfaceError::Failed));
      }
      if self.asked.len() >= MOST {
         return Err(SurfaceError::Failed);
      }
      self.asked.push(Asked {
         message,
         at: Instant::now(),
         answer: None,
      });
      Ok(WAITING.to_owned())
   }

   /// The next message to measure, or `None` once there is none, which ends
   /// the thread.
   fn next(&mut self) -> Option<u64> {
      let next = self
         .asked
         .iter()
         .find(|held| held.answer.is_none())
         .map(|held| held.message);
      self.running = next.is_some();
      next
   }

   fn answered(&mut self, message: u64, answer: Result<String, SurfaceError>) {
      if let Some(held) = self.asked.iter_mut().find(|held| held.message == message) {
         held.at = Instant::now();
         held.answer = Some(answer);
      }
   }
}

/// `message-bounds`: `{top, bottom, height}` of the text of `message` and of
/// the window, `null` when none of it is painted. That takes a frame, which
/// may itself wait for the plugin that asks, so until then the answer is
/// `{waiting: true}`.
#[cfg(any(x86_desktop, target_os = "macos"))]
pub fn of(message: u64) -> Result<String, SurfaceError> {
   if !crate::elements::supported() {
      return Err(SurfaceError::NotFoundInThisBuild);
   }
   if message == 0 {
      return Err(SurfaceError::Invalid);
   }
   let mut queue = lock(&QUEUE);
   let answer = queue.ask(message);
   if !queue.running && queue.asked.iter().any(|held| held.answer.is_none()) {
      let spawned = std::thread::Builder::new()
         .name("sunbird-message-bounds".to_owned())
         .spawn(|| {
            let next = || lock(&QUEUE).next();
            while let Some(message) = next() {
               let answer = std::panic::catch_unwind(|| measure(message)).unwrap_or_else(|_| {
                  MESSAGE.store(0, Ordering::Release);
                  Err(SurfaceError::Failed)
               });
               lock(&QUEUE).answered(message, answer);
            }
         });
      if spawned.is_err() {
         queue.asked.retain(|held| held.answer.is_some());
         return Err(SurfaceError::Failed);
      }
      queue.running = true;
   }
   drop(queue);
   answer
}

/// Whether what was noted `since` the redraw was asked for can be the answer.
fn settled(painted: bool, found: bool, since: Duration) -> bool {
   painted && (found || since >= REDRAWN)
}

#[cfg(any(x86_desktop, target_os = "macos"))]
fn measure(message: u64) -> Result<String, SurfaceError> {
   let height = crate::floating_panels::window_height().ok_or(SurfaceError::Failed)?;
   *lock(&EDGES) = None;
   PAINTED.store(false, Ordering::Release);
   MESSAGE.store(message, Ordering::Release);
   crate::mana_theme::request_apply();
   crate::accessories::invalidate_discord_windows();
   let start = Instant::now();
   while start.elapsed() < WAIT {
      let found = lock(&EDGES).is_some();
      if settled(PAINTED.load(Ordering::Acquire), found, start.elapsed()) {
         break;
      }
      std::thread::sleep(LOOK);
   }
   let seen = PAINTED.load(Ordering::Acquire);
   // The next frame starts once the one that was noted is painted whole.
   let whole = seen && crate::gpui_actions::with_window(|_, _| Ok(())).is_ok();
   MESSAGE.store(0, Ordering::Release);
   crate::mana_theme::request_apply();
   if !whole {
      return Err(SurfaceError::Failed);
   }
   let edges = lock(&EDGES).take();
   Ok(answer(edges, height))
}

#[cfg(not(any(x86_desktop, target_os = "macos")))]
pub const fn of(_message: u64) -> Result<String, SurfaceError> {
   Err(SurfaceError::NotFoundInThisBuild)
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn a_message_is_missed_only_after_the_full_redraw() {
      assert!(!settled(false, false, WAIT));
      assert!(!settled(true, false, Duration::ZERO));
      assert!(settled(true, false, REDRAWN));
      assert!(settled(true, true, Duration::ZERO));
   }

   #[test]
   fn only_the_text_of_the_message_counts() {
      let row: [&[u8]; 2] = [b"msg", b"message-content-900"];
      let other: [&[u8]; 2] = [b"msg", b"message-content-9001"];
      painted(row.into_iter(), 100.0, None);
      assert!(lock(&EDGES).is_none(), "nobody asked");
      MESSAGE.store(900, Ordering::Release);
      painted(other.into_iter(), 10.0, None);
      assert!(PAINTED.load(Ordering::Acquire) && lock(&EDGES).is_none());
      painted(row.into_iter(), 100.0, None);
      painted(row.into_iter(), 122.0, None);
      painted(row.into_iter(), 90.0, Some(48.0));
      MESSAGE.store(0, Ordering::Release);
      let edges = lock(&EDGES).take();
      assert_eq!(edges, Some([84.0, 138.0]));
      let answer: serde_json::Value = serde_json::from_str(&answer(edges, 800.0)).unwrap();
      assert_eq!(
         answer,
         serde_json::json!({ "top": 84.0, "bottom": 138.0, "height": 800.0 })
      );
   }

   fn queue() -> Queue {
      Queue {
         asked:   Vec::new(),
         running: true,
      }
   }

   #[test]
   fn an_answer_is_collected_once_and_fresh() {
      let waiting = || Ok(WAITING.to_owned());
      let mut queue = queue();
      assert_eq!(queue.ask(900), waiting());
      assert_eq!(queue.ask(900), waiting());
      assert_eq!(queue.asked.len(), 1);
      queue.answered(900, Ok("null".to_owned()));
      assert_eq!(queue.ask(900), Ok("null".to_owned()));
      assert_eq!(queue.ask(900), waiting(), "it is looked for anew");
      queue.answered(900, Ok("null".to_owned()));
      if let Some(old) = Instant::now().checked_sub(FRESH * 2) {
         queue.asked[0].at = old;
         assert_eq!(queue.ask(900), waiting());
      }
   }

   #[test]
   fn messages_asked_for_in_turn_each_get_their_answer() {
      let mut queue = queue();
      for message in [900, 901, 900, 901] {
         assert_eq!(queue.ask(message), Ok(WAITING.to_owned()));
      }
      for message in [900, 901] {
         assert_eq!(queue.next(), Some(message));
         queue.answered(message, Ok(message.to_string()));
      }
      assert_eq!(queue.next(), None);
      assert!(!queue.running);
      assert_eq!(queue.ask(901), Ok("901".to_owned()));
      assert_eq!(queue.ask(900), Ok("900".to_owned()));
   }

   #[test]
   fn only_so_many_messages_wait() {
      let mut queue = queue();
      for message in 1..=MOST as u64 {
         assert_eq!(queue.ask(message), Ok(WAITING.to_owned()));
      }
      assert_eq!(queue.ask(900), Err(SurfaceError::Failed));
      assert_eq!(queue.ask(1), Ok(WAITING.to_owned()));
   }

   #[test]
   fn a_message_out_of_sight_has_none() {
      assert_eq!(answer(None, 800.0), "null");
   }
}
