//! The `presence` surface (B10): what Discord says about this client. Needs
//! `hooks`. See `work/w2-contract.md` for its operations and events.
//!
//! Hooked here: the `identify` filter, over the frame that signs the gateway
//! in, and `set-super-properties`, over the `X-Super-Properties` of API
//! requests. `request-members` goes out through [`crate::gateway_requests`]
//! and its answers come as `members-chunk`. `set-voice-state` has the voice
//! state Discord sent last go out there again. The operations that would say
//! something about the account (`set-activity`, `send-presence`) stay refused,
//! since Discord would go on from its own state. Plugins change op 3 and 4
//! frames through `gateway-send` instead, and `publish_presence` has Discord
//! send its presence again.

use std::{
   sync::{
      Mutex,
      MutexGuard,
      PoisonError,
      atomic::{
         AtomicBool,
         AtomicUsize,
         Ordering,
      },
   },
   time::{
      Duration,
      Instant,
   },
};

use base64::{
   Engine as _,
   engine::general_purpose::STANDARD,
};
use phoenix_runtime::{
   Surface,
   SurfaceCall,
   SurfaceError,
   SurfaceListener,
   gateway,
};
use serde::Deserialize;
use serde_json::{
   Map,
   Value,
   value::RawValue,
};

use crate::surfaces::{
   self,
   unhooked,
};

const IDENTIFY: &str = "identify";
const IDENTIFY_OP: u32 = 2;
const IDLE_RETURN: &str = "idle-return";
const CHUNK: &str = "members-chunk";
const CHUNK_EVENT: &str = "GUILD_MEMBERS_CHUNK";
/// The header [`super_properties`] rewrites, as `http` keeps its name.
pub const SUPER_PROPERTIES: &str = "x-super-properties";
/// How long the override of a plugin without an `identify` listener lasts,
/// since nothing says when such a plugin stops.
const LOOSE: Duration = Duration::from_secs(60);

static IDENTIFY_LISTENERS: AtomicUsize = AtomicUsize::new(0);
static IDLE_LISTENERS: AtomicUsize = AtomicUsize::new(0);
/// Held while the watch on Discord's own event starts or stops with them.
static CHUNK_LISTENERS: Mutex<usize> = Mutex::new(0);
/// Whether an identify left since Discord started, which a plugin turned on
/// later can't have changed.
static IDENTIFIED: AtomicBool = AtomicBool::new(false);
static OVERRIDES: Mutex<Vec<Override>> = Mutex::new(Vec::new());
/// Whether [`OVERRIDES`] holds any, so requests without one cost a load.
static OVERRIDDEN: AtomicBool = AtomicBool::new(false);

/// What a plugin's `set-super-properties` asked for.
struct Override {
   plugin:     String,
   /// `null` takes a property out.
   properties: Map<String, Value>,
   /// Whether `properties` are all the header says, not changes to it.
   replace:    bool,
   until:      Option<Instant>,
}

#[derive(Deserialize)]
struct SuperArgs {
   properties: Option<Map<String, Value>>,
   #[serde(default)]
   replace:    bool,
}

#[derive(Deserialize)]
struct Frame<'a> {
   op: u32,
   #[serde(borrow)]
   d:  Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct Identify<'a> {
   #[serde(borrow)]
   properties: &'a RawValue,
}

fn overrides() -> MutexGuard<'static, Vec<Override>> {
   OVERRIDES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs `call`, answering JSON.
pub fn call(call: &SurfaceCall<'_>) -> Result<String, SurfaceError> {
   match call.op {
      "set-super-properties" if crate::discord::hooked() => {
         let args =
            serde_json::from_str::<SuperArgs>(call.args).map_err(|_| SurfaceError::Invalid)?;
         let until = (!listening(call.plugin)).then(|| Instant::now() + LOOSE);
         set_override(&mut overrides(), call.plugin, args, until);
         Ok("null".to_owned())
      },
      "identified" if crate::gateway_send::hooked() => {
         Ok(IDENTIFIED.load(Ordering::Acquire).to_string())
      },
      "request-members" if crate::gateway_requests::hooked() => {
         crate::gateway_requests::request_members(call.args)
      },
      "set-voice-state" if crate::gateway_requests::hooked() => {
         crate::gateway_requests::resend_voice(call.args).map(|()| "null".to_owned())
      },
      "reconnect" if crate::gateway_requests::hooked() => {
         Ok(crate::gateway_requests::renew().to_string())
      },
      "exit-idle" if crate::idle_timeout::ready() => {
         crate::idle_timeout::exit_idle();
         Ok("null".to_owned())
      },
      op => Err(unhooked(Surface::Presence, op)),
   }
}

/// Whether a plugin keeps Discord idle when the user comes back.
#[cfg(windows)]
pub fn keeps_idle() -> bool {
   IDLE_LISTENERS.load(Ordering::Acquire) != 0
}

/// Tells the plugins that the user is back, off Discord's input watcher.
#[cfg(windows)]
pub fn came_back() {
   std::thread::spawn(|| surfaces::emit(Surface::Presence, IDLE_RETURN, "{}"));
}

/// Tells the plugins about an answer to a request of theirs.
fn chunk_came(data: &str) {
   if let Some(payload) = crate::gateway_requests::chunk(data) {
      surfaces::emit(Surface::Presence, CHUNK, &payload);
   }
}

/// Whether `plugin` holds an `identify` listener.
fn listening(plugin: &str) -> bool {
   surfaces::of(Surface::Presence, IDENTIFY)
      .iter()
      .any(|listener| listener.plugin == plugin)
}

fn set_override(kept: &mut Vec<Override>, plugin: &str, args: SuperArgs, until: Option<Instant>) {
   kept.retain(|held| held.plugin != plugin);
   if let Some(properties) = args.properties {
      kept.push(Override {
         plugin: plugin.to_owned(),
         properties,
         replace: args.replace,
         until,
      });
   }
   OVERRIDDEN.store(!kept.is_empty(), Ordering::Release);
}

/// Starts `listener`'s events, refusing kinds this build does not hook.
pub fn listened(listener: &SurfaceListener) -> Result<(), SurfaceError> {
   if listener.kind == IDLE_RETURN && crate::idle_timeout::ready() {
      IDLE_LISTENERS.fetch_add(1, Ordering::AcqRel);
      return Ok(());
   }
   if listener.kind == CHUNK && crate::gateway_requests::hooked() {
      let mut listeners = CHUNK_LISTENERS.lock().unwrap_or_else(PoisonError::into_inner);
      if *listeners == 0 && !gateway::host_watch(CHUNK_EVENT, chunk_came) {
         return Err(unhooked(Surface::Presence, &listener.kind));
      }
      *listeners += 1;
      drop(listeners);
      return Ok(());
   }
   if listener.kind != IDENTIFY || !crate::gateway_send::hooked() {
      return Err(unhooked(Surface::Presence, &listener.kind));
   }
   IDENTIFY_LISTENERS.fetch_add(1, Ordering::AcqRel);
   Ok(())
}

/// Stops what [`listened`] started, and the plugin's override with its last
/// listener: a reloaded plugin may listen again before its old listener goes.
pub fn unlistened(listener: &SurfaceListener) {
   if listener.kind == IDLE_RETURN {
      IDLE_LISTENERS.fetch_sub(1, Ordering::AcqRel);
      return;
   }
   if listener.kind == CHUNK {
      let mut listeners = CHUNK_LISTENERS.lock().unwrap_or_else(PoisonError::into_inner);
      *listeners = listeners.saturating_sub(1);
      if *listeners == 0 {
         gateway::host_unwatch(CHUNK_EVENT);
      }
      drop(listeners);
      return;
   }
   if listener.kind != IDENTIFY {
      return;
   }
   IDENTIFY_LISTENERS.fetch_sub(1, Ordering::AcqRel);
   if listening(&listener.plugin) {
      return;
   }
   let none = SuperArgs {
      properties: None,
      replace:    false,
   };
   set_override(&mut overrides(), &listener.plugin, none, None);
}

/// `frame`, about to leave on the gateway, with the properties the `identify`
/// listeners want. `None` leaves it as it is: not an identify, nobody
/// listens, nobody changed anything, or it does not read as expected.
///
/// The frame holds the account's token, so listeners see its `properties`
/// alone, and nothing here logs it.
#[must_use]
pub fn identify(frame: &str) -> Option<String> {
   let heard = IDENTIFY_LISTENERS.load(Ordering::Acquire) != 0;
   if !heard && IDENTIFIED.load(Ordering::Relaxed) {
      return None;
   }
   let Frame { op, .. } = serde_json::from_str(frame).ok()?;
   if op != IDENTIFY_OP {
      return None;
   }
   IDENTIFIED.store(true, Ordering::Release);
   if !heard {
      return None;
   }
   identified(
      frame,
      || surfaces::of(Surface::Presence, IDENTIFY),
      surfaces::fire_filter,
   )
}

fn identified<T>(
   frame: &str,
   listeners: impl FnOnce() -> Vec<T>,
   mut ask: impl FnMut(&T, &str) -> Option<String>,
) -> Option<String> {
   let Frame {
      op: IDENTIFY_OP,
      d: Some(d),
   } = serde_json::from_str(frame).ok()?
   else {
      return None;
   };
   let sent = object_of(d.get())?;
   // `sent` borrows from `frame`, whose other bytes stay as they are.
   let start = sent.as_ptr().addr().checked_sub(frame.as_ptr().addr())?;
   let (before, after) = (frame.get(..start)?, frame.get(start + sent.len()..)?);
   let mut properties = sent.to_owned();
   for listener in listeners() {
      let payload = format!("{{\"properties\":{properties}}}");
      let Some(answer) = ask(&listener, &payload) else {
         continue;
      };
      match object_of(&answer) {
         Some(answered) => answered.clone_into(&mut properties),
         None => log::warn!("presence: an identify answer holds no properties, ignored"),
      }
   }
   (properties != sent).then(|| [before, &properties, after].concat())
}

/// The JSON of `json`'s `properties`, when they are an object.
fn object_of(json: &str) -> Option<&str> {
   let Identify { properties } = serde_json::from_str(json).ok()?;
   Some(properties.get()).filter(|text| text.starts_with('{'))
}

/// Whether a plugin overrides super properties, cheap enough for every
/// request.
#[must_use]
pub fn overriding() -> bool {
   OVERRIDDEN.load(Ordering::Acquire)
}

/// `header`, an `X-Super-Properties` value, as the plugins want it sent.
/// `None` leaves it.
#[must_use]
pub fn super_properties(header: &str) -> Option<String> {
   if !overriding() {
      return None;
   }
   let mut kept = overrides();
   let now = Instant::now();
   kept.retain(|held| held.until.is_none_or(|until| now < until));
   OVERRIDDEN.store(!kept.is_empty(), Ordering::Release);
   let header = overridden(header, &kept);
   drop(kept);
   header
}

fn overridden(header: &str, overrides: &[Override]) -> Option<String> {
   if overrides.is_empty() {
      return None;
   }
   let decoded = STANDARD.decode(header).ok()?;
   let mut properties = serde_json::from_slice::<Map<String, Value>>(&decoded).ok()?;
   for wanted in overrides {
      if wanted.replace {
         properties.clone_from(&wanted.properties);
         continue;
      }
      for (key, value) in &wanted.properties {
         if value.is_null() {
            properties.remove(key);
         } else {
            properties.insert(key.clone(), value.clone());
         }
      }
   }
   Some(STANDARD.encode(serde_json::to_string(&properties).ok()?))
}

/// The same for the headers of a plugin's own request.
pub fn super_properties_in(headers: &mut [(String, String)]) {
   for (name, value) in headers {
      if name.eq_ignore_ascii_case(SUPER_PROPERTIES)
         && let Some(wanted) = super_properties(value)
      {
         *value = wanted;
      }
   }
}

#[cfg(test)]
mod tests {
   use serde_json::json;

   use super::*;

   const FRAME: &str = r#"{"op":2,"d":{"token":"SECRET","capabilities":1,"properties":{"os":"Windows","browser":"Discord Client"},"presence":{"status":"online"}}}"#;

   fn set(key: &'static str, value: &'static str) -> impl Fn(&str) -> Option<String> {
      move |payload| {
         let mut payload = serde_json::from_str::<Value>(payload).unwrap();
         payload["properties"][key] = json!(value);
         Some(payload.to_string())
      }
   }

   fn args(properties: Value, replace: bool) -> SuperArgs {
      SuperArgs {
         properties: serde_json::from_value(properties).unwrap(),
         replace,
      }
   }

   #[test]
   fn identify_shows_listeners_the_properties_alone() {
      let mut seen = Vec::new();
      let out = identified(
         FRAME,
         || vec![(), ()],
         |(), payload| {
            seen.push(payload.to_owned());
            None
         },
      );
      assert!(out.is_none());
      assert_eq!(
         seen,
         [r#"{"properties":{"os":"Windows","browser":"Discord Client"}}"#; 2]
      );
   }

   #[test]
   fn identify_puts_the_answer_back_and_keeps_the_rest() {
      let out = identified(
         FRAME,
         || vec![()],
         |(), _| Some(r#"{"properties":{"os":"Android"},"token":"other"}"#.to_owned()),
      );
      assert_eq!(
         out.unwrap(),
         FRAME.replace(
            r#"{"os":"Windows","browser":"Discord Client"}"#,
            r#"{"os":"Android"}"#
         )
      );
   }

   #[test]
   fn identify_listeners_chain() {
      type Step = Box<dyn Fn(&str) -> Option<String>>;
      let steps: Vec<Step> = vec![
         Box::new(set("os", "Android")),
         Box::new(|payload| {
            assert!(payload.contains("Android") && !payload.contains("SECRET"));
            None
         }),
         Box::new(|_| Some("[]".to_owned())),
         Box::new(set("device", "panther")),
      ];
      let out = identified(FRAME, || steps, |step, payload| step(payload)).unwrap();
      let out = serde_json::from_str::<Value>(&out).unwrap();
      assert_eq!(
         out["d"]["properties"],
         json!({ "os": "Android", "browser": "Discord Client", "device": "panther" })
      );
      assert_eq!(out["d"]["token"], "SECRET");
   }

   #[test]
   fn identify_keeps_the_frame_on_a_bad_answer() {
      for answer in [
         "",
         "null",
         "{",
         "{}",
         r#"{"properties":null}"#,
         r#"{"properties":"x"}"#,
      ] {
         assert!(identified(FRAME, || vec![()], |(), _| Some(answer.to_owned())).is_none());
      }
   }

   #[test]
   fn identify_asks_nobody_about_other_frames() {
      for frame in [
         r#"{"op":3,"d":{"properties":{}}}"#,
         r#"{"op":6,"d":{"token":"SECRET"}}"#,
         r#"{"op":2,"d":{"token":"SECRET"}}"#,
         r#"{"op":2,"d":{"token":"SECRET","properties":"x"}}"#,
         r#"{"op":2}"#,
         r#"{"op":2,"#,
      ] {
         let out = identified(
            frame,
            || -> Vec<()> { panic!("listeners looked up") },
            |(), _| None,
         );
         assert!(out.is_none());
      }
   }

   #[test]
   fn identify_without_listeners_changes_nothing() {
      assert_eq!(IDENTIFY_LISTENERS.load(Ordering::Acquire), 0);
      assert!(identify(r#"{"op":1,"d":2}"#).is_none());
      assert!(!IDENTIFIED.load(Ordering::Acquire));
      assert!(identify(FRAME).is_none());
      assert!(IDENTIFIED.load(Ordering::Acquire));
      assert!(identified(FRAME, Vec::<()>::new, |(), _| None).is_none());
   }

   #[test]
   fn super_properties_merge_in_order() {
      let header = STANDARD.encode(r#"{"os":"Windows","os_arch":"x64","build":1}"#);
      let mut kept = Vec::new();
      set_override(
         &mut kept,
         "a",
         args(json!({ "os": "Xbox", "os_arch": null }), false),
         None,
      );
      set_override(
         &mut kept,
         "b",
         args(json!({ "os": "Android" }), false),
         None,
      );
      let read = |kept: &[Override]| {
         let out = overridden(&header, kept).unwrap();
         serde_json::from_slice::<Value>(&STANDARD.decode(out).unwrap()).unwrap()
      };
      assert_eq!(read(&kept), json!({ "os": "Android", "build": 1 }));
      set_override(&mut kept, "b", args(json!({ "device": "x" }), true), None);
      assert_eq!(read(&kept), json!({ "device": "x" }));
      set_override(&mut kept, "b", args(Value::Null, false), None);
      assert_eq!(read(&kept), json!({ "os": "Xbox", "build": 1 }));
      assert!(overridden("not base64!", &kept).is_none());
      set_override(&mut kept, "a", args(Value::Null, false), None);
      assert!(overridden(&header, &kept).is_none());
   }

   #[test]
   fn what_needs_the_socket_is_refused() {
      for op in [
         "set-activity",
         "send-presence",
         "set-voice-state",
         "request-members",
         "reconnect",
      ] {
         let refused = call(&SurfaceCall {
            plugin: "test",
            area: Surface::Presence,
            op,
            args: "{}",
         });
         assert_eq!(refused, Err(SurfaceError::NotFoundInThisBuild));
      }
   }
}
