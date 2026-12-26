//! What kind of message the send hooks are asked about, from the request that
//! carries it, for the `composer` surface's `sending`.

use std::sync::{
   Mutex,
   MutexGuard,
   PoisonError,
   atomic::{
      AtomicU64,
      Ordering,
   },
};

use serde_json::{
   Value,
   json,
};

/// The flag of a voice message.
const VOICE: u64 = 1 << 13;
/// The type of a reference that forwards its message.
const FORWARD: u64 = 1;

/// The messages hooks run for, the newest last.
static SENDING: Mutex<Vec<(u64, String)>> = Mutex::new(Vec::new());

fn sending() -> MutexGuard<'static, Vec<(u64, String)>> {
   SENDING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Says what `body` sends until dropped.
#[must_use]
pub struct Sending(u64);

impl Sending {
   pub fn new(body: &Value) -> Self {
      static NEXT: AtomicU64 = AtomicU64::new(0);
      let id = NEXT.fetch_add(1, Ordering::Relaxed);
      sending().push((id, described(body).to_string()));
      Self(id)
   }
}

impl Drop for Sending {
   fn drop(&mut self) {
      sending().retain(|(id, _)| *id != self.0);
   }
}

/// What the message hooks run for now is, as JSON, none outside of a hook.
#[must_use]
pub fn now() -> Option<String> {
   sending().last().map(|(_, described)| described.clone())
}

fn described(body: &Value) -> Value {
   let count = |key: &str| body[key].as_array().map_or(0, Vec::len);
   let reference = &body["message_reference"];
   let forward = reference["type"].as_u64() == Some(FORWARD);
   json!({
      "files": count("attachments"),
      "stickers": count("sticker_ids"),
      "voice": body["flags"].as_u64().unwrap_or(0) & VOICE != 0,
      "forward": forward,
      "reply": reference.is_object() && !forward,
      "poll": body["poll"].is_object(),
   })
}

#[test]
fn a_body_says_what_it_sends() {
   let voice = json!({ "content": "", "flags": 8192, "attachments": [{ "id": "0" }] });
   let voice = described(&voice);
   assert_eq!((&voice["voice"], &voice["files"]), (&json!(true), &json!(1)));
   let forward = described(&json!({ "message_reference": { "type": 1, "message_id": "2" } }));
   assert_eq!((&forward["forward"], &forward["reply"]), (&json!(true), &json!(false)));
   let reply = described(&json!({ "content": "a", "message_reference": { "message_id": "2" } }));
   assert_eq!((&reply["forward"], &reply["reply"]), (&json!(false), &json!(true)));
}
