//! `phoenix.messages.runSendHooks(text, channelId?, afterOwn?, inRequest?)`:
//! the `onSend` hooks, then the wasm send hooks, run over a message a plugin
//! sends later itself.
//!
//! The Equicord translator's shim needs it: an Equicord send listener may
//! answer with a promise, which the synchronous send hook cannot wait for, so
//! the shim may post the message through the API once the promise settles. Without this the other plugins' send hooks (the ones the
//! cancel kept from running) would never see that message.

use std::cell::Cell;

use phoenix_runtime::js::Registry;
use rquickjs::{
   CatchResultExt,
   Ctx,
   Exception,
   Value,
};

use crate::js::ui::send_context;

/// How deep `runSendHooks` may nest inside itself on one thread: a hook that
/// calls it from inside a hook gets this many levels, then a `RangeError`,
/// before the native stack under the nested engine calls runs out.
const MAX_DEPTH: u32 = 2;

thread_local! {
   static DEPTH: Cell<u32> = const { Cell::new(0) };
}

/// One level of `runSendHooks` on this thread, given back when dropped.
struct Level;

impl Level {
   fn enter() -> Option<Self> {
      DEPTH.with(|depth| {
         (depth.get() < MAX_DEPTH).then(|| {
            depth.set(depth.get() + 1);
            Self
         })
      })
   }
}

impl Drop for Level {
   fn drop(&mut self) {
      DEPTH.with(|depth| depth.set(depth.get().saturating_sub(1)));
   }
}

/// Runs the `onSend` hooks on `text` as a send from the message box would:
/// every one, or with `after_own` only those registered after `plugin`'s last
/// one (the ones its own cancelled send kept from running), and then the wasm
/// send hooks, which every send passes. With `in_request` the text replaces
/// that of a send whose request is still on its way, so the hooks may hold
/// that request like a send from the message box. The text to send, or
/// `false` when a hook cancels it or one that must not be skipped fails.
pub fn run_send_hooks<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   text: String,
   channel_id: Option<&str>,
   after_own: bool,
   in_request: bool,
) -> rquickjs::Result<Value<'js>> {
   let Some(_level) = Level::enter() else {
      return Err(Exception::throw_range(
         ctx,
         "runSendHooks called itself too deeply",
      ));
   };
   let interceptors = ctx
      .userdata::<Registry<'js>>()
      .ok_or_else(|| Exception::throw_internal(ctx, "no registry"))?
      .interceptors
      .borrow()
      .iter()
      .map(|(_, owner, function, required)| (owner.clone(), function.clone(), *required))
      .collect::<Vec<_>>();
   let start = if after_own {
      interceptors
         .iter()
         .rposition(|(owner, ..)| owner == plugin)
         .map_or(0, |at| at + 1)
   } else {
      0
   };
   let argument = send_context(ctx, channel_id.unwrap_or_default())?;
   if channel_id.is_none() {
      argument.set("channelId", Value::new_null(ctx.clone()))?;
   }
   // Otherwise the caller posts the result through the API, which request hooks never see, so
   // a hook must not count on rewriting that request later.
   if !in_request {
      argument.set("fromPlugin", true)?;
   }
   let mut value = text;
   for (owner, function, required) in interceptors.into_iter().skip(start) {
      // The hooks share the budget of the plugin call that asked for them: a fresh budget per
      // hook would let a loop around runSendHooks dodge the hang watchdog for good.
      match function
         .call::<_, Value<'js>>((value.clone(), argument.clone()))
         .catch(ctx)
      {
         Ok(result) if result.as_bool() == Some(false) => {
            return Ok(Value::new_bool(ctx.clone(), false));
         },
         // Nothing waits here, so what the hook means to do is not known.
         Ok(result) if required && result.is_promise() => {
            log::error!("[{owner}] onSend: a hook with cancelOnError returned a promise");
            return Ok(Value::new_bool(ctx.clone(), false));
         },
         Ok(result) => {
            if let Some(text) = result.as_string().and_then(|text| text.to_string().ok()) {
               value = text;
            }
         },
         Err(err) => {
            log::error!("[{owner}] onSend: {err}");
            if required {
               return Ok(Value::new_bool(ctx.clone(), false));
            }
         },
      }
   }
   vetted(value, channel_id, phoenix_runtime::wasm_on_send).map_or_else(
      || Ok(Value::new_bool(ctx.clone(), false)),
      |value| rquickjs::String::from_str(ctx.clone(), &value).map(rquickjs::String::into_value),
   )
}

/// `text` after the wasm send hooks `wasm`, as every send from the message box
/// passes them, or `None` when one drops it.
fn vetted(
   text: String,
   channel_id: Option<&str>,
   wasm: impl FnOnce(String, Option<&str>) -> Option<String>,
) -> Option<String> {
   wasm(text, channel_id)
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn the_wasm_hooks_vet_what_goes_out() {
      let seen = std::cell::RefCell::new(Vec::new());
      let wasm = |text: String, channel: Option<&str>| {
         seen.borrow_mut().push((text.clone(), channel.map(str::to_owned)));
         (text != "drop me").then(|| format!("{text}!"))
      };
      assert_eq!(vetted("hi".to_owned(), Some("5"), wasm).as_deref(), Some("hi!"));
      assert_eq!(vetted("drop me".to_owned(), None, wasm), None);
      assert_eq!(seen.into_inner(), [
         ("hi".to_owned(), Some("5".to_owned())),
         ("drop me".to_owned(), None)
      ]);
   }

   #[test]
   fn levels_stop_at_the_limit_and_come_back() {
      let first = Level::enter().expect("first level");
      let second = Level::enter().expect("second level");
      assert!(Level::enter().is_none());
      drop(second);
      assert!(Level::enter().is_some());
      drop(first);
   }
}
