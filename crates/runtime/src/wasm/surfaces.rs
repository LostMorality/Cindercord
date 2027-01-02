//! `surfaces`: the wave 2 host areas (composer, profile, menus, backdrop,
//! presence, plugin store, audio, settings pages).
//!
//! Calls and listeners pass
//! straight to the platform with their JSON; events come back through
//! [`filter`] (blocking) and [`event`] (queued) to the plugin's
//! `surfaces-handler`.

use std::sync::{
   Mutex,
   MutexGuard,
   PoisonError,
   Weak,
   atomic::{
      AtomicU64,
      Ordering,
   },
};

use serde_json::Value as Json;
use wasmtime::component::Resource;

use crate::{
   Surface,
   SurfaceCall,
   SurfaceError,
   SurfaceListener,
   SurfaceOwner,
   wasm::{
      Guest,
      bindings::sunbird::plugin::{
         surfaces,
         ui,
      },
      session::Session,
   },
};

/// Ids above every other wasm and JS registration's, so a listener id never
/// names anything else.
const OWNED: u64 = 1 << 61;

static NEXT: AtomicU64 = AtomicU64::new(1);

struct Registered {
   spec:    SurfaceListener,
   session: Weak<Session>,
   tag:     u32,
}

static LISTENERS: Mutex<Vec<Registered>> = Mutex::new(Vec::new());

fn listeners() -> MutexGuard<'static, Vec<Registered>> {
   LISTENERS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A fresh listener id, wasm or JS.
pub fn next_id() -> u64 {
   OWNED | NEXT.fetch_add(1, Ordering::Relaxed)
}

const fn error(err: SurfaceError) -> ui::UiError {
   match err {
      SurfaceError::NotOnThisPlatform => ui::UiError::NotOnThisPlatform,
      SurfaceError::NotFoundInThisBuild => ui::UiError::NotFoundInThisBuild,
      SurfaceError::Refused => ui::UiError::Refused,
      SurfaceError::Failed => ui::UiError::Failed,
      SurfaceError::Invalid => ui::UiError::Invalid,
   }
}

/// A listener registration, which its `Drop` takes out of the platform.
pub struct Listener {
   spec: SurfaceListener,
}

impl Drop for Listener {
   fn drop(&mut self) {
      listeners().retain(|registered| registered.spec.id != self.spec.id);
      if let Some(platform) = crate::platform() {
         platform.surface_unlistened(&self.spec);
      }
   }
}

impl Guest {
   /// The area `area` names, if this plugin may use `what` of it.
   fn surface(&self, area: &str, what: &str) -> Result<Surface, ui::UiError> {
      let area = area
         .parse::<Surface>()
         .map_err(|()| ui::UiError::NotFoundInThisBuild)?;
      if let Some(needed) = area.needs_for(what)
         && !self.plugin.permissions.allows(needed)
      {
         log::warn!(
            "[{}] {} {what} needs the {needed} permission",
            self.plugin.name,
            area.name()
         );
         return Err(ui::UiError::Refused);
      }
      Ok(area)
   }
}

/// `args` without its `picture` when `allowed` refuses it, `None` to keep them.
fn without_picture(args: &str, allowed: impl Fn(&str) -> bool) -> Option<String> {
   let mut args = serde_json::from_str::<Json>(args).ok()?;
   let picture = args.get("picture").filter(|picture| !picture.is_null())?;
   if picture.as_str().is_some_and(allowed) {
      return None;
   }
   args.as_object_mut()?.remove("picture");
   Some(args.to_string())
}

/// `text` when it is JSON, `null` when it is empty.
fn json(text: String) -> Result<String, ui::UiError> {
   if text.trim().is_empty() {
      return Ok("null".to_owned());
   }
   serde_json::from_str::<Json>(&text).map_err(|_| ui::UiError::Invalid)?;
   Ok(text)
}

impl surfaces::Host for Guest {
   fn call(&mut self, area: String, op: String, args: String) -> Result<String, ui::UiError> {
      let area = self.surface(&area, &op)?;
      let mut args = json(args)?;
      if area == Surface::Notices
         && let Some(plain) = without_picture(&args, |url| {
            url.starts_with("https://") && self.plugin.permissions.image(url)
         })
      {
         log::warn!("[{}] notices: no picture from that URL", self.plugin.name);
         args = plain;
      }
      if let Some(needed) = area.op_needs(&op, &args)
         && !self.plugin.permissions.allows(needed)
      {
         return Err(ui::UiError::Refused);
      }
      match (area, op.as_str()) {
         // Of the drawing `ui-handler.render` is about to return.
         (Surface::Decorations, "detail") => {
            let mut detail =
               serde_json::from_str::<crate::Detail>(&args).map_err(|_| ui::UiError::Invalid)?;
            for piece in &mut detail.pieces {
               piece.images.retain(|url| {
                  url.starts_with("https://") && self.plugin.permissions.image(url)
               });
            }
            self.detail = Some(detail);
            return Ok("null".to_owned());
         },
         (Surface::Decorations, "pressed") => {
            return serde_json::to_string(&self.pressed).map_err(|_| ui::UiError::Failed);
         },
         _ => {},
      }
      let platform = crate::platform().ok_or(ui::UiError::NotOnThisPlatform)?;
      let answer = platform
         .surface_call(&SurfaceCall {
            plugin: &self.plugin.name,
            area,
            op: &op,
            args: &args,
         })
         .map_err(error)?;
      if area == Surface::Window && op == "panels-under-activity" {
         self.panel_place = crate::PanelPlace::Activity;
      }
      Ok(answer)
   }

   fn listen(
      &mut self,
      tag: u32,
      area: String,
      kind: String,
      options: String,
   ) -> Result<Resource<Listener>, ui::UiError> {
      let area = self.surface(&area, &kind)?;
      let options = json(options)?;
      let platform = crate::platform().ok_or(ui::UiError::NotOnThisPlatform)?;
      let spec = SurfaceListener {
         id: next_id(),
         plugin: self.plugin.name.clone(),
         area,
         kind,
         options,
         owner: SurfaceOwner::Wasm,
      };
      listeners().push(Registered {
         spec: spec.clone(),
         session: self.session.clone(),
         tag,
      });
      // From here a failure drops the listener, which unregisters it.
      let listener = Listener { spec };
      platform.surface_listened(&listener.spec).map_err(error)?;
      self.table.push(listener).map_err(|_| ui::UiError::Failed)
   }
}

impl surfaces::HostListener for Guest {
   fn drop(&mut self, listener: Resource<Listener>) -> wasmtime::Result<()> {
      self.table.delete(listener)?;
      Ok(())
   }
}

/// The session, tag, area and kind of listener `id`, while its plugin runs.
fn registered(id: u64) -> Option<(std::sync::Arc<Session>, u32, String, String)> {
   listeners()
      .iter()
      .find(|registered| registered.spec.id == id)
      .and_then(|registered| {
         Some((
            registered.session.upgrade()?,
            registered.tag,
            registered.spec.area.name().to_owned(),
            registered.spec.kind.clone(),
         ))
      })
}

/// What the plugin behind listener `id` answers to a filter event. `None`
/// keeps the host's default, also when the plugin is busy, gone or answers
/// something that is not JSON.
#[must_use]
pub fn filter(id: u64, payload: &str) -> Option<String> {
   let (session, tag, area, kind) = registered(id)?;
   let payload = payload.to_owned();
   let answer = session
      .blocking("surface filter", async |accessor, exports| {
         let Some(handler) = exports.surfaces.as_ref() else {
            return Ok(None);
         };
         handler
            .call_filter(accessor, tag, area, kind, payload)
            .await
      })
      .flatten()?;
   if serde_json::from_str::<Json>(&answer).is_err() {
      log::warn!(
         "[{}] surface filter answered something that is not JSON, kept the default",
         session.shared.name
      );
      return None;
   }
   Some(answer)
}

/// Queues an event for the plugin behind listener `id`.
pub fn event(id: u64, payload: &str) {
   let Some((session, tag, area, kind)) = registered(id) else {
      return;
   };
   let payload = payload.to_owned();
   session.run(Box::new(move |accessor, instance| {
      Box::pin(async move {
         match instance.surfaces.as_ref() {
            Some(handler) => {
               handler
                  .call_on_event(accessor, tag, area, kind, payload)
                  .await
            },
            None => Ok(()),
         }
      })
   }));
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn areas_round_trip() {
      for area in Surface::ALL {
         assert_eq!(area.name().parse::<Surface>(), Ok(area));
      }
      assert!("nope".parse::<Surface>().is_err());
   }

   #[test]
   fn hooks_areas_need_hooks() {
      use crate::permissions::Permission;
      assert_eq!(Surface::Presence.needs(), Some(Permission::Hooks));
      assert_eq!(Surface::PluginStore.needs(), Some(Permission::Hooks));
      assert_eq!(Surface::Presence.needs_for("set-activity"), Some(Permission::Hooks));
      assert_eq!(Surface::Presence.needs_for("request-members"), Some(Permission::Gateway));
      assert_eq!(
         Surface::Presence.needs_for("set-voice-state"),
         Some(Permission::GatewaySend)
      );
      assert_eq!(Surface::Presence.needs_for("exit-idle"), None);
      assert_eq!(Surface::PluginStore.needs_for("shared"), None);
      assert_eq!(Surface::PluginStore.needs_for("set-toolbox"), None);
      assert_eq!(
         Surface::PluginStore.needs_for("press-toolbox"),
         Some(Permission::Hooks)
      );
      assert_eq!(Surface::Composer.needs(), None);
   }

   #[test]
   fn outside_sources_need_http() {
      use crate::permissions::Permission;
      let http = Some(Permission::Http);
      assert_eq!(Surface::Audio.op_needs("play", r#"{"sound":"message1"}"#), None);
      assert_eq!(Surface::Audio.op_needs("play", r#"{"url":"data:audio/ogg;base64,AA"}"#), None);
      assert_eq!(Surface::Audio.op_needs("play", r#"{"url":"https://x/a.mp3"}"#), http);
      assert_eq!(Surface::Audio.op_needs("play", r#"{"file":"C:\\a.mp3"}"#), http);
      assert_eq!(Surface::Audio.op_needs("stop", r#"{"id":1}"#), None);
      assert_eq!(Surface::Backdrop.op_needs("set-wallpaper", r#"{"source":"https://x"}"#), http);
      assert_eq!(Surface::Backdrop.op_needs("set-wallpaper", r#"{"source":"data:image/png;base64,AA"}"#), None);
   }

   #[test]
   fn args_must_be_json() {
      assert_eq!(json(String::new()).ok().as_deref(), Some("null"));
      assert_eq!(
         json("{\"a\":1}".to_owned()).ok().as_deref(),
         Some("{\"a\":1}")
      );
      assert!(json("{".to_owned()).is_err());
   }

   #[test]
   fn ids_stay_apart() {
      let first = next_id();
      let second = next_id();
      assert_ne!(first, second);
      assert_ne!(first & OWNED, 0);
      assert!(filter(first, "null").is_none());
   }

   #[test]
   fn a_refused_picture_leaves_the_rest_of_the_notice() {
      let allowed = |url: &str| url == "https://cdn.discordapp.com/a.png";
      let kept = without_picture(r#"{"title":"a","picture":"https://example.com/a.png"}"#, allowed);
      assert_eq!(kept.as_deref(), Some(r#"{"title":"a"}"#));
      let fine = r#"{"title":"a","picture":"https://cdn.discordapp.com/a.png"}"#;
      assert_eq!(without_picture(fine, allowed), None);
      assert_eq!(without_picture(r#"{"title":"a","picture":null}"#, allowed), None);
   }
}
