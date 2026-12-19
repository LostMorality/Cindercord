//! A lens over the picture open in the media viewer, with Equicord's rows for it
//! in the picture context menu.

use std::cell::RefCell;

use sunbird::plugin::{
   json::Value as Json,
   log::{
      Level,
      write,
   },
   settings::{
      Value,
      set,
   },
   surfaces::{
      Listener,
      listen,
   },
   ui::{
      ImageLens,
      Mounted,
      add_image_lens,
   },
};
use sunbird_sdk::{
   MenusKind,
   Surface,
};

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "saveZoomValues",
      title = "Save Zoom Values",
      description = "Remember the zoom and lens size after each press",
      default = true
   )]
   save:     bool,
   #[setting(
      key = "invertScroll",
      title = "Invert Scroll",
      description = "Scroll up to zoom in or enlarge the lens",
      default = true
   )]
   inverted: bool,
   #[setting(
      key = "nearestNeighbour",
      title = "Nearest Neighbour",
      description = "Show pixels without smoothing (Windows only)",
      default = false
   )]
   nearest:  bool,
   #[setting(
      key = "square",
      title = "Square",
      description = "Make the lens square",
      default = false
   )]
   square:   bool,
   #[setting(
      key = "zoom",
      title = "Zoom",
      description = "Magnification",
      min = 1.0,
      max = 50.0,
      step = 0.25,
      default = 2.0
   )]
   zoom:     f64,
   #[setting(
      key = "size",
      title = "Size",
      description = "Lens width in pixels",
      min = 50.0,
      max = 1000.0,
      step = 10.0,
      default = 100.0
   )]
   size:     f64,
   #[setting(
      key = "zoomSpeed",
      title = "Zoom Speed",
      description = "Change per wheel notch",
      min = 0.1,
      max = 5.0,
      step = 0.1,
      default = 0.5
   )]
   speed:    f64,
}

/// A number setting the menu offers, at the steps Equicord's slider marks.
struct Slider {
   key:     &'static str,
   label:   &'static str,
   markers: &'static [f64],
   suffix:  &'static str,
   value:   fn(&Options) -> f64,
}

const SLIDERS: [Slider; 3] = [
   Slider {
      key:     "zoom",
      label:   "Zoom",
      markers: &[1.0, 5.0, 10.0, 20.0, 30.0, 40.0, 50.0],
      suffix:  "x",
      value:   |options| options.zoom,
   },
   Slider {
      key:     "size",
      label:   "Lens Size",
      markers: &[50.0, 100.0, 250.0, 500.0, 750.0, 1000.0],
      suffix:  "",
      value:   |options| options.size,
   },
   Slider {
      key:     "zoomSpeed",
      label:   "Zoom Speed",
      markers: &[0.1, 0.5, 1.0, 2.0, 3.0, 4.0, 5.0],
      suffix:  "",
      value:   |options| options.speed,
   },
];

const TAG_ROWS: u32 = 0;
const TAG_PRESSED: u32 = 1;

thread_local! {
   static LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
   static MOUNTED: RefCell<Option<Mounted>> = const { RefCell::new(None) };
}

fn mount(options: &Options) -> Result<(), String> {
   let lens = |nearest| {
      add_image_lens(0, ImageLens {
         zoom: options.zoom,
         size: options.size,
         speed: options.speed,
         inverted: options.inverted,
         square: options.square,
         nearest,
      })
   };
   let mounted = match lens(options.nearest) {
      Err(_) if options.nearest => lens(false),
      result => result,
   };
   MOUNTED.set(Some(mounted.map_err(|err| err.name().to_owned())?));
   Ok(())
}

/// `value` with at most three decimals and no trailing zeros.
fn number_text(value: f64) -> String {
   let text = format!("{value:.3}");
   text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// The picture menu's rows. Every text here is plain ASCII of our own, so it
/// goes into the JSON as it is.
fn rows(options: &Options) -> String {
   let on_off = |on: bool| if on { "On" } else { "Off" };
   let mut rows = vec![
      format!(
         r#"{{"id":"square","label":"Square Lens: {}"}}"#,
         on_off(options.square)
      ),
      format!(
         r#"{{"id":"nearestNeighbour","label":"Nearest Neighbour: {}"}}"#,
         on_off(options.nearest)
      ),
   ];
   for Slider { key, label, markers, suffix, value } in &SLIDERS {
      let children = markers
         .iter()
         .map(|marker| {
            let text = number_text(*marker);
            format!(r#"{{"id":"{text}","label":"{text}{suffix}"}}"#)
         })
         .collect::<Vec<_>>()
         .join(",");
      rows.push(format!(
         r#"{{"id":"{key}","label":"{label}: {}{suffix}","children":[{children}]}}"#,
         number_text(value(options))
      ));
   }
   format!("[{}]", rows.join(","))
}

/// Whether the picture menu is on a picture: it also serves links.
fn on_picture(payload: &str) -> bool {
   Json::parse(payload)
      .and_then(|payload| payload.get("target"))
      .and_then(|target| target.text())
      .is_some_and(|target| target == "image")
}

/// Saves the row's choice, which calls `setting_changed`.
fn pressed(id: &str, child: Option<&str>) {
   let options = Options::load();
   let value = match id {
      "square" => Value::Switch(!options.square),
      "nearestNeighbour" => Value::Switch(!options.nearest),
      _ => {
         match child.and_then(|child| child.parse().ok()) {
            Some(number) => Value::Number(number),
            None => return,
         }
      },
   };
   if !set(id, &value) {
      write(Level::Warn, &format!("saving {id} failed"));
   }
}

struct ImageZoom;

#[sunbird_sdk::plugin(
   platform: ["windows-x86_64", "linux-x86_64"],
   settings: Options,
   grants: [surfaces],
   description: "Hold the left mouse button over an image or GIF in the media viewer. Scroll to zoom, or hold Shift and scroll to resize the lens.",
   version: "1.1.0",
   min_sunbird: "2026.12.19.2012",
   author: "Aria",
)]
impl Plugin for ImageZoom {
   async fn init() -> Result<(), String> {
      let menus = Surface::Menus.name();
      let only = r#"{"target":"image"}"#;
      let menu = listen(TAG_ROWS, menus, MenusKind::Rows.name(), only).and_then(|rows| {
         listen(TAG_PRESSED, menus, MenusKind::Pressed.name(), only).map(|pressed| [rows, pressed])
      });
      match menu {
         Ok(menu) => LISTENERS.set(menu.into()),
         Err(err) => write(Level::Info, &format!("no picture menu: {}", err.name())),
      }
      mount(&Options::load())
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      if let Err(err) = mount(&options) {
         write(Level::Warn, &format!("no lens: {err}"));
      }
   }

   async fn lens_changed(_tag: u32, zoom: f64, size: f64) {
      let options = Options::load();
      if options.save {
         if options.zoom.to_bits() != zoom.to_bits() {
            set("zoom", &Value::Number(zoom));
         }
         if options.size.to_bits() != size.to_bits() {
            set("size", &Value::Number(size));
         }
      }
   }

   fn surface_filter(_tag: u32, _area: String, _kind: String, payload: String) -> Option<String> {
      Some(if on_picture(&payload) {
         rows(&Options::load())
      } else {
         "[]".to_owned()
      })
   }

   async fn surface_event(_tag: u32, _area: String, _kind: String, payload: String) {
      let Some(payload) = Json::parse(&payload) else {
         return;
      };
      let Some(id) = payload.get("id").and_then(|id| id.text()) else {
         return;
      };
      let child = payload.get("child").and_then(|child| child.text());
      pressed(&id, child.as_deref());
   }
}
