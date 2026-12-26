//! What a send hook isn't told of the message it sees: the reply it goes out
//! as, and whether files go with it.

use std::{
   cell::RefCell,
   collections::{
      HashMap,
      HashSet,
   },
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

/// The message an open reply answers.
#[derive(Clone, Copy)]
pub struct Reply {
   pub message: u64,
   pub author:  u64,
}

pub struct Watch {
   _listeners: Vec<Listener>,
   _uploads:   Interceptor,
}

thread_local! {
   /// The reply open over the last text of each channel's message box.
   static REPLIES: RefCell<HashMap<u64, Reply>> = RefCell::default();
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

/// Takes in a draft as the composer tells it. An emptied box keeps what it
/// last had, which a send that just emptied it still asks for.
pub fn drafted(json: &str) {
   let read = || {
      let draft = Value::parse(json)?;
      if draft.get("text")?.text()?.trim().is_empty() {
         return None;
      }
      let reply = draft.get("reply").and_then(|reply| {
         Some(Reply {
            message: reply.get("message")?.unsigned()?,
            author:  reply.get("author")?.unsigned()?,
         })
      });
      Some((draft.get("channel")?.unsigned()?, reply))
   };
   if let Some((channel, reply)) = read() {
      REPLIES.with_borrow_mut(|replies| {
         match reply {
            Some(reply) => replies.insert(channel, reply),
            None => replies.remove(&channel),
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

pub fn take_reply(channel: u64) -> Option<Reply> {
   REPLIES.with_borrow_mut(|replies| replies.remove(&channel))
}

pub fn uploaded(channel: u64) {
   UPLOADED.with_borrow_mut(|uploaded| uploaded.insert(channel));
}

pub fn take_upload(channel: u64) -> bool {
   UPLOADED.with_borrow_mut(|uploaded| uploaded.remove(&channel))
}
