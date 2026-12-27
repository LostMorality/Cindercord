//! What a send hook isn't told of the message it sees: the reply it goes out
//! as, and whether files go with it.

use std::{
   cell::RefCell,
   collections::HashSet,
};

use sunbird_sdk::{
   Api,
   ComposerKind,
   ComposerOp,
   Surface,
};

use crate::{
   Hook,
   sunbird::plugin::{
      discord::{
         Interceptor,
         Method,
         Route,
      },
      discord_write::intercept_requests,
      json::Value,
      surfaces::{
         Listener,
         call,
         listen,
      },
   },
};

pub struct Watch {
   _listeners: Vec<Listener>,
   _uploads:   Interceptor,
}

thread_local! {
   /// Channels whose message box last had its text under an open reply.
   static REPLIES: RefCell<HashSet<u64>> = RefCell::default();
   /// Channels files were uploaded to since their last message.
   static UPLOADED: RefCell<HashSet<u64>> = RefCell::default();
}

pub fn watch() -> Watch {
   let listen = |kind: ComposerKind| {
      listen(
         Hook::Composer.into(),
         Surface::Composer.name(),
         kind.name(),
         "null",
      )
      .ok()
   };
   Watch {
      _listeners: [ComposerKind::DraftChanged, ComposerKind::Key]
         .into_iter()
         .filter_map(listen)
         .collect(),
      _uploads:   intercept_requests(Hook::Upload.into(), &Route {
         method:   Some(Method::Post),
         endpoint: Api::Attachments.into(),
      }),
   }
}

/// What the message being sent is, past its text.
pub struct Sending {
   /// A reply or a forward, which stands on its own.
   pub alone: bool,
   /// Files or stickers, which go out without the text.
   pub extra: bool,
}

/// What the host says of the message the send hook is asked about, `None`
/// where it doesn't tell.
pub fn sending() -> Option<Sending> {
   let answer = call(Surface::Composer.name(), ComposerOp::Sending.name(), "{}").ok()?;
   let sent = Value::parse(&answer)?;
   let some = |key: &str| {
      sent
         .get(key)
         .and_then(|count| count.unsigned())
         .is_some_and(|count| count > 0)
   };
   let is = |key: &str| sent.get(key).and_then(|flag| flag.boolean()) == Some(true);
   sent.get("files")?.unsigned()?;
   Some(Sending {
      alone: is("reply") || is("forward"),
      extra: some("files") || some("stickers"),
   })
}

/// Takes in a draft as the composer tells it. An emptied box keeps what it
/// last had, which a send that just emptied it still asks for.
pub fn drafted(json: &str) {
   let read = || {
      let draft = Value::parse(json)?;
      if draft.get("text")?.text()?.trim().is_empty() {
         return None;
      }
      let replies = draft
         .get("reply")
         .is_some_and(|reply| reply.get("message").is_some());
      Some((draft.get("channel")?.unsigned()?, replies))
   };
   if let Some((channel, replies)) = read() {
      REPLIES.with_borrow_mut(|known| {
         if replies {
            known.insert(channel)
         } else {
            known.remove(&channel)
         }
      });
   }
}

/// Reads the draft as Enter is pressed, since a reply can open or close
/// without the text changing.
pub fn key_pressed(payload: &str) {
   let enter = Value::parse(payload)
      .and_then(|key| key.get("key")?.text())
      .is_some_and(|key| key == "enter");
   if enter && let Ok(draft) = call(Surface::Composer.name(), ComposerOp::GetDraft.name(), "{}") {
      drafted(&draft);
   }
}

pub fn take_reply(channel: u64) -> bool {
   REPLIES.with_borrow_mut(|replies| replies.remove(&channel))
}

pub fn uploaded(channel: u64) {
   UPLOADED.with_borrow_mut(|uploaded| uploaded.insert(channel));
}

pub fn take_upload(channel: u64) -> bool {
   UPLOADED.with_borrow_mut(|uploaded| uploaded.remove(&channel))
}

pub fn has_upload(channel: u64) -> bool {
   UPLOADED.with_borrow(|uploaded| uploaded.contains(&channel))
}
