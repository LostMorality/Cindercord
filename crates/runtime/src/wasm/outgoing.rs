//! `gateway-send`: wasm hooks on the frames the client sends to the gateway,
//! which [`crate::gateway::observe_send`] runs after the JS ones.
//!
//! Identify (2) and resume (6) carry the session's token, so no hook ever sees
//! them.

use std::{
   cell::Cell,
   sync::{
      Mutex,
      MutexGuard,
      PoisonError,
      Weak,
      atomic::{
         AtomicUsize,
         Ordering,
      },
   },
};

use serde_json::Value as Json;
use wasmtime::component::Resource;

use crate::{
   gateway::{
      BLOCKED_SEND_OPS,
      SendAction,
   },
   wasm::{
      Guest,
      bindings::{
         exports::sunbird::plugin::gateway_send_handler::FrameVerdict,
         sunbird::plugin::gateway_send,
      },
      imports::next_id,
      session::Session,
   },
};

struct Hooked {
   id:      u64,
   session: Weak<Session>,
   tag:     u32,
   op:      u32,
}

static HOOKS: Mutex<Vec<Hooked>> = Mutex::new(Vec::new());
/// How many hooks [`HOOKS`] holds, so frames nobody hooks cost one load.
static COUNT: AtomicUsize = AtomicUsize::new(0);

thread_local! {
   /// Set while this thread runs hooks, so a frame a hook sends passes as is.
   static RUNNING: Cell<bool> = const { Cell::new(false) };
}

fn hooks() -> MutexGuard<'static, Vec<Hooked>> {
   HOOKS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A registration, which its `Drop` takes out.
pub struct FrameHook {
   id: u64,
}

impl Drop for FrameHook {
   fn drop(&mut self) {
      let mut hooks = hooks();
      hooks.retain(|hook| hook.id != self.id);
      COUNT.store(hooks.len(), Ordering::Release);
   }
}

impl gateway_send::Host for Guest {
   fn hook_frames(&mut self, tag: u32, op: u32) -> Result<Resource<FrameHook>, String> {
      if BLOCKED_SEND_OPS.contains(&op) {
         return Err(format!("op {op} carries the session's token"));
      }
      let id = next_id();
      {
         let mut hooks = hooks();
         hooks.push(Hooked {
            id,
            session: self.session.clone(),
            tag,
            op,
         });
         COUNT.store(hooks.len(), Ordering::Release);
      }
      // A failed push drops the hook, which unregisters it.
      self.table.push(FrameHook { id }).map_err(|err| err.to_string())
   }
}

impl gateway_send::HostFrameHook for Guest {
   fn drop(&mut self, hook: Resource<FrameHook>) -> wasmtime::Result<()> {
      self.table.delete(hook)?;
      Ok(())
   }
}

/// Whether any wasm plugin hooks outgoing frames.
#[must_use]
pub fn any() -> bool {
   COUNT.load(Ordering::Acquire) != 0
}

/// Clears [`RUNNING`] however the hooks end.
struct Running;

impl Running {
   fn enter() -> Option<Self> {
      if RUNNING.get() {
         return None;
      }
      RUNNING.set(true);
      Some(Self)
   }
}

impl Drop for Running {
   fn drop(&mut self) {
      RUNNING.set(false);
   }
}

#[derive(serde::Deserialize)]
struct Op {
   op: u32,
}

/// What the wasm hooks on its opcode do to `frame`, a whole gateway frame as
/// the client sends it.
#[must_use]
pub fn on_frame(frame: &str) -> SendAction {
   if !any() {
      return SendAction::Pass;
   }
   let Ok(Op { op }) = serde_json::from_str::<Op>(frame) else {
      return SendAction::Pass;
   };
   if BLOCKED_SEND_OPS.contains(&op) {
      return SendAction::Pass;
   }
   let matched = hooks()
      .iter()
      .filter(|hook| hook.op == op)
      .map(|hook| (hook.session.clone(), hook.tag))
      .collect::<Vec<_>>();
   if matched.is_empty() {
      return SendAction::Pass;
   }
   let Some(_running) = Running::enter() else {
      return SendAction::Pass;
   };
   let Ok(mut parsed) = serde_json::from_str::<Json>(frame) else {
      return SendAction::Pass;
   };
   let Some(object) = parsed.as_object_mut() else {
      return SendAction::Pass;
   };
   let mut data = object.get("d").map_or_else(|| "null".to_owned(), Json::to_string);
   let mut replaced = None;
   for (session, tag) in matched {
      let Some(session) = session.upgrade() else {
         continue;
      };
      let input = data.clone();
      let verdict = session.blocking(async |accessor, exports| {
         let Some(handler) = exports.gateway_send.as_ref() else {
            return Ok(FrameVerdict::Keep);
         };
         handler.call_on_frame(accessor, tag, op, input).await
      });
      match verdict {
         Some(FrameVerdict::Drop) => return SendAction::Drop,
         Some(FrameVerdict::Replace(json)) => {
            match serde_json::from_str::<Json>(&json) {
               Ok(value) => {
                  data = json;
                  replaced = Some(value);
               },
               Err(err) => {
                  log::warn!(
                     "[{}] gateway frame {op}: kept, the replacement is no JSON: {err}",
                     session.shared.name
                  );
               },
            }
         },
         Some(FrameVerdict::Keep) | None => {},
      }
   }
   let Some(value) = replaced else {
      return SendAction::Pass;
   };
   object.insert("d".to_owned(), value);
   serde_json::to_string(&parsed).map_or(SendAction::Pass, SendAction::Replace)
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn unhooked_frames_pass() {
      assert_eq!(on_frame(r#"{"op":3,"d":{"status":"online"}}"#), SendAction::Pass);
      assert_eq!(on_frame("not json"), SendAction::Pass);
   }

   #[test]
   fn token_ops_stay_unhookable() {
      assert_eq!(on_frame(r#"{"op":2,"d":{"token":"x"}}"#), SendAction::Pass);
   }

   #[test]
   fn reentry_is_refused() {
      let first = Running::enter();
      assert!(first.is_some());
      assert!(Running::enter().is_none());
      drop(first);
      assert!(Running::enter().is_some());
   }
}
