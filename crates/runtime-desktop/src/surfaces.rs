//! The wave 2 host surfaces (`wit/surfaces.wit`, `phoenix.surfaces`): routes
//! each call and listener to its area's module, keeps every listener, and
//! fires listener events to the wasm or JS plugin behind them.
//!
//! Each area module has the same three functions, which this file calls:
//! `call(&SurfaceCall) -> Result<String, SurfaceError>` (the JSON answer),
//! `listened(&SurfaceListener) -> Result<(), SurfaceError>` (refusing drops
//! the registration) and `unlistened(&SurfaceListener)`. An area module
//! fires its events with [`filter`] / [`emit`] (all listeners of a kind) or
//! [`fire_filter`] / [`fire_event`] (one).
//!
//! | area | module | batch |
//! |---|---|---|
//! | `composer` | [`crate::composer::surface`] | B7 |
//! | `profile` | [`crate::profile`] | B4 |
//! | `menus` | [`crate::menus`] | B5 |
//! | `backdrop` | [`crate::backdrop::surface`] | B9b |
//! | `presence` | [`crate::presence`] | B10 |
//! | `plugin-store` | [`crate::plugin_store`] | B11 |
//! | `audio` | [`crate::audio`] | B12 |
//! | `settings-pages` | [`crate::settings_pages`] | B15 |
//! | `reactions` | [`crate::reactors`] | |
//! | `message-body` | [`crate::bodies`] | |
//! | `games` | [`crate::games`] | |
//! | `notices` | [`crate::notices::surface`] | |
//! | `window` | [`crate::window_clicks`] | |
//! | `decorations` | [`crate::names`] | |

#![allow(
   dead_code,
   reason = "the area modules fire events as their batch hooks them"
)]

use std::{
   collections::BTreeSet,
   sync::{
      Mutex,
      MutexGuard,
      PoisonError,
      mpsc::{
         SyncSender,
         TrySendError,
         sync_channel,
      },
   },
   thread,
};

use phoenix_runtime::{
   Surface,
   SurfaceCall,
   SurfaceError,
   SurfaceListener,
   SurfaceOwner,
};

static LISTENERS: Mutex<Vec<SurfaceListener>> = Mutex::new(Vec::new());
/// `area/what` pairs already logged as not hooked.
static LOGGED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

fn listeners() -> MutexGuard<'static, Vec<SurfaceListener>> {
   LISTENERS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The refusal for an operation or event `what` of `area` this build has not
/// hooked, logged once per pair.
pub fn unhooked(area: Surface, what: &str) -> SurfaceError {
   let key = format!("{}/{what}", area.name());
   let first = LOGGED
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .insert(key);
   if first {
      log::info!(
         "surfaces: {} {what} is not hooked in this build",
         area.name()
      );
   }
   SurfaceError::NotFoundInThisBuild
}

/// Runs `call` in its area's module.
pub fn call(call: &SurfaceCall<'_>) -> Result<String, SurfaceError> {
   match call.area {
      Surface::Composer => crate::composer::surface::call(call),
      Surface::Profile => crate::profile::call(call),
      Surface::Menus => crate::menus::call(call),
      Surface::Backdrop => crate::backdrop::surface::call(call),
      Surface::Presence => crate::presence::call(call),
      Surface::PluginStore => crate::plugin_store::call(call),
      Surface::Audio => crate::audio::call(call),
      Surface::SettingsPages => crate::settings_pages::call(call),
      Surface::Reactions => crate::reactors::call(call),
      Surface::MessageBody => crate::bodies::call(call),
      Surface::Games => crate::games::call(call),
      Surface::Notices => crate::notices::surface::call(call),
      Surface::Window => crate::window_clicks::call(call),
      Surface::Decorations => crate::names::call(call),
   }
}

/// Registers `listener` with its area's module, then keeps it.
pub fn listened(listener: &SurfaceListener) -> Result<(), SurfaceError> {
   match listener.area {
      Surface::Composer => crate::composer::surface::listened(listener),
      Surface::Profile => crate::profile::listened(listener),
      Surface::Menus => crate::menus::listened(listener),
      Surface::Backdrop => crate::backdrop::surface::listened(listener),
      Surface::Presence => crate::presence::listened(listener),
      Surface::PluginStore => crate::plugin_store::listened(listener),
      Surface::Audio => crate::audio::listened(listener),
      Surface::SettingsPages => crate::settings_pages::listened(listener),
      Surface::Reactions => crate::reactors::listened(listener),
      Surface::MessageBody => crate::bodies::listened(listener),
      Surface::Games => crate::games::listened(listener),
      Surface::Notices => crate::notices::surface::listened(listener),
      Surface::Window => crate::window_clicks::listened(listener),
      Surface::Decorations => crate::names::listened(listener),
   }?;
   listeners().push(listener.clone());
   Ok(())
}

/// Forgets `listener` and tells its area's module.
pub fn unlistened(listener: &SurfaceListener) {
   let mut kept = listeners();
   let before = kept.len();
   kept.retain(|held| held.id != listener.id);
   let held = kept.len() != before;
   drop(kept);
   if !held {
      return;
   }
   match listener.area {
      Surface::Composer => crate::composer::surface::unlistened(listener),
      Surface::Profile => crate::profile::unlistened(listener),
      Surface::Menus => crate::menus::unlistened(listener),
      Surface::Backdrop => crate::backdrop::surface::unlistened(listener),
      Surface::Presence => crate::presence::unlistened(listener),
      Surface::PluginStore => crate::plugin_store::unlistened(listener),
      Surface::Audio => crate::audio::unlistened(listener),
      Surface::SettingsPages => crate::settings_pages::unlistened(listener),
      Surface::Reactions => crate::reactors::unlistened(listener),
      Surface::MessageBody => crate::bodies::unlistened(listener),
      Surface::Games => crate::games::unlistened(listener),
      Surface::Notices => crate::notices::surface::unlistened(listener),
      Surface::Window => crate::window_clicks::unlistened(listener),
      Surface::Decorations => crate::names::unlistened(listener),
   }
}

/// The listeners for `kind` of `area`, oldest first.
#[must_use]
pub fn of(area: Surface, kind: &str) -> Vec<SurfaceListener> {
   listeners()
      .iter()
      .filter(|listener| listener.area == area && listener.kind == kind)
      .cloned()
      .collect()
}

/// Whether anything listens for `kind` of `area`, cheap enough for a hot
/// path.
#[must_use]
pub fn any(area: Surface, kind: &str) -> bool {
   listeners()
      .iter()
      .any(|listener| listener.area == area && listener.kind == kind)
}

/// What `listener` answers to a filter event with JSON `payload`, `None` to
/// keep the default. Blocks on its plugin (wasm) or the JS engine.
#[must_use]
pub fn fire_filter(listener: &SurfaceListener, payload: &str) -> Option<String> {
   match listener.owner {
      SurfaceOwner::Wasm => phoenix_runtime::wasm_surface_filter(listener.id, payload),
      SurfaceOwner::Js => {
         let engine = phoenix_runtime::engine()?;
         crate::js::surfaces::filter(&engine, listener.id, payload)
      },
   }
}

/// Sends an event with JSON `payload` to `listener`. Wasm plugins get it
/// queued; JS runs it now on the engine.
pub fn fire_event(listener: &SurfaceListener, payload: &str) {
   match listener.owner {
      SurfaceOwner::Wasm => phoenix_runtime::wasm_surface_event(listener.id, payload),
      SurfaceOwner::Js => {
         if let Some(engine) = phoenix_runtime::engine() {
            crate::js::surfaces::event(&engine, listener.id, payload);
         }
      },
   }
}

/// Sends an event to what `plugin` listens for `kind` of `area` with, off the
/// caller's thread, which may be Discord's UI thread. Who listens is settled
/// now, so a plugin that starts anew meanwhile isn't told of what came before.
pub fn tell(area: Surface, kind: &str, plugin: &str, payload: String) {
   tell_all(of_plugin(area, kind, plugin), payload);
}

/// [`tell`] for `listener` alone.
pub fn tell_one(listener: SurfaceListener, payload: String) {
   tell_all(vec![listener], payload);
}

fn tell_all(listeners: Vec<SurfaceListener>, payload: String) {
   let Some(first) = listeners.first() else {
      return;
   };
   let (plugin, kind) = (first.plugin.clone(), first.kind.clone());
   let Some(events) = teller() else {
      return;
   };
   match events.try_send(Told { listeners, payload }) {
      Ok(()) => {},
      Err(TrySendError::Full(_)) => {
         log::warn!("surfaces: {plugin} isn't told of {kind}, {WAITING} events wait already");
      },
      Err(TrySendError::Disconnected(_)) => {
         *TELLER.lock().unwrap_or_else(PoisonError::into_inner) = None;
         log::warn!("surfaces: {plugin} isn't told of {kind}, the thread for events ended");
      },
   }
}

/// An event on its way to who listened when it came.
struct Told {
   listeners: Vec<SurfaceListener>,
   payload:   String,
}

/// More events than a plugin that keeps up ever leaves waiting.
const WAITING: usize = 256;

/// What runs the events of [`tell`] one after another, once it started.
static TELLER: Mutex<Option<SyncSender<Told>>> = Mutex::new(None);

/// Where [`tell`] sends its events, starting their thread if none runs.
fn teller() -> Option<SyncSender<Told>> {
   let mut teller = TELLER.lock().unwrap_or_else(PoisonError::into_inner);
   if teller.is_none() {
      *teller = teller_thread()
         .inspect_err(|err| log::warn!("surfaces: no thread for events: {err}"))
         .ok();
   }
   teller.clone()
}

fn teller_thread() -> std::io::Result<SyncSender<Told>> {
   let (sender, events) = sync_channel::<Told>(WAITING);
   thread::Builder::new()
      .name("phoenix-surface-events".to_owned())
      .spawn(move || {
         for told in events {
            for listener in &told.listeners {
               fire_event(listener, &told.payload);
            }
         }
      })?;
   Ok(sender)
}

fn of_plugin(area: Surface, kind: &str, plugin: &str) -> Vec<SurfaceListener> {
   let mut held = of(area, kind);
   held.retain(|listener| listener.plugin == plugin);
   held
}

/// The first answer any listener for `kind` of `area` gives to a filter
/// event, oldest listener first. `None` keeps the default.
#[must_use]
pub fn filter(area: Surface, kind: &str, payload: &str) -> Option<String> {
   of(area, kind)
      .iter()
      .find_map(|listener| fire_filter(listener, payload))
}

/// Sends an event to every listener for `kind` of `area`.
pub fn emit(area: Surface, kind: &str, payload: &str) {
   for listener in of(area, kind) {
      fire_event(&listener, payload);
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn unhooked_is_not_found() {
      assert_eq!(
         unhooked(Surface::Audio, "test-op"),
         SurfaceError::NotFoundInThisBuild
      );
      assert_eq!(
         unhooked(Surface::Audio, "test-op"),
         SurfaceError::NotFoundInThisBuild
      );
   }

   #[test]
   fn nothing_listens_at_start() {
      assert!(!any(Surface::Composer, "no-such-kind"));
      assert!(filter(Surface::Composer, "no-such-kind", "null").is_none());
   }
}
