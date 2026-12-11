//! Equicord's ImageZoom: a magnifying lens over pictures in the media viewer
//! with its settings, and the picture context menu that changes them (square
//! lens, nearest neighbour, zoom, lens size and zoom speed).
//!
//! The lens is drawn by the host through `ui.set-media-lens`; a build that
//! cannot draw it still keeps the menu and settings, and logs why once. The
//! menu's choices are kept in storage on top of the settings page, and a
//! change on the page drops the menu's choice for that setting.

use std::cell::RefCell;

use sunbird::plugin::{
   json::Value,
   log::{
      Level,
      write,
   },
   storage,
   surfaces::{
      Listener,
      listen,
   },
   ui::{
      MediaLens,
      Mounted,
      set_media_lens,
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
      title = "Save zoom values",
      description = "Whether to save zoom and lens size values",
      default = true
   )]
   save_zoom_values:  bool,
   #[setting(
      key = "invertScroll",
      title = "Invert scroll",
      description = "Invert scroll",
      default = true
   )]
   invert_scroll:     bool,
   #[setting(
      key = "nearestNeighbour",
      title = "Nearest neighbour",
      description = "Use Nearest Neighbour Interpolation when scaling images",
      default = false
   )]
   nearest_neighbour: bool,
   #[setting(
      key = "square",
      title = "Square lens",
      description = "Make the lens square",
      default = false
   )]
   square:            bool,
   #[setting(
      key = "zoom",
      title = "Zoom",
      description = "Zoom of the lens (1 to 50)",
      default = 2.0
   )]
   zoom:              f64,
   #[setting(
      key = "size",
      title = "Lens size",
      description = "Radius / Size of the lens (50 to 1000)",
      default = 100.0
   )]
   size:              f64,
   #[setting(
      key = "zoomSpeed",
      title = "Zoom speed",
      description = "How fast the zoom / lens size changes (0.1 to 5)",
      default = 0.5
   )]
   zoom_speed:        f64,
}

/// A slider setting the menu offers, with the original's range and markers.
#[derive(Clone, Copy)]
struct Slider {
   key:     &'static str,
   label:   &'static str,
   min:     f64,
   max:     f64,
   markers: &'static [f64],
   suffix:  &'static str,
}

const ZOOM: Slider = Slider {
   key:     "zoom",
   label:   "Zoom",
   min:     1.0,
   max:     50.0,
   markers: &[1.0, 5.0, 10.0, 20.0, 30.0, 40.0, 50.0],
   suffix:  "x",
};

const SIZE: Slider = Slider {
   key:     "size",
   label:   "Lens Size",
   min:     50.0,
   max:     1000.0,
   markers: &[50.0, 100.0, 250.0, 500.0, 750.0, 1000.0],
   suffix:  "",
};

const SPEED: Slider = Slider {
   key:     "zoomSpeed",
   label:   "Zoom Speed",
   min:     0.1,
   max:     5.0,
   markers: &[0.1, 0.5, 1.0, 2.0, 3.0, 4.0, 5.0],
   suffix:  "",
};

const SLIDERS: [Slider; 3] = [ZOOM, SIZE, SPEED];

/// Storage keys of the menu's choices, by setting key.
fn stored_key(key: &str) -> String {
   format!("menu.{key}")
}

const TAG_ROWS: u32 = 0;
const TAG_PRESSED: u32 = 1;

thread_local! {
   static LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
   static LENS: RefCell<Option<Mounted>> = const { RefCell::new(None) };
   /// Set once the host refused the lens, so it is not asked again.
   static NO_LENS: RefCell<bool> = const { RefCell::new(false) };
}

/// The settings with the menu's choices on top.
struct Effective {
   options: Options,
}

impl Effective {
   fn load() -> Self {
      let mut options = Options::load();
      let flag = |key: &str, value: &mut bool| {
         if let Some(saved) = storage::get(&stored_key(key)) {
            match saved.trim() {
               "true" => *value = true,
               "false" => *value = false,
               _ => {},
            }
         }
      };
      flag("square", &mut options.square);
      flag("nearestNeighbour", &mut options.nearest_neighbour);
      let number = |slider: Slider, value: &mut f64| {
         if let Some(saved) = storage::get(&stored_key(slider.key))
            && let Ok(saved) = saved.trim().parse::<f64>()
         {
            *value = saved;
         }
         *value = clamp(slider, *value);
      };
      number(ZOOM, &mut options.zoom);
      number(SIZE, &mut options.size);
      number(SPEED, &mut options.zoom_speed);
      Self { options }
   }

   fn slider(&self, slider: Slider) -> f64 {
      match slider.key {
         "zoom" => self.options.zoom,
         "size" => self.options.size,
         _ => self.options.zoom_speed,
      }
   }

   fn lens(&self) -> MediaLens {
      let options = &self.options;
      MediaLens {
         zoom:              options.zoom as f32,
         size:              options.size.round() as u32,
         square:            options.square,
         nearest_neighbour: options.nearest_neighbour,
         invert_scroll:     options.invert_scroll,
         zoom_speed:        options.zoom_speed as f32,
         save_zoom:         options.save_zoom_values,
      }
   }
}

fn clamp(slider: Slider, value: f64) -> f64 {
   if value.is_finite() {
      value.clamp(slider.min, slider.max)
   } else {
      slider.min
   }
}

/// `value` with at most three decimals and no trailing zeros.
fn number_text(value: f64) -> String {
   let text = format!("{value:.3}");
   text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// Puts the lens up with the current values, replacing the one held.
fn apply_lens() {
   if NO_LENS.with_borrow(|refused| *refused) {
      return;
   }
   LENS.set(None);
   match set_media_lens(Effective::load().lens()) {
      Ok(mounted) => LENS.set(Some(mounted)),
      Err(err) => {
         NO_LENS.set(true);
         write(
            Level::Info,
            &format!(
               "no lens in the media viewer: {}; the menu still works",
               err.name()
            ),
         );
      },
   }
}

fn quote(text: &str) -> String {
   let mut out = String::with_capacity(text.len() + 2);
   out.push('"');
   for ch in text.chars() {
      match ch {
         '"' => out.push_str("\\\""),
         '\\' => out.push_str("\\\\"),
         ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
         ch => out.push(ch),
      }
   }
   out.push('"');
   out
}

fn on_off(on: bool) -> &'static str {
   if on { "On" } else { "Off" }
}

/// The rows the picture menu gets.
fn rows() -> String {
   let effective = Effective::load();
   let mut rows = vec![
      format!(
         r#"{{"id":"square","label":{}}}"#,
         quote(&format!(
            "Square Lens: {}",
            on_off(effective.options.square)
         ))
      ),
      format!(
         r#"{{"id":"nearestNeighbour","label":{}}}"#,
         quote(&format!(
            "Nearest Neighbour: {}",
            on_off(effective.options.nearest_neighbour)
         ))
      ),
   ];
   for slider in SLIDERS {
      let children = slider
         .markers
         .iter()
         .map(|marker| {
            let text = number_text(*marker);
            format!(
               r#"{{"id":{},"label":{}}}"#,
               quote(&text),
               quote(&format!("{text}{}", slider.suffix))
            )
         })
         .collect::<Vec<_>>()
         .join(",");
      rows.push(format!(
         r#"{{"id":{},"label":{},"children":[{children}]}}"#,
         quote(slider.key),
         quote(&format!(
            "{}: {}{}",
            slider.label,
            number_text(effective.slider(slider)),
            slider.suffix
         ))
      ));
   }
   format!("[{}]", rows.join(","))
}

/// Whether the picture menu is on something the lens works on: not a link,
/// which Discord's picture menu also serves.
fn on_picture(payload: &str) -> bool {
   Value::parse(payload)
      .and_then(|payload| payload.get("target"))
      .and_then(|target| target.text())
      .is_some_and(|target| target == "image")
}

fn store(key: &str, json: &str) {
   if let Err(err) = storage::set(&stored_key(key), json) {
      write(Level::Warn, &format!("keeping {key}: {err:?}"));
   }
}

fn pressed(id: &str, child: Option<&str>) {
   let effective = Effective::load();
   match id {
      "square" => {
         store(
            id,
            if effective.options.square {
               "false"
            } else {
               "true"
            },
         )
      },
      "nearestNeighbour" => {
         store(
            id,
            if effective.options.nearest_neighbour {
               "false"
            } else {
               "true"
            },
         );
      },
      key => {
         let Some(slider) = SLIDERS.iter().copied().find(|slider| slider.key == key) else {
            return;
         };
         let Some(value) = child.and_then(|child| child.parse::<f64>().ok()) else {
            return;
         };
         store(key, &number_text(clamp(slider, value)));
      },
   }
   apply_lens();
}

struct ImageZoom;

#[sunbird_sdk::plugin(
   settings: Options,
   platform: "desktop",
   grants: [surfaces],
   description: "Lets you zoom in to images and gifs. Use scroll wheel to zoom in and shift + scroll wheel to increase lens radius / size",
   version: "0.2.0",
   author: "Cindercord",
)]
impl Plugin for ImageZoom {
   async fn init() -> Result<(), String> {
      let menus = Surface::Menus.name();
      let options = r#"{"target":"image"}"#;
      let menu = listen(TAG_ROWS, menus, MenusKind::Rows.name(), options).and_then(|rows| {
         listen(TAG_PRESSED, menus, MenusKind::Pressed.name(), options)
            .map(|pressed| [rows, pressed])
      });
      match menu {
         Ok(menu) => LISTENERS.set(menu.into()),
         Err(err) => write(Level::Info, &format!("no picture menu: {}", err.name())),
      }
      apply_lens();
      let menu = LISTENERS.with_borrow(|listeners| !listeners.is_empty());
      let lens = LENS.with_borrow(Option::is_some);
      if !menu && !lens {
         return Err(
            "not-found-in-this-build: needs the media viewer lens or the picture menu".to_owned(),
         );
      }
      Ok(())
   }

   async fn setting_changed(key: OptionsKey, _settings: Options) {
      let key = match key {
         OptionsKey::Square => Some("square"),
         OptionsKey::NearestNeighbour => Some("nearestNeighbour"),
         OptionsKey::Zoom => Some("zoom"),
         OptionsKey::Size => Some("size"),
         OptionsKey::ZoomSpeed => Some("zoomSpeed"),
         OptionsKey::SaveZoomValues | OptionsKey::InvertScroll => None,
      };
      if let Some(key) = key {
         storage::delete(&stored_key(key));
      }
      apply_lens();
   }

   fn surface_filter(_tag: u32, _area: String, _kind: String, payload: String) -> Option<String> {
      Some(if on_picture(&payload) {
         rows()
      } else {
         "[]".to_owned()
      })
   }

   async fn surface_event(_tag: u32, _area: String, _kind: String, payload: String) {
      let Some(payload) = Value::parse(&payload) else {
         return;
      };
      let Some(id) = payload.get("id").and_then(|id| id.text()) else {
         return;
      };
      let child = payload.get("child").and_then(|child| child.text());
      pressed(&id, child.as_deref());
   }
}
