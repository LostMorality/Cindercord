//! Frames of our own on Discord's gateway connection, for the `presence`
//! surface's `request-members` and `set-voice-state`.
//!
//! A sink takes a frame only after its `poll_ready`, from the task that owns
//! it. The gateway's task polls its socket's stream with the same waker it
//! polls the sink with, and never while a send of its own is half done, so
//! [`pump`] runs from the stream's poll: it finds the sink whose last poll had
//! this waker and sends what waits for it there, the way Discord's own `send`
//! does. The sink's `drop` is hooked too, so one that went is never touched.
//!
//! Every frame Discord sends counts against the budget it keeps itself, and
//! ours stay under the lower of its two limits.

use std::{
   collections::VecDeque,
   ffi::c_void,
   io,
   mem,
   sync::{
      Mutex,
      MutexGuard,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicBool,
         AtomicU64,
         Ordering,
      },
      mpsc::{
         self,
         Receiver,
         RecvTimeoutError,
         Sender,
      },
   },
   task::Waker,
   thread,
   time::{
      Duration,
      Instant,
   },
};

use base64::{
   Engine as _,
   engine::general_purpose::URL_SAFE_NO_PAD,
};
use phoenix_hook::image::Image;
use phoenix_runtime::{
   SurfaceError,
   gateway::{
      SendAction,
      observe_send,
   },
   voice::VoiceState,
};
use phoenix_sigs::{
   Found,
   locate::gateway::GatewaySink,
};
use serde::Deserialize;
use serde_json::{
   Map,
   Value,
   json,
   value::RawValue,
};

use crate::gateway_send::{
   RawWsMessage,
   StartSendFn,
};

const HEARTBEAT: u32 = 1;
const IDENTIFY: u32 = 2;
const VOICE_STATE: u32 = 4;
const RESUME: u32 = 6;
const REQUEST_MEMBERS: u32 = 8;
/// Discord sends its less pressing frames only while fewer than this left in
/// the last [`WINDOW`], and the pressing ones up to 110.
const BUDGET: usize = 80;
const WINDOW: Duration = Duration::from_secs(60);
/// How many of our frames may wait for one socket.
const WAITING_MAX: usize = 20;
/// How long a frame waits before it is given up.
const WAIT: Duration = Duration::from_secs(60);
/// How long a voice state update waits, as the call it is about goes on
/// changing.
const VOICE_WAIT: Duration = Duration::from_secs(10);
/// How long the client can still name the call a voice state update of its own
/// just left.
const VOICE_ANSWER: Duration = Duration::from_secs(3);
/// How long after signing in a socket counts as signed in when Discord has
/// not said anything on it itself.
const SIGN_IN: Duration = Duration::from_secs(10);
/// How long a socket asked to start a new session has to say so. The identify
/// it answers with within that time is held back.
const RENEWAL: Duration = Duration::from_secs(5);
/// How long what makes it do so waits to be handed over, short enough that the
/// answer still comes within [`RENEWAL`].
const RENEWAL_WAIT: Duration = Duration::from_secs(3);
/// How many servers are remembered per socket, to tell which account's it is.
const GUILDS_KEPT: usize = 64;
/// What the server takes per request.
pub const USERS_MAX: usize = 100;
/// The longest frame the server takes. It closes the connection on a longer
/// one.
const FRAME_MAX: usize = 4096;
/// What marks a nonce as ours.
const NONCE: &str = "cindercord-";
/// Room for the sink's `Poll<Result<(), WsError>>`, 0x18 bytes on 102113.
const ANSWER_WORDS: usize = 16;

// sret in arg 0, self in arg 1, &mut Context in arg 2
type PollFn = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> *mut c_void;
type DropFn = unsafe extern "C" fn(*mut c_void);

struct Calls {
   drop_fn:    DropFn,
   poll_ready: PollFn,
   poll_flush: PollFn,
   start_send: StartSendFn,
   ok_tag:     u64,
   pending:    u64,
}

static CALLS: OnceLock<Calls> = OnceLock::new();
static HOOKED: AtomicBool = AtomicBool::new(false);
/// Takes a waker and when to wake it.
static TIMER: OnceLock<Sender<(Instant, Waker)>> = OnceLock::new();
static SINKS: Mutex<Vec<Sink>> = Mutex::new(Vec::new());
/// Whether any sink has a frame waiting or half sent, so a poll without one
/// costs a load.
static BUSY: AtomicBool = AtomicBool::new(false);
static NEXT_NONCE: AtomicU64 = AtomicU64::new(1);

struct Waiting {
   text:    String,
   expires: Instant,
}

/// A gateway socket's write half, one per signed-in account.
struct Sink {
   at:        usize,
   waker:     Waker,
   /// When it signed in, and whether Discord sent something of its own since.
   signed_in: Option<Instant>,
   live:      bool,
   /// The account it signed in as.
   account:   Option<u64>,
   /// Until when its next identify is held back, see [`renew`].
   renewing:  Option<Instant>,
   /// When it last sent something other than a heartbeat.
   spoke:     Instant,
   /// The servers its frames named, newest last.
   guilds:    VecDeque<u64>,
   sent:      VecDeque<Instant>,
   waiting:   VecDeque<Waiting>,
   /// The voice state update Discord last sent, before any hook, while it puts
   /// the account in a call.
   voice:     Option<Map<String, Value>>,
   /// When Discord sent it.
   voice_at:  Instant,
   /// Until when `voice` is to go out again.
   voice_due: Option<Instant>,
   /// Whether a frame of ours is in it but not on the wire yet.
   flushing:  bool,
}

/// What [`pump`] does next with a sink.
#[derive(Debug, PartialEq, Eq)]
enum Turn {
   Nothing,
   Flush,
   Send(String),
   /// The voice state update, which the send hooks have yet to see.
   Voice(String),
   /// The budget is used up until then.
   Later(Duration),
}

#[derive(Deserialize)]
struct Frame<'a> {
   op: u32,
   #[serde(borrow)]
   d:  Option<&'a RawValue>,
}

impl Sink {
   const fn new(at: usize, waker: Waker, now: Instant) -> Self {
      Self {
         at,
         waker,
         signed_in: None,
         live: false,
         account: None,
         renewing: None,
         spoke: now,
         guilds: VecDeque::new(),
         sent: VecDeque::new(),
         waiting: VecDeque::new(),
         voice: None,
         voice_at: now,
         voice_due: None,
         flushing: false,
      }
   }

   /// Notes a frame Discord sent.
   fn note(&mut self, text: &str, now: Instant) {
      self.count(now);
      let Ok(Frame { op, d }) = serde_json::from_str(text) else {
         return;
      };
      match op {
         HEARTBEAT => {},
         // Holds the token, of which only the account's id is read.
         IDENTIFY | RESUME => {
            self.account = d.and_then(|d| account_in(d.get())).or(self.account);
            self.signed_in = Some(now);
            self.live = false;
            self.spoke = now;
            if op == IDENTIFY {
               self.voice = None;
               self.voice_due = None;
            }
         },
         _ => {
            if op == VOICE_STATE {
               self.voice = d
                  .and_then(|d| serde_json::from_str::<Map<String, Value>>(d.get()).ok())
                  .filter(|voice| channel_of(voice).is_some());
               self.voice_at = now;
               self.voice_due = None;
            }
            self.live = self.signed_in.is_some();
            self.spoke = now;
            for guild in d.map_or_else(Vec::new, |d| guilds_in(d.get())) {
               self.guilds.retain(|known| *known != guild);
               if self.guilds.len() == GUILDS_KEPT {
                  self.guilds.pop_front();
               }
               self.guilds.push_back(guild);
            }
         },
      }
   }

   /// Notes a frame Discord sent, unless it is the identify a renewal holds
   /// back.
   fn takes(&mut self, text: &str, now: Instant) -> bool {
      let held = self.renewing.is_some_and(|until| now < until)
         && serde_json::from_str::<Frame<'_>>(text).is_ok_and(|frame| frame.op == IDENTIFY);
      if held {
         self.renewing = None;
         self.signed_in = None;
         self.live = false;
         self.voice = None;
         self.voice_due = None;
      } else {
         self.note(text, now);
      }
      held
   }

   fn count(&mut self, now: Instant) {
      self
         .sent
         .retain(|at| now.saturating_duration_since(*at) < WINDOW);
      self.sent.push_back(now);
   }

   /// Whether the server takes requests on it by now.
   fn ready(&self, now: Instant) -> bool {
      self
         .signed_in
         .is_some_and(|at| self.live || now.saturating_duration_since(at) >= SIGN_IN)
   }

   fn turn(&mut self, now: Instant) -> Turn {
      if self.flushing {
         return Turn::Flush;
      }
      self.waiting.retain(|frame| now < frame.expires);
      self.voice_due = self.voice_due.filter(|expires| now < *expires);
      if !self.busy() {
         return Turn::Nothing;
      }
      if let Some(at) = self.signed_in.filter(|_| !self.ready(now)) {
         return Turn::Later((at + SIGN_IN).saturating_duration_since(now));
      }
      self
         .sent
         .retain(|at| now.saturating_duration_since(*at) < WINDOW);
      if self.sent.len() >= BUDGET {
         let frees = self.sent[self.sent.len() - BUDGET] + WINDOW;
         return Turn::Later(frees.saturating_duration_since(now));
      }
      if let Some(voice) = self.voice.as_ref().filter(|_| self.voice_due.is_some()) {
         return Turn::Voice(json!({ "op": VOICE_STATE, "d": voice }).to_string());
      }
      self
         .waiting
         .front()
         .map_or(Turn::Nothing, |frame| Turn::Send(frame.text.clone()))
   }

   /// Whether its voice state update is so new that the client may not have
   /// followed it yet.
   fn unanswered(&self, now: Instant) -> bool {
      now.saturating_duration_since(self.voice_at) < VOICE_ANSWER
   }

   const fn busy(&self) -> bool {
      self.flushing || !self.waiting.is_empty() || self.voice_due.is_some()
   }
}

/// The account an identify's or a resume's data signs in as: a token starts
/// with its id.
fn account_in(data: &str) -> Option<u64> {
   #[derive(Deserialize)]
   struct SignIn<'a> {
      token: &'a str,
   }
   let SignIn { token } = serde_json::from_str(data).ok()?;
   let (id, _) = token.split_once('.')?;
   let id = URL_SAFE_NO_PAD.decode(id.trim_end_matches('=')).ok()?;
   std::str::from_utf8(&id).ok()?.parse().ok()
}

fn channel_of(voice: &Map<String, Value>) -> Option<u64> {
   voice.get("channel_id")?.as_str()?.parse().ok()
}

/// The calls the signed-in accounts are in from this client.
fn own_calls() -> Vec<VoiceState> {
   let mut calls = phoenix_runtime::voice::states(None);
   calls.retain(|call| call.this_client);
   calls
}

/// Which of `sinks` can send their voice state update again without moving
/// their account out of `calls`, which are this client's.
fn in_calls(sinks: &mut [Sink], calls: &[VoiceState], now: Instant) -> Vec<bool> {
   // Someone else can have moved the account since it joined. With one account
   // there is no doubt whose call it is.
   if let ([sink], [call]) = (&mut *sinks, calls)
      && !sink.unanswered(now)
      && let Some(voice) = &mut sink.voice
   {
      voice.insert("channel_id".to_owned(), call.channel.to_string().into());
      voice.insert(
         "guild_id".to_owned(),
         call.guild.map(|guild| guild.to_string()).into(),
      );
   }
   let channels = sinks
      .iter()
      .filter_map(|sink| channel_of(sink.voice.as_ref()?))
      .collect::<Vec<_>>();
   let alone = channels.len() == 1;
   sinks
      .iter()
      .map(|sink| {
         let Some(channel) = sink.voice.as_ref().and_then(channel_of) else {
            return false;
         };
         let joined = calls.iter().filter(|call| call.channel == channel).count();
         // More sinks than calls means one was put out of the channel, and its
         // frame would bring it back.
         (alone && sink.unanswered(now)) || channels.iter().filter(|&&held| held == channel).count() <= joined
      })
      .collect()
}

/// Marks the voice state update of every sink with one of `calls` to go out
/// again. Answers how many will.
fn mark_voice(sinks: &mut [Sink], calls: &[VoiceState], now: Instant) -> usize {
   let ours = in_calls(sinks, calls, now);
   for (sink, _) in sinks.iter_mut().zip(&ours).filter(|(_, ours)| **ours) {
      sink.voice_due = Some(now + VOICE_WAIT);
   }
   ours.into_iter().filter(|ours| *ours).count()
}

/// Drops the waiting voice state updates of accounts whose call ended or moved
/// while they waited.
fn recheck_voice(sinks: &mut [Sink], calls: &[VoiceState], now: Instant) {
   if sinks.iter().all(|sink| sink.voice_due.is_none()) {
      return;
   }
   for (ours, sink) in in_calls(sinks, calls, now).into_iter().zip(sinks) {
      if !ours {
         sink.voice_due = None;
      }
   }
}

/// The servers a frame's data names: its `guild_id`, or the keys of a
/// subscription's `subscriptions`.
fn guilds_in(data: &str) -> Vec<u64> {
   let Ok(data) = serde_json::from_str::<Value>(data) else {
      return Vec::new();
   };
   let id = |value: &Value| value.as_str().and_then(|id| id.parse().ok());
   let named = match &data["guild_id"] {
      Value::Array(ids) => ids.iter().filter_map(id).collect(),
      one => id(one).into_iter().collect::<Vec<u64>>(),
   };
   let subscribed = data["subscriptions"].as_object();
   named
      .into_iter()
      .chain(
         subscribed
            .into_iter()
            .flat_map(|guilds| guilds.keys().filter_map(|id| id.parse().ok())),
      )
      .collect()
}

/// The sink whose account is in one of `guilds`: the one that named one of
/// them, else the one Discord last used, which is the account on screen.
fn pick(sinks: &[Sink], guilds: &[u64], now: Instant) -> Option<usize> {
   sinks
      .iter()
      .enumerate()
      .filter(|(_, sink)| sink.signed_in.is_some())
      .max_by_key(|(_, sink)| {
         (
            sink.guilds.iter().any(|guild| guilds.contains(guild)),
            sink.ready(now),
            sink.spoke,
         )
      })
      .map(|(at, _)| at)
}

fn sinks() -> MutexGuard<'static, Vec<Sink>> {
   SINKS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether frames of ours can go out in this build.
pub fn hooked() -> bool {
   HOOKED.load(Ordering::Acquire)
}

/// Hooks the sink's `poll_ready` and `drop`. `start_send` is Discord's own,
/// under [`crate::gateway_send`]'s hook.
pub fn install(image: &Image<'static>, located: Found<GatewaySink>, start_send: StartSendFn) {
   let found = match located {
      Ok(found) => found,
      Err(err) => {
         log::info!("gateway requests: {err}, plugins can't request members");
         return;
      },
   };
   let polls = [found.poll_ready, found.poll_flush].map(|poll| {
      if crate::X86_CODE {
         Some(poll)
      } else {
         phoenix_hook::image::sret_caller(poll)
      }
   });
   let detour = poll_ready_detour as *const () as usize;
   let detour = if crate::X86_CODE {
      Some(detour)
   } else {
      phoenix_hook::image::sret_callee(detour)
   };
   let ([Some(poll_ready), Some(poll_flush)], Some(detour)) = (polls, detour) else {
      log::warn!("gateway requests: no memory for arm64 sret thunks");
      return;
   };
   // SAFETY: the locator checked these are the sink's own methods, with the
   // `dyn Sink` ABI these types spell out (or their arm64 thunks).
   let calls = unsafe {
      Calls {
         drop_fn: mem::transmute::<usize, DropFn>(found.drop_fn),
         poll_ready: mem::transmute::<usize, PollFn>(poll_ready),
         poll_flush: mem::transmute::<usize, PollFn>(poll_flush),
         start_send,
         ok_tag: found.ok_tag,
         pending: found.pending,
      }
   };
   let _ = CALLS.set(calls);
   let writes = found
      .tables
      .iter()
      .flat_map(|&table| {
         [
            (table, drop_detour as *const () as usize),
            (table + 3 * size_of::<usize>(), detour),
         ]
      })
      .collect::<Vec<_>>();
   if let Err(err) = start_timer() {
      log::warn!("gateway requests: no thread to wait on ({err}), plugins can't request members");
      return;
   }
   // SAFETY: the slots of the verified vtables that hold these two methods.
   match unsafe { image.swap_words(&writes) } {
      Ok(_) => HOOKED.store(true, Ordering::Release),
      Err(err) => log::error!("gateway requests: failed to swap vtable slots: {err}"),
   }
}

unsafe extern "C" fn poll_ready_detour(
   out: *mut c_void,
   this: *mut c_void,
   cx: *mut c_void,
) -> *mut c_void {
   // SAFETY: cx is the poll's &mut Context, whose first word is its &Waker.
   let waker = unsafe { &**cx.cast::<*const Waker>() };
   let old = {
      let mut sinks = sinks();
      if let Some(sink) = sinks.iter_mut().find(|sink| sink.at == this.addr()) {
         (!sink.waker.will_wake(waker)).then(|| mem::replace(&mut sink.waker, waker.clone()))
      } else {
         sinks.push(Sink::new(this.addr(), waker.clone(), Instant::now()));
         None
      }
   };
   // The last waker can take its task and that one's sink along, whose `drop`
   // takes the lock.
   drop(old);
   let calls = CALLS.get().expect("set before the slots are swapped");
   // SAFETY: forwards to the sink's own poll_ready.
   unsafe { (calls.poll_ready)(out, this, cx) }
}

unsafe extern "C" fn drop_detour(this: *mut c_void) {
   let gone = {
      let mut sinks = sinks();
      let at = sinks.iter().position(|sink| sink.at == this.addr());
      let gone = at.map(|at| sinks.swap_remove(at));
      BUSY.store(sinks.iter().any(Sink::busy), Ordering::Release);
      gone
   };
   drop(gone);
   let calls = CALLS.get().expect("set before the slots are swapped");
   // SAFETY: forwards to the sink's own drop glue.
   unsafe { (calls.drop_fn)(this) }
}

/// Notes a frame Discord hands the sink at `this`. Answers whether to hold it
/// back.
#[must_use]
pub fn sent(this: usize, text: &str) -> bool {
   if !hooked() {
      return false;
   }
   sinks()
      .iter_mut()
      .find(|sink| sink.at == this)
      .is_some_and(|sink| sink.takes(text, Instant::now()))
}

/// The socket of the account `front`. Without knowing whose each one is, only
/// the single one there is counts.
fn socket_of(sinks: &[Sink], front: Option<u64>) -> Option<usize> {
   let signed_in = |sink: &&Sink| sink.signed_in.is_some();
   let named = sinks
      .iter()
      .filter(signed_in)
      .filter(|sink| front.is_some() && sink.account == front)
      .max_by_key(|sink| sink.signed_in)
      .map(|sink| sink.at);
   let mut all = sinks.iter().filter(signed_in);
   named.or_else(|| {
      all.next()
         .filter(|sink| all.next().is_none() && (sink.account.is_none() || front.is_none()))
         .map(|sink| sink.at)
   })
}

/// Has the account in front sign in again as a new session, as if Discord's
/// server had ended the one it has and then asked for a new connection. Answers
/// whether it will.
///
/// The client answers the first with an identify on the socket it has. That
/// one is held back, as the server refuses a second identify on a socket, and
/// the client identifies on the new one, having no session to resume.
pub fn renew() -> bool {
   let front = phoenix_runtime::account::current_user();
   let mut held = sinks();
   let Some(at) = socket_of(&held, front) else {
      return false;
   };
   let now = Instant::now();
   let Some((waker, before)) = held.iter_mut().find(|sink| sink.at == at).map(|sink| {
      let before = sink.renewing.replace(now + RENEWAL);
      (sink.waker.clone(), before)
   }) else {
      return false;
   };
   drop(held);
   let queued = crate::gateway_send::renew(&waker, now + RENEWAL_WAIT);
   if !queued && let Some(sink) = sinks().iter_mut().find(|sink| sink.at == at) {
      // An earlier renewal can still be on its way.
      sink.renewing = before;
   }
   queued
}

/// Sends what waits for the socket of the task polling with `cx`.
///
/// # Safety
///
/// `cx` is the live `&mut Context` of a gateway stream's poll, on its thread.
#[expect(clippy::significant_drop_tightening, reason = "the busy flag is set under the lock")]
pub unsafe fn pump(cx: *mut c_void) {
   if !BUSY.load(Ordering::Acquire) {
      return;
   }
   let Some(calls) = CALLS.get() else {
      return;
   };
   // SAFETY: as in [`poll_ready_detour`].
   let waker = unsafe { &**cx.cast::<*const Waker>() };
   let now = Instant::now();
   let joined = own_calls();
   let (at, turn) = {
      let mut sinks = sinks();
      recheck_voice(&mut sinks, &joined, now);
      let Some(sink) = sinks.iter_mut().find(|sink| sink.waker.will_wake(waker)) else {
         return;
      };
      let turn = sink.turn(now);
      let at = sink.at;
      BUSY.store(sinks.iter().any(Sink::busy), Ordering::Release);
      (at, turn)
   };
   let this = std::ptr::with_exposed_provenance_mut::<c_void>(at);
   let mut answer = [0_u64; ANSWER_WORDS];
   let out = answer.as_mut_ptr().cast::<c_void>();
   match &turn {
      Turn::Nothing => return,
      Turn::Later(wait) => {
         wake_after(waker, *wait);
         return;
      },
      Turn::Flush => {},
      Turn::Send(_) | Turn::Voice(_) => {
         // SAFETY: `this` is live, since its drop takes it off the list, and
         // this is its task, between two of Discord's own sends.
         unsafe { (calls.poll_ready)(out, this, cx) };
         if answer[0] == calls.pending {
            return;
         }
         if answer[0] != calls.ok_tag {
            finish(at, false, now);
            return;
         }
         let (text, voice) = match turn {
            // Our frames go around the hook Discord's own pass.
            Turn::Voice(text) => {
               match observe_send(&text) {
                  SendAction::Pass => (text, true),
                  SendAction::Replace(text) => (text, true),
                  SendAction::Drop => {
                     if let Some(sink) = sinks().iter_mut().find(|sink| sink.at == at) {
                        sink.voice_due = None;
                     }
                     if finish(at, true, now) {
                        waker.wake_by_ref();
                     }
                     return;
                  },
               }
            },
            Turn::Send(text) => (text, false),
            Turn::Nothing | Turn::Flush | Turn::Later(_) => return,
         };
         // SAFETY: the message's text comes from Discord's allocator, and the
         // sink takes it over after a `poll_ready` that said yes.
         let taken = unsafe {
            RawWsMessage::text(text.as_bytes()).is_some_and(|mut message| {
               (calls.start_send)(out, this, &raw mut message);
               true
            })
         };
         if !taken || answer[0] != calls.ok_tag {
            finish(at, false, now);
            return;
         }
         if let Some(sink) = sinks().iter_mut().find(|sink| sink.at == at) {
            if voice {
               sink.voice_due = None;
            } else {
               sink.waiting.pop_front();
            }
            sink.count(now);
            sink.flushing = true;
         }
      },
   }
   // SAFETY: as above.
   unsafe { (calls.poll_flush)(out, this, cx) };
   if answer[0] == calls.pending {
      return;
   }
   if finish(at, answer[0] == calls.ok_tag, now) {
      waker.wake_by_ref();
   }
}

/// Notes that the sink at `at` flushed, or that it failed, in which case
/// Discord's own poll meets the same error. Answers whether more waits.
fn finish(at: usize, flushed: bool, now: Instant) -> bool {
   let mut sinks = sinks();
   let more = sinks
      .iter_mut()
      .find(|sink| sink.at == at)
      .is_some_and(|sink| {
         sink.flushing = false;
         if !flushed {
            log::warn!("gateway requests: the socket took no frame");
            sink.waiting.clear();
            sink.voice_due = None;
         }
         !matches!(sink.turn(now), Turn::Nothing)
      });
   BUSY.store(sinks.iter().any(Sink::busy), Ordering::Release);
   more
}

/// Wakes the gateway once its budget has room again.
fn wake_after(waker: &Waker, wait: Duration) {
   if let Some(timer) = TIMER.get() {
      let _ = timer.send((Instant::now() + wait, waker.clone()));
   }
}

fn start_timer() -> io::Result<()> {
   let (timer, asked) = mpsc::channel();
   thread::Builder::new()
      .name("phoenix-gateway-timer".to_owned())
      .spawn(move || wake_each(&asked))?;
   let _ = TIMER.set(timer);
   Ok(())
}

/// Wakes each waker when it asked to be, each account's gateway having its own.
fn wake_each(asked: &Receiver<(Instant, Waker)>) {
   let mut waiting = Vec::<(Instant, Waker)>::new();
   loop {
      let next = waiting.iter().map(|(at, _)| *at).min();
      let come = next.map_or_else(
         || asked.recv().map_err(|_| RecvTimeoutError::Disconnected),
         |at| asked.recv_timeout(at.saturating_duration_since(Instant::now())),
      );
      match come {
         Ok(new) => {
            match waiting
               .iter_mut()
               .find(|(_, waker)| waker.will_wake(&new.1))
            {
               Some(held) => *held = new,
               None => waiting.push(new),
            }
         },
         Err(RecvTimeoutError::Timeout) => {
            let now = Instant::now();
            for (_, waker) in waiting.extract_if(.., |(at, _)| *at <= now) {
               waker.wake();
            }
         },
         Err(RecvTimeoutError::Disconnected) => return,
      }
   }
}

/// What a plugin's `request-members` asks for.
#[derive(Deserialize)]
struct Asked {
   guild:    Option<Value>,
   #[serde(default)]
   guilds:   Vec<Value>,
   #[serde(default)]
   user_ids: Vec<Value>,
   query:    Option<String>,
   limit:    Option<u32>,
   #[serde(default)]
   presences: bool,
}

/// The frame for `args`, as Discord's own web client writes it, and the
/// servers it is for. `None` when it asks for nothing or too much.
fn frame(args: &str, nonce: &str) -> Option<(String, Vec<u64>)> {
   let asked = serde_json::from_str::<Asked>(args).ok()?;
   let ids = |values: &[Value]| {
      values
         .iter()
         .map(|value| {
            value
               .as_str()
               .and_then(|id| id.parse().ok())
               .or_else(|| value.as_u64())
         })
         .collect::<Option<Vec<u64>>>()
   };
   let mut guilds = ids(&asked.guilds)?;
   guilds.extend(ids(asked.guild.as_slice())?);
   let users = ids(&asked.user_ids)?;
   let query = asked.query.filter(|query| !query.is_empty());
   if guilds.is_empty()
      || guilds.len() > USERS_MAX
      || users.len() > USERS_MAX
      || users.is_empty() == query.is_none()
   {
      return None;
   }
   let text = |ids: &[u64]| ids.iter().map(u64::to_string).collect::<Vec<_>>();
   let mut data = json!({
      "guild_id": text(&guilds),
      "presences": asked.presences,
      "nonce": nonce,
   });
   if let Some(query) = query {
      data["query"] = query.into();
      data["limit"] = asked.limit.unwrap_or(10).clamp(1, 100).into();
   } else {
      data["user_ids"] = text(&users).into();
   }
   let text = json!({ "op": REQUEST_MEMBERS, "d": data }).to_string();
   (text.len() <= FRAME_MAX).then_some((text, guilds))
}

/// Asks Discord for the members `args` names over the account's own
/// connection. Answers the nonce its `members-chunk` events carry.
#[expect(clippy::significant_drop_tightening, reason = "the busy flag is set under the lock")]
pub fn request_members(args: &str) -> Result<String, SurfaceError> {
   let nonce = format!("{NONCE}{}", NEXT_NONCE.fetch_add(1, Ordering::Relaxed));
   let (text, guilds) = frame(args, &nonce).ok_or(SurfaceError::Invalid)?;
   let now = Instant::now();
   let waker = {
      let mut sinks = sinks();
      let at = pick(&sinks, &guilds, now).ok_or(SurfaceError::Failed)?;
      let sink = &mut sinks[at];
      if sink.waiting.len() >= WAITING_MAX {
         return Err(SurfaceError::Failed);
      }
      sink.waiting.push_back(Waiting {
         text,
         expires: now + WAIT,
      });
      BUSY.store(true, Ordering::Release);
      sink.waker.clone()
   };
   waker.wake();
   Ok(json!({ "nonce": nonce }).to_string())
}

/// Has the voice state update Discord last sent go out again, through the send
/// hooks, for each account in a call from this client. Outside a call there is
/// nothing to send.
pub fn resend_voice(args: &str) -> Result<(), SurfaceError> {
   if !serde_json::from_str::<Map<String, Value>>(args).is_ok_and(|args| args.is_empty()) {
      return Err(SurfaceError::Invalid);
   }
   let calls = own_calls();
   let (marked, wakers) = {
      let mut sinks = sinks();
      let marked = mark_voice(&mut sinks, &calls, Instant::now());
      if marked > 0 {
         BUSY.store(true, Ordering::Release);
      }
      let wakers = sinks
         .iter()
         .filter(|sink| sink.voice_due.is_some())
         .map(|sink| sink.waker.clone())
         .collect::<Vec<_>>();
      drop(sinks);
      (marked, wakers)
   };
   for waker in wakers {
      waker.wake();
   }
   if marked < calls.len() {
      return Err(SurfaceError::Failed);
   }
   Ok(())
}

/// The `members-chunk` payload for a `GUILD_MEMBERS_CHUNK`, `None` for one
/// Discord asked for itself.
pub fn chunk(data: &str) -> Option<String> {
   #[derive(Deserialize)]
   struct Chunk<'a> {
      guild_id: String,
      nonce:    Option<String>,
      #[serde(borrow)]
      members:  &'a RawValue,
   }
   let chunk = serde_json::from_str::<Chunk<'_>>(data).ok()?;
   let nonce = chunk.nonce.filter(|nonce| nonce.starts_with(NONCE))?;
   Some(format!(
      "{{\"guild\":{},\"nonce\":{},\"members\":{}}}",
      json!(chunk.guild_id),
      json!(nonce),
      chunk.members.get()
   ))
}

#[cfg(test)]
mod tests {
   use super::*;

   fn sink(now: Instant) -> Sink {
      Sink::new(1, Waker::noop().clone(), now)
   }

   #[test]
   fn frames_read_like_the_web_clients() {
      let (text, guilds) = frame(r#"{"guild":"5","user_ids":["7",8]}"#, "n").unwrap();
      assert_eq!(guilds, [5]);
      assert_eq!(
         serde_json::from_str::<Value>(&text).unwrap(),
         json!({ "op": 8, "d": {
            "guild_id": ["5"], "user_ids": ["7", "8"], "presences": false, "nonce": "n",
         } })
      );
      let (text, _) = frame(r#"{"guilds":["5","6"],"query":"po","limit":500}"#, "n").unwrap();
      let text = serde_json::from_str::<Value>(&text).unwrap();
      assert_eq!(text["d"]["query"], "po");
      assert_eq!(text["d"]["limit"], 100);
   }

   #[test]
   fn a_request_for_nobody_or_everybody_is_refused() {
      for args in [
         r#"{"guild":"5"}"#,
         r#"{"guild":"5","query":""}"#,
         r#"{"user_ids":["7"]}"#,
         r#"{"guild":"x","user_ids":["7"]}"#,
         r#"{"guild":"5","user_ids":["7"],"query":"po"}"#,
      ] {
         assert_eq!(frame(args, "n"), None, "{args}");
      }
      let many = json!({ "guild": "5", "user_ids": vec!["7"; USERS_MAX + 1] });
      assert_eq!(frame(&many.to_string(), "n"), None);
   }

   #[test]
   fn nothing_leaves_before_the_socket_signed_in() {
      let now = Instant::now();
      let mut sink = sink(now);
      sink.waiting.push_back(Waiting {
         text:    "x".to_owned(),
         expires: now + WAIT,
      });
      sink.note(r#"{"op":2,"d":{"token":"t"}}"#, now);
      assert_eq!(sink.turn(now), Turn::Later(SIGN_IN));
      sink.note(r#"{"op":1,"d":null}"#, now);
      assert_eq!(sink.turn(now), Turn::Later(SIGN_IN));
      sink.note(r#"{"op":3,"d":{}}"#, now);
      assert_eq!(sink.turn(now), Turn::Send("x".to_owned()));
      sink.flushing = true;
      assert_eq!(sink.turn(now), Turn::Flush);
      sink.flushing = false;
      assert_eq!(sink.turn(now + WAIT), Turn::Nothing);
   }

   #[test]
   fn frames_wait_for_discords_own_budget() {
      let now = Instant::now();
      let mut sink = sink(now);
      sink.note(r#"{"op":2}"#, now);
      for _ in 1..BUDGET {
         sink.note(r#"{"op":3}"#, now + Duration::from_secs(1));
      }
      sink.waiting.push_back(Waiting {
         text:    "x".to_owned(),
         expires: now + 2 * WAIT,
      });
      let later = now + Duration::from_secs(11);
      assert_eq!(sink.turn(later), Turn::Later(Duration::from_secs(49)));
      assert_eq!(sink.turn(now + WINDOW), Turn::Send("x".to_owned()));
   }

   fn call(user: u64, channel: u64) -> VoiceState {
      VoiceState {
         user,
         channel,
         guild: Some(5),
         this_client: true,
      }
   }

   fn joined(now: Instant, channel: u64) -> Sink {
      let mut sink = sink(now);
      sink.note(r#"{"op":2}"#, now);
      let frame = json!({ "op": 4, "d": {
         "guild_id": "5", "channel_id": channel.to_string(), "self_mute": true, "flags": 2,
      } });
      sink.note(&frame.to_string(), now);
      sink
   }

   #[test]
   fn the_last_voice_state_goes_out_again_once() {
      let now = Instant::now();
      let mut sinks = [joined(now, 6)];
      assert_eq!(sinks[0].turn(now), Turn::Nothing);
      assert_eq!(mark_voice(&mut sinks, &[call(1, 6)], now), 1);
      let Turn::Voice(text) = sinks[0].turn(now) else {
         panic!("no voice state update");
      };
      assert_eq!(
         serde_json::from_str::<Value>(&text).unwrap(),
         json!({ "op": 4, "d": {
            "guild_id": "5", "channel_id": "6", "self_mute": true, "flags": 2,
         } })
      );
      assert_eq!(sinks[0].turn(now + VOICE_WAIT), Turn::Nothing);

      // Discord's own update went out in the meantime, which says it all.
      assert_eq!(mark_voice(&mut sinks, &[call(1, 6)], now), 1);
      sinks[0].note(r#"{"op":4,"d":{"guild_id":"5","channel_id":"6"}}"#, now);
      assert_eq!(sinks[0].turn(now), Turn::Nothing);

      sinks[0].note(r#"{"op":4,"d":{"guild_id":null,"channel_id":null}}"#, now);
      assert_eq!(mark_voice(&mut sinks, &[call(1, 6)], now), 0);
   }

   #[test]
   fn a_channel_switch_on_its_way_is_kept() {
      let now = Instant::now();
      let mut sinks = [joined(now, 7)];
      // The client still names the channel before.
      assert_eq!(mark_voice(&mut sinks, &[call(1, 6)], now), 1);
      let Turn::Voice(text) = sinks[0].turn(now) else {
         panic!("no voice state update");
      };
      assert!(text.contains(r#""channel_id":"7""#), "{text}");

      // So is a join, next to an account that is in no call.
      let mut two = [joined(now, 7), sink(now)];
      assert_eq!(mark_voice(&mut two, &[], now), 1);
      recheck_voice(&mut two, &[], now);
      assert!(matches!(two[0].turn(now), Turn::Voice(_)));
      assert_eq!(two[1].turn(now), Turn::Nothing);
   }

   #[test]
   fn a_call_that_ended_while_waiting_is_not_joined_again() {
      let now = Instant::now();
      let mut sinks = [joined(now, 6)];
      let now = now + VOICE_ANSWER;
      assert_eq!(mark_voice(&mut sinks, &[call(1, 6)], now), 1);
      recheck_voice(&mut sinks, &[call(1, 7)], now);
      let Turn::Voice(text) = sinks[0].turn(now) else {
         panic!("no voice state update");
      };
      assert!(text.contains(r#""channel_id":"7""#), "{text}");
      recheck_voice(&mut sinks, &[], now);
      assert_eq!(sinks[0].turn(now), Turn::Nothing);
   }

   #[test]
   fn a_voice_state_never_moves_an_account() {
      let now = Instant::now();
      // Moved by someone else.
      let mut one = [joined(now, 6)];
      let mut two = [joined(now, 6), joined(now, 8)];
      let mut same = [joined(now, 6), joined(now, 6)];
      assert_eq!(mark_voice(&mut same, &[call(1, 6)], now), 0);
      let now = now + VOICE_ANSWER;
      assert_eq!(mark_voice(&mut one, &[call(1, 7)], now), 1);
      let Turn::Voice(text) = one[0].turn(now) else {
         panic!("no voice state update");
      };
      assert!(text.contains(r#""channel_id":"7""#), "{text}");

      // With two accounts, only the one still in its channel.
      assert_eq!(mark_voice(&mut two, &[call(1, 8)], now), 1);
      assert_eq!(two[0].turn(now), Turn::Nothing);
      assert!(matches!(two[1].turn(now), Turn::Voice(_)));

      // One of the two was put out, and nothing tells which.
      assert_eq!(mark_voice(&mut same, &[call(1, 6)], now), 0);
   }

   #[test]
   fn the_account_in_the_server_is_asked() {
      let now = Instant::now();
      let mut sinks = [sink(now), sink(now), sink(now)];
      assert_eq!(pick(&sinks, &[5], now), None);
      for sink in &mut sinks[..2] {
         sink.note(r#"{"op":2}"#, now);
      }
      sinks[0].note(r#"{"op":37,"d":{"subscriptions":{"5":{}}}}"#, now);
      sinks[1].note(r#"{"op":14,"d":{"guild_id":"6"}}"#, now + Duration::from_secs(1));
      assert_eq!(pick(&sinks, &[5], now), Some(0));
      assert_eq!(pick(&sinks, &[6], now), Some(1));
      assert_eq!(pick(&sinks, &[7], now), Some(1));
   }

   #[test]
   fn a_renewal_holds_one_identify_back() {
      let now = Instant::now();
      let mut sink = sink(now);
      sink.note(r#"{"op":2,"d":{"token":"MTIz.a.b"}}"#, now);
      assert_eq!(sink.account, Some(123));
      assert!(!sink.takes(r#"{"op":2,"d":{"token":"MTIz.a.b"}}"#, now));
      sink.renewing = Some(now + RENEWAL);
      assert!(!sink.takes(r#"{"op":1,"d":5}"#, now));
      assert!(sink.takes(r#"{"op":2,"d":{"token":"MTIz.a.b"}}"#, now));
      assert!(sink.signed_in.is_none());
      assert!(!sink.takes(r#"{"op":2,"d":{"token":"MTIz.a.b"}}"#, now));
      sink.renewing = Some(now + RENEWAL);
      assert!(!sink.takes(r#"{"op":2,"d":{}}"#, now + RENEWAL));
   }

   #[test]
   fn the_account_in_front_is_renewed() {
      let now = Instant::now();
      let signed = |at, account| {
         let mut sink = Sink::new(at, Waker::noop().clone(), now);
         sink.signed_in = Some(now);
         sink.account = account;
         sink
      };
      let two = [signed(1, Some(5)), signed(2, Some(6))];
      assert_eq!(socket_of(&two, Some(6)), Some(2));
      assert_eq!(socket_of(&two, Some(7)), None);
      assert_eq!(socket_of(&two, None), None);
      assert_eq!(socket_of(&[signed(3, None)], Some(6)), Some(3));
      assert_eq!(socket_of(&two[..1], Some(6)), None);
      assert_eq!(socket_of(&[sink(now)], Some(6)), None);
   }

   #[test]
   fn a_frame_the_server_closes_on_is_refused() {
      let ids = |count: u64| {
         (0..count)
            .map(|at| (1_400_000_000_000_000_000 + at).to_string())
            .collect::<Vec<_>>()
      };
      let ask = |guilds, users| {
         let args = json!({ "guilds": ids(guilds), "user_ids": ids(users) });
         frame(&args.to_string(), "n")
      };
      assert!(ask(1, 100).is_some());
      assert!(ask(100, 1).is_some());
      assert_eq!(ask(100, 100), None);
   }

   #[test]
   fn each_gateway_is_woken_at_its_own_time() {
      struct Tell(&'static str, Sender<&'static str>);
      impl std::task::Wake for Tell {
         fn wake(self: std::sync::Arc<Self>) {
            let _ = self.1.send(self.0);
         }
      }
      let (woken, told) = mpsc::channel();
      let waker = |name| Waker::from(std::sync::Arc::new(Tell(name, woken.clone())));
      let (first, second) = (waker("first"), waker("second"));
      let (timer, asked) = mpsc::channel();
      let now = Instant::now();
      let far = now + Duration::from_secs(600);
      for (at, waker) in [(far, &first), (now, &second), (now, &first)] {
         timer.send((at, waker.clone())).unwrap();
      }
      let worker = thread::spawn(move || wake_each(&asked));
      let mut names = [(); 2].map(|()| told.recv_timeout(Duration::from_secs(30)).unwrap());
      names.sort_unstable();
      assert_eq!(names, ["first", "second"]);
      drop(timer);
      worker.join().unwrap();
   }

   #[test]
   fn only_our_chunks_are_told() {
      let ours = r#"{"guild_id":"5","nonce":"cindercord-3","members":[{"nick":"a"}]}"#;
      assert_eq!(
         chunk(ours).unwrap(),
         r#"{"guild":"5","nonce":"cindercord-3","members":[{"nick":"a"}]}"#
      );
      assert_eq!(chunk(r#"{"guild_id":"5","members":[]}"#), None);
      assert_eq!(chunk(r#"{"guild_id":"5","nonce":"9","members":[]}"#), None);
   }
}
