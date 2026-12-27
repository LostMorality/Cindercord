//! The reply a click opened without a ping.
//!
//! Discord opens every reply with its ping on. The host asks about it where it
//! can, and elsewhere this takes the ping off the message as it goes out.

use std::cell::RefCell;

use sunbird::plugin::{
   discord::{
      Interceptor,
      Method,
      Route,
   },
   discord_write::intercept_requests,
   entities::Body,
   host::now,
   json::Value,
   log::{
      Level,
      write,
   },
   surfaces::{
      Listener,
      listen,
   },
};
use sunbird_sdk::{
   Api,
   ComposerKind,
   Surface,
};

use crate::sunbird;

/// How long Discord may take to open a reply.
const OPENING_MS: u64 = 5_000;
/// How long after its reply closed a message can still go out as that reply.
const SENDING_MS: u64 = 5_000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
   OpeningSince(u64),
   Open,
   ClosedAt(u64),
}

struct Muted {
   message:   u64,
   stage:     Stage,
   /// It opened with its ping off, which the box shows and switches, so it
   /// goes out as it stands.
   shown:     bool,
   _hook:     Interceptor,
   _listener: Option<Listener>,
   _opening:  Option<Listener>,
}

thread_local! {
   static MUTED: RefCell<Option<Muted>> = const { RefCell::new(None) };
}

/// Keeps the reply about to open on `message` from pinging.
pub fn mute(hook: u32, drafts: u32, message: u64) {
   let kind = ComposerKind::DraftChanged.name();
   let listener = listen(drafts, Surface::Composer.name(), kind, "null")
      .inspect_err(|err| write(Level::Info, &format!("no open replies: {}", err.name())))
      .ok();
   let opening = listen(
      drafts,
      Surface::Composer.name(),
      ComposerKind::Reply.name(),
      "null",
   )
   .ok();
   MUTED.set(Some(Muted {
      message,
      stage: Stage::OpeningSince(now()),
      shown: false,
      _hook: intercept_requests(hook, &Route {
         method:   Some(Method::Post),
         endpoint: Api::Messages.into(),
      }),
      _listener: listener,
      _opening: opening,
   }));
}

/// Answers whether the reply that is opening pings.
pub fn opening(reply: &str) -> Option<String> {
   let message = Value::parse(reply)?.get("message")?.unsigned()?;
   MUTED.with_borrow_mut(|muted| {
      let muted = muted.as_mut().filter(|muted| {
         muted.message == message && matches!(muted.stage, Stage::OpeningSince(_))
      })?;
      muted.shown = true;
      Some(r#"{"mention":false}"#.to_owned())
   })
}

/// A reply opened on `message` with its ping.
pub fn unmute(message: u64) {
   MUTED.with_borrow_mut(|muted| _ = muted.take_if(|muted| muted.message == message));
}

/// Follows the reply through the changes of the message box.
pub fn draft_changed(draft: &str) {
   let answered =
      Value::parse(draft).and_then(|draft| draft.get("reply")?.get("message")?.unsigned());
   MUTED.with_borrow_mut(|held| {
      let Some(muted) = held else {
         return;
      };
      let same = answered == Some(muted.message);
      match muted.stage {
         Stage::OpeningSince(_) if same => muted.stage = Stage::Open,
         // It never opened, so the next reply there is one opened by hand.
         Stage::OpeningSince(at) if now().saturating_sub(at) > OPENING_MS => *held = None,
         Stage::Open if !same => muted.stage = Stage::ClosedAt(now()),
         // Opened again by hand, or long gone.
         Stage::ClosedAt(at) if same || now().saturating_sub(at) > SENDING_MS => *held = None,
         _ => {},
      }
   });
}

pub fn outgoing(body: &Body) {
   MUTED.with_borrow(|muted| {
      let Some(muted) = muted else {
         return;
      };
      if muted.shown || matches!(muted.stage, Stage::ClosedAt(at) if now().saturating_sub(at) > SENDING_MS) {
         return;
      }
      for message in body.messages() {
         if message.reply_to() == Some(muted.message) && message.reply_ping() {
            let _ = message.set_reply_ping(false);
         }
      }
   });
}
