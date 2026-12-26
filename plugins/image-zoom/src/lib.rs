//! A lens over the picture open in the media viewer, with Equicord's rows for
//! it in the menu on that picture, or in the message menu on a picture where
//! the host can't add to that one.

use std::cell::{
   Cell,
   RefCell,
};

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
      call,
      listen,
   },
   ui::{
      ImageLens,
      Mounted,
      add_image_lens,
   },
};
use sunbird_sdk::{
   DecorationPart,
   DecorationParts,
   DecorationsOp,
   MenusKind,
   Surface,
};

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "saveZoomValues",
      title = "Save Zoom Values",
      description = "Whether to save zoom and lens size values",
      default = true
   )]
   save:         bool,
   #[setting(
      key = "invertScroll",
      title = "Invert Scroll",
      description = "Invert scroll",
      default = true
   )]
   inverted:     bool,
   #[setting(
      key = "nearestNeighbour",
      title = "Nearest Neighbour",
      description = "Use Nearest Neighbour Interpolation when scaling images (Windows only)",
      default = false
   )]
   nearest:      bool,
   #[setting(
      key = "square",
      title = "Square",
      description = "Make the lens square",
      default = false
   )]
   square:       bool,
   #[setting(key = "marks:zoom", title = "", description = "1,5,10,20,30,40,50")]
   _zoom_marks:  (),
   #[setting(
      key = "zoom",
      title = "Zoom",
      description = "Zoom of the lens",
      min = 1.0,
      max = 50.0,
      step = 0.25,
      default = 2.0
   )]
   zoom:         f64,
   #[setting(
      key = "marks:size",
      title = "",
      description = "50,100,250,500,750,1000"
   )]
   _size_marks:  (),
   #[setting(
      key = "size",
      title = "Size",
      description = "Radius / Size of the lens",
      min = 50.0,
      max = 1000.0,
      step = 10.0,
      default = 100.0
   )]
   size:         f64,
   #[setting(key = "marks:zoomSpeed", title = "", description = "0.1,0.5,1,2,3,4,5")]
   _speed_marks: (),
   #[setting(
      key = "zoomSpeed",
      title = "Zoom Speed",
      description = "How fast the zoom / lens size changes",
      min = 0.1,
      max = 5.0,
      step = 0.1,
      default = 0.5
   )]
   speed:        f64,
}

/// A number setting the menu offers, on a slider or, in a client whose menus
/// have none, at the steps Equicord's slider marks.
struct Slider {
   key:     &'static str,
   label:   &'static str,
   markers: &'static [f64],
   min:     f64,
   max:     f64,
   /// Whether its values read like `2.000x`.
   times:   bool,
   value:   fn(&Options) -> f64,
}

const SLIDERS: [Slider; 3] = [
   Slider {
      key:     "zoom",
      label:   "Zoom",
      markers: &[1.0, 5.0, 10.0, 20.0, 30.0, 40.0, 50.0],
      min:     1.0,
      max:     50.0,
      times:   true,
      value:   |options| options.zoom,
   },
   Slider {
      key:     "size",
      label:   "Lens Size",
      markers: &[50.0, 100.0, 250.0, 500.0, 750.0, 1000.0],
      min:     50.0,
      max:     1000.0,
      times:   false,
      value:   |options| options.size,
   },
   Slider {
      key:     "zoomSpeed",
      label:   "Zoom Speed",
      markers: &[0.1, 0.5, 1.0, 2.0, 3.0, 4.0, 5.0],
      min:     0.1,
      max:     5.0,
      times:   true,
      value:   |options| options.speed,
   },
];

const TAG_ROWS: u32 = 0;
const TAG_PRESSED: u32 = 1;

thread_local! {
   /// Whether the menus here have sliders.
   static SLIDES: Cell<bool> = const { Cell::new(false) };
   /// Whether the viewer's own menu takes rows, which then go on no other.
   static VIEWER: Cell<bool> = const { Cell::new(false) };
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

/// The picture menu's rows: a checkbox for each switch, and a slider for each
/// number, or its marks and the value it is at where a menu can't hold one. Every text
/// here is plain ASCII of our own, so it goes into the JSON as it is.
fn rows(options: &Options) -> String {
   let mut rows = vec![
      format!(
         r#"{{"id":"square","label":"Square Lens","checked":{},"apart":{}}}"#,
         options.square,
         VIEWER.get()
      ),
      format!(
         r#"{{"id":"nearestNeighbour","label":"Nearest Neighbour","checked":{}}}"#,
         options.nearest
      ),
   ];
   for Slider {
      key,
      label,
      markers,
      min,
      max,
      times,
      value,
   } in &SLIDERS
   {
      if SLIDES.get() {
         let (decimals, unit) = if *times { (3, "x") } else { (0, "") };
         let value = value(options);
         rows.push(format!(
            r#"{{"id":"{key}","label":"{label}","slider":{{"min":{min},"max":{max},"value":{value},"decimals":{decimals},"unit":"{unit}"}}}}"#
         ));
         continue;
      }
      let now = number_text(value(options));
      let mut values = markers.to_vec();
      if !markers.iter().any(|marker| number_text(*marker) == now) {
         values.push(value(options));
         values.sort_by(f64::total_cmp);
      }
      let children = values
         .into_iter()
         .map(|value| {
            let id = number_text(value);
            let label = if *times { format!("{value:.3}x") } else { id.clone() };
            format!(r#"{{"id":"{id}","label":"{label}","checked":{}}}"#, id == now)
         })
         .collect::<Vec<_>>()
         .join(",");
      rows.push(format!(
         r#"{{"id":"{key}","label":"{label}","children":[{children}]}}"#
      ));
   }
   format!("[{}]", rows.join(","))
}

/// Whether the menu is on a picture, and the viewer's where that one takes
/// rows.
fn on_picture(payload: &str) -> bool {
   let Some(payload) = Json::parse(payload) else {
      return false;
   };
   let in_viewer = || {
      payload
         .get("context")
         .and_then(|context| context.get("viewer"))
         .and_then(|viewer| viewer.boolean())
         .unwrap_or(false)
   };
   payload
      .get("target")
      .and_then(|target| target.text())
      .is_some_and(|target| target == "image")
      && (!VIEWER.get() || in_viewer())
}

/// Saves the row's choice, which calls `setting_changed`.
fn pressed(id: &str, number: Option<f64>) {
   let options = Options::load();
   let value = match id {
      "square" => Value::Switch(!options.square),
      "nearestNeighbour" => Value::Switch(!options.nearest),
      _ => {
         match number {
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
   description: "Lets you zoom in to images and gifs. Use scroll wheel to zoom in and shift + scroll wheel to increase lens radius / size",
   version: "1.2.0",
   min_sunbird: "2026.12.19.2012",
   author: "Aria",
)]
impl Plugin for ImageZoom {
   async fn init() -> Result<(), String> {
      let menus = Surface::Menus.name();
      let only = r#"{"target":"image"}"#;
      let supported = call(
         Surface::Decorations.name(),
         DecorationsOp::Supports.name(),
         "{}",
      );
      let parts = supported.map(DecorationParts::new).unwrap_or_default();
      SLIDES.set(parts.has(DecorationPart::MenuSliders));
      VIEWER.set(parts.has(DecorationPart::ViewerMenu));
      let with_sliders = if SLIDES.get() {
         r#"{"target":"image","sliders":true}"#
      } else {
         only
      };
      let menu = listen(TAG_ROWS, menus, MenusKind::Rows.name(), with_sliders).and_then(|rows| {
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
      let number = payload
         .get("value")
         .and_then(|value| value.number())
         .or_else(|| payload.get("child")?.text()?.parse().ok());
      pressed(&id, number);
   }
}
