//! `phoenix.surfaces`, the JS side of the wave 2 host surfaces
//! (`wit/surfaces.wit`):
//!
//! - `call(area, op, args?)` runs an operation and returns its answer, parsed
//!   from JSON. It throws `"<area> <op>: <reason>"` when refused, where the
//!   reason is `not-on-this-platform`, `not-found-in-this-build`, `refused`,
//!   `failed` or `invalid`.
//! - `on(area, kind, handler, options?)` listens for `kind` events and returns
//!   a remove function. `handler(payload)` gets the parsed payload; for a
//!   filter kind, what it returns (anything but `undefined`) replaces the
//!   host's default. It throws like `call` when the kind isn't hooked.

#![allow(
   dead_code,
   reason = "the area modules fire events as their batch hooks them"
)]

use std::str::FromStr;

use phoenix_runtime::{
   Surface,
   SurfaceCall,
   SurfaceError,
   SurfaceListener,
   SurfaceOwner,
   js::Engine,
};
use rquickjs::{
   CatchResultExt,
   Ctx,
   Exception,
   Function,
   Object,
   Value,
   function::Opt,
};

use crate::js::Desktop;

/// One `phoenix.surfaces.on` handler.
#[derive(Clone)]
pub struct DesktopSurface<'js> {
   pub spec:    SurfaceListener,
   pub handler: Function<'js>,
}

const fn reason(err: SurfaceError) -> &'static str {
   match err {
      SurfaceError::NotOnThisPlatform => "not-on-this-platform",
      SurfaceError::NotFoundInThisBuild => "not-found-in-this-build",
      SurfaceError::Refused => "refused",
      SurfaceError::Failed => "failed",
      SurfaceError::Invalid => "invalid",
   }
}

fn throw<T>(ctx: &Ctx<'_>, area: &str, what: &str, err: SurfaceError) -> rquickjs::Result<T> {
   Err(Exception::throw_message(
      ctx,
      &format!("{area} {what}: {}", reason(err)),
   ))
}

/// The area `name` names, when `plugin` may use `what` of it.
fn area(ctx: &Ctx<'_>, plugin: &str, name: &str, what: &str) -> Result<Surface, SurfaceError> {
   let area = Surface::from_str(name).map_err(|()| SurfaceError::NotFoundInThisBuild)?;
   let granted = phoenix_runtime::js::granted(ctx, plugin).ok_or(SurfaceError::Refused)?;
   if let Some(needed) = area.needs_for(what)
      && !granted.allows(needed)
   {
      return Err(SurfaceError::Refused);
   }
   Ok(area)
}

/// `value` as JSON text, `null` for `undefined`.
fn to_json<'js>(ctx: &Ctx<'js>, value: Option<Value<'js>>) -> rquickjs::Result<String> {
   match value {
      Some(value) if !value.is_undefined() => {
         Ok(ctx
            .json_stringify(value)?
            .map(|text| text.to_string())
            .transpose()?
            .unwrap_or_else(|| "null".to_owned()))
      },
      _ => Ok("null".to_owned()),
   }
}

fn call<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   name: &str,
   op: &str,
   args: Option<Value<'js>>,
) -> rquickjs::Result<Value<'js>> {
   let area = match area(ctx, plugin, name, op) {
      Ok(area) => area,
      Err(err) => return throw(ctx, name, op, err),
   };
   let args = to_json(ctx, args)?;
   if let Some(needed) = area.op_needs(op, &args)
      && !phoenix_runtime::js::granted(ctx, plugin).is_some_and(|granted| granted.allows(needed))
   {
      return throw(ctx, name, op, SurfaceError::Refused);
   }
   let answer = crate::surfaces::call(&SurfaceCall {
      plugin,
      area,
      op,
      args: &args,
   });
   match answer {
      Ok(json) => ctx.json_parse(json),
      Err(err) => throw(ctx, name, op, err),
   }
}

fn on<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   name: &str,
   kind: String,
   handler: Function<'js>,
   options: Option<Value<'js>>,
) -> rquickjs::Result<Function<'js>> {
   let area = match area(ctx, plugin, name, &kind) {
      Ok(area) => area,
      Err(err) => return throw(ctx, name, &kind, err),
   };
   let spec = SurfaceListener {
      id: phoenix_runtime::next_surface_id(),
      plugin: plugin.to_owned(),
      area,
      kind,
      options: to_json(ctx, options)?,
      owner: SurfaceOwner::Js,
   };
   let Some(registry) = ctx.userdata::<Desktop<'js>>() else {
      return throw(ctx, name, &spec.kind, SurfaceError::Failed);
   };
   // Kept before the area hears of it, so an event it fires at once finds
   // the handler.
   registry.surfaces.borrow_mut().push(DesktopSurface {
      spec: spec.clone(),
      handler,
   });
   drop(registry);
   if let Err(err) = crate::surfaces::listened(&spec) {
      forget(ctx, spec.id);
      return throw(ctx, name, &spec.kind, err);
   }
   let id = spec.id;
   Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
      if let Some(spec) = forget(&ctx, id) {
         crate::surfaces::unlistened(&spec);
      }
   })
}

/// Takes handler `id` out of the registry.
fn forget(ctx: &Ctx<'_>, id: u64) -> Option<SurfaceListener> {
   let registry = ctx.userdata::<Desktop<'_>>()?;
   let mut list = registry.surfaces.borrow_mut();
   let index = list.iter().position(|entry| entry.spec.id == id)?;
   Some(list.remove(index).spec)
}

/// The `phoenix.surfaces` object for `plugin`.
pub fn object<'js>(ctx: &Ctx<'js>, plugin: &str) -> rquickjs::Result<Object<'js>> {
   let surfaces = Object::new(ctx.clone())?;
   let owner = plugin.to_owned();
   surfaces.set(
      "call",
      Function::new(
         ctx.clone(),
         move |ctx: Ctx<'js>, area: String, op: String, args: Opt<Value<'js>>| {
            call(&ctx, &owner, &area, &op, args.0)
         },
      )?,
   )?;
   let owner = plugin.to_owned();
   surfaces.set(
      "on",
      Function::new(
         ctx.clone(),
         move |ctx: Ctx<'js>,
               area: String,
               kind: String,
               handler: Function<'js>,
               options: Opt<Value<'js>>| {
            on(&ctx, &owner, &area, kind, handler, options.0)
         },
      )?,
   )?;
   Ok(surfaces)
}

/// Drops the handlers `plugin` registered and tells their areas.
pub fn unload(registry: &Desktop<'_>, plugin: &str) {
   let mut gone = Vec::new();
   registry.surfaces.borrow_mut().retain(|entry| {
      let held = entry.spec.plugin == plugin;
      if held {
         gone.push(entry.spec.clone());
      }
      !held
   });
   for spec in gone {
      crate::surfaces::unlistened(&spec);
   }
}

fn handler<'js>(ctx: &Ctx<'js>, id: u64) -> Option<DesktopSurface<'js>> {
   let registry = ctx.userdata::<Desktop<'js>>()?;
   
   registry
      .surfaces
      .borrow()
      .iter()
      .find(|entry| entry.spec.id == id)
      .cloned()
}

/// Runs handler `id` on JSON `payload`, its answer as JSON when it gave one.
fn run(engine: &Engine, id: u64, payload: &str) -> Option<String> {
   engine.with(|ctx| {
      let entry = handler(&ctx, id)?;
      let arg = match ctx.json_parse(payload.to_owned()) {
         Ok(arg) => arg,
         Err(err) => {
            log::error!(
               "[{}] surfaces {} payload: {err}",
               entry.spec.plugin,
               entry.spec.kind
            );
            return None;
         },
      };
      match entry.handler.call::<_, Value<'_>>((arg,)).catch(&ctx) {
         Ok(answer) if answer.is_undefined() => None,
         Ok(answer) => to_json(&ctx, Some(answer)).ok(),
         Err(err) => {
            log::error!(
               "[{}] surfaces {} {}: {err}",
               entry.spec.plugin,
               entry.spec.area.name(),
               entry.spec.kind
            );
            None
         },
      }
   })
}

/// What JS handler `id` answers to a filter event, `None` to keep the
/// default.
pub fn filter(engine: &Engine, id: u64, payload: &str) -> Option<String> {
   run(engine, id, payload)
}

/// Runs JS handler `id` on an event, ignoring its answer.
pub fn event(engine: &Engine, id: u64, payload: &str) {
   run(engine, id, payload);
}
