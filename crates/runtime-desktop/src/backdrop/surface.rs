//! The `backdrop` surface (B9b): the wallpaper picture painted under
//! Discord's surfaces and the window material. See `work/w2-contract.md` for
//! its operations and events.
//!
//! - `state {}` answers `{wallpaper, material, drawn, error, theme}`:
//!   `wallpaper` is the picture showing (URL, path or `data:<mime>`) or
//!   `null`, `drawn` whether it was painted, `error` why it can't be.
//! - `set-wallpaper {source, opacity?, blur?, size?, position?}` shows a
//!   picture instead of the theme's until `clear-wallpaper` or the plugin
//!   stops. `source` is an `https` URL, a `data:image/...` URI or an absolute
//!   file path; `opacity` 0 to 1 (1), `blur` CSS pixels (0), `size` `cover`
//!   or `contain` (`cover`), `position` `[x, y]` each 0 to 1 (`[0.5, 0.5]`).
//!   It loads in the background: `state` says once it is drawn or failed.
//! - `set-material {material: "none"|"mica"|"acrylic"}`.
//! - Event `theme-changed` `{theme}`: the theme showing changed, sent once
//!   with the current theme when listened to.

use std::{
   path::PathBuf,
   sync::Arc,
};

use phoenix_runtime::{
   Surface,
   SurfaceCall,
   SurfaceError,
   SurfaceListener,
};
use phoenix_themes::{
   WallpaperFilter,
   WallpaperSize,
};
use serde_json::{
   Value,
   json,
};

use super::{
   material::{
      self,
      Material,
   },
   wallpaper::{
      self,
      Request,
      Source,
   },
};
use crate::surfaces::unhooked;

/// The longest `source` URL or path taken.
const MAX_SOURCE: usize = 4096;
/// The largest blur radius taken, in CSS pixels.
const MAX_BLUR: f64 = 200.0;

/// Runs `call`, answering JSON.
pub fn call(call: &SurfaceCall<'_>) -> Result<String, SurfaceError> {
   let args: Value = if call.args.trim().is_empty() {
      Value::Null
   } else {
      serde_json::from_str(call.args).map_err(|_| SurfaceError::Invalid)?
   };
   match call.op {
      "state" => Ok(state()),
      "set-wallpaper" => {
         if !cfg!(windows) {
            return Err(SurfaceError::NotOnThisPlatform);
         }
         wallpaper::set_plugin(call.plugin, request(&args)?);
         Ok("null".to_owned())
      },
      "clear-wallpaper" => {
         wallpaper::clear_plugin();
         Ok("null".to_owned())
      },
      "set-material" => {
         let material = args
            .get("material")
            .and_then(Value::as_str)
            .and_then(Material::parse)
            .ok_or(SurfaceError::Invalid)?;
         if material != Material::None && !material::supported() {
            return Err(SurfaceError::NotOnThisPlatform);
         }
         material::set(material, Some(call.plugin)).map_err(|why| {
            log::warn!("backdrop: {} can't set {}: {why}", call.plugin, material.name());
            SurfaceError::Failed
         })?;
         Ok("null".to_owned())
      },
      op => Err(unhooked(Surface::Backdrop, op)),
   }
}

fn state() -> String {
   json!({
      "wallpaper": wallpaper::label(),
      "material": material::wanted().name(),
      "drawn": wallpaper::drawn(),
      "error": wallpaper::failure(),
      "theme": super::theme_name(),
   })
   .to_string()
}

/// The picture `set-wallpaper`'s arguments ask for.
fn request(args: &Value) -> Result<Request, SurfaceError> {
   let source = args
      .get("source")
      .and_then(Value::as_str)
      .map(str::trim)
      .filter(|source| !source.is_empty())
      .ok_or(SurfaceError::Invalid)?;
   let source = parse_source(source)?;
   #[expect(clippy::cast_possible_truncation, reason = "range-checked against small bounds first, so the f32 is the same number")]
   let number = |name: &str, min: f64, max: f64, default: f64| -> Result<f32, SurfaceError> {
      match args.get(name) {
         None | Some(Value::Null) => Ok(default as f32),
         Some(value) => {
            value
               .as_f64()
               .filter(|value| value.is_finite() && (min..=max).contains(value))
               .map(|value| value as f32)
               .ok_or(SurfaceError::Invalid)
         },
      }
   };
   let opacity = number("opacity", 0.0, 1.0, 1.0)?;
   let blur = number("blur", 0.0, MAX_BLUR, 0.0)?;
   let size = match args.get("size").and_then(Value::as_str) {
      None | Some("cover") => WallpaperSize::Cover,
      Some("contain") => WallpaperSize::Contain,
      Some(_) => return Err(SurfaceError::Invalid),
   };
   let position = match args.get("position") {
      None | Some(Value::Null) => [0.5, 0.5],
      Some(Value::Array(axes)) if axes.len() == 2 => {
         #[expect(clippy::cast_possible_truncation, reason = "range-checked to 0..=1 first")]
         let unit = |value: &Value| {
            value
               .as_f64()
               .filter(|value| (0.0..=1.0).contains(value))
               .map(|value| value as f32)
               .ok_or(SurfaceError::Invalid)
         };
         [unit(&axes[0])?, unit(&axes[1])?]
      },
      Some(_) => return Err(SurfaceError::Invalid),
   };
   Ok(Request {
      source,
      filter: WallpaperFilter {
         blur,
         ..WallpaperFilter::default()
      },
      size,
      position,
      opacity,
      layers: Vec::new(),
   })
}

fn parse_source(source: &str) -> Result<Source, SurfaceError> {
   if let Some(after) = source.strip_prefix("data:") {
      let image = phoenix_themes::images::decode_data_uri(after)
         .filter(|image| image.kind.is_image())
         .ok_or(SurfaceError::Invalid)?;
      return Ok(Source::Data(Arc::new(image)));
   }
   if source.len() > MAX_SOURCE {
      return Err(SurfaceError::Invalid);
   }
   if source
      .get(..8)
      .is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://"))
   {
      return Ok(Source::Url(source.to_owned()));
   }
   if source.contains("://") {
      return Err(SurfaceError::Invalid);
   }
   let path = PathBuf::from(source);
   if !path.is_absolute() || !path.is_file() {
      return Err(SurfaceError::Invalid);
   }
   Ok(Source::File(path))
}

/// Starts `listener`'s events, refusing kinds this build does not hook.
pub fn listened(listener: &SurfaceListener) -> Result<(), SurfaceError> {
   if listener.kind != "theme-changed" {
      return Err(unhooked(Surface::Backdrop, &listener.kind));
   }
   let listener = listener.clone();
   let payload = json!({ "theme": super::theme_name() }).to_string();
   // Firing from inside `listened` would wait on the plugin that is calling.
   std::thread::Builder::new()
      .name("sunbird-backdrop-listen".to_owned())
      .spawn(move || crate::surfaces::fire_event(&listener, &payload))
      .map(|_| ())
      .map_err(|_| SurfaceError::Failed)
}

/// Stops what [`listened`] started.
pub const fn unlistened(_listener: &SurfaceListener) {}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn sources_parse() {
      assert!(matches!(
         parse_source("https://example.com/a.jpg"),
         Ok(Source::Url(_))
      ));
      assert!(matches!(
         parse_source("http://example.com/a.jpg"),
         Err(SurfaceError::Invalid)
      ));
      assert!(matches!(
         parse_source("relative/a.png"),
         Err(SurfaceError::Invalid)
      ));
      assert!(matches!(
         parse_source("data:image/gif;base64,R0lGODlhAQABAAAAACw="),
         Ok(Source::Data(_))
      ));
      assert!(matches!(
         parse_source("data:text/plain,hello"),
         Err(SurfaceError::Invalid)
      ));
      let exe = std::env::current_exe().expect("test exe");
      assert!(matches!(
         parse_source(&exe.display().to_string()),
         Ok(Source::File(_))
      ));
   }

   #[test]
   fn requests_validate() {
      let ok = request(&json!({
         "source": "https://example.com/a.webp",
         "opacity": 0.5,
         "blur": 8,
         "size": "contain",
         "position": [0, 1],
      }))
      .expect("valid");
      assert!((ok.opacity - 0.5).abs() < f32::EPSILON);
      assert!((ok.filter.blur - 8.0).abs() < f32::EPSILON);
      assert_eq!(ok.size, WallpaperSize::Contain);
      assert_eq!(ok.position, [0.0, 1.0]);
      for bad in [
         json!({}),
         json!({ "source": "https://example.com/a.png", "opacity": 2 }),
         json!({ "source": "https://example.com/a.png", "blur": -1 }),
         json!({ "source": "https://example.com/a.png", "size": "stretch" }),
         json!({ "source": "https://example.com/a.png", "position": [0.5] }),
      ] {
         assert!(matches!(request(&bad), Err(SurfaceError::Invalid)), "{bad}");
      }
   }

   #[test]
   fn unknown_ops_are_not_found() {
      let call = SurfaceCall {
         plugin: "test",
         area:   Surface::Backdrop,
         op:     "spin",
         args:   "{}",
      };
      assert!(matches!(super::call(&call), Err(SurfaceError::NotFoundInThisBuild)));
      let state = SurfaceCall {
         op: "state",
         ..call
      };
      let answer: Value = serde_json::from_str(&super::call(&state).expect("state")).expect("json");
      assert_eq!(answer["material"], "none");
   }
}
