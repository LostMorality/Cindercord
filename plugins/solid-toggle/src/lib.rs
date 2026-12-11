use std::cell::RefCell;

use exports::sunbird::plugin::ui_handler;
use sunbird::plugin::{
   json::Value as Json,
   log::{
      Level,
      write,
   },
   settings::{
      self,
      Kind,
      Spec,
      Value,
   },
   storage,
   surfaces::{
      Listener,
      call,
      listen,
   },
   tweaks::{
      Held,
      take,
   },
   types::{
      Icon,
      Place,
   },
   ui::{
      Button,
      ButtonStyle,
      Component,
      Mounted,
      Node,
      mount,
   },
};
use sunbird_sdk::{
   SettingsPagesKind,
   SettingsPagesOp,
   Slot,
   Surface,
   Tweak,
};

/// The setting a first version kept the choice in, read once to carry it over.
const SOLID: &str = "solid";
/// Where the choice is kept, so the eye button and the settings row share it.
const STORED: &str = "solid";
const TOGGLE: &str = "toggle";
/// The eye button's id beside the close button of Discord's settings.
const BUTTON_ID: &str = "solid-toggle";

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Header,
   SettingsHeader,
}

/// Where the eye button sits.
enum Eye {
   /// Beside the close button of Discord's settings, as the original's.
   Settings { _pressed: Listener },
   /// In the app header, for builds whose settings header can't take buttons.
   Header { node: Node, _mounted: Mounted },
}

#[derive(Default)]
struct State {
   solid: bool,
   held:  Option<Held>,
   eye:   Option<Eye>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

/// The eye's label and icon, slashed while panels are solid, like the
/// original's button.
fn look(solid: bool) -> (&'static str, &'static str) {
   if solid {
      ("Show see-through", "EyeSlash")
   } else {
      ("Solid backgrounds", "Eye")
   }
}

fn header_button(solid: bool) -> Component {
   let (label, icon) = look(solid);
   Component::Button(Button {
      label:    label.to_owned(),
      icon:     Some(Icon::Mana(icon.to_owned())),
      style:    ButtonStyle::Icon,
      active:   solid,
      disabled: false,
   })
}

/// Quotes `text` as a JSON string.
fn quoted(text: &str) -> String {
   let mut out = String::with_capacity(text.len() + 2);
   out.push('"');
   for c in text.chars() {
      match c {
         '"' => out.push_str("\\\""),
         '\\' => out.push_str("\\\\"),
         c if c.is_control() => out.push_str(&format!("\\u{:04x}", u32::from(c))),
         c => out.push(c),
      }
   }
   out.push('"');
   out
}

/// Adds or replaces the eye beside the settings close button.
fn add_settings_button(solid: bool) -> Result<(), String> {
   let (label, icon) = look(solid);
   let args = format!(
      "{{\"id\":{},\"label\":{},\"icon\":{}}}",
      quoted(BUTTON_ID),
      quoted(label),
      quoted(icon),
   );
   call(
      Surface::SettingsPages.name(),
      SettingsPagesOp::AddHeaderButton.name(),
      &args,
   )
   .map(|_| ())
   .map_err(|err| err.name().to_string())
}

fn remove_settings_button() {
   let _ = call(
      Surface::SettingsPages.name(),
      SettingsPagesOp::RemoveHeaderButton.name(),
      &format!("{{\"id\":{}}}", quoted(BUTTON_ID)),
   );
}

/// Puts the eye beside the settings close button, or in the app header where
/// this build's settings header takes no buttons.
fn place_eye(solid: bool) -> Option<Eye> {
   let settings = add_settings_button(solid).and_then(|()| {
      listen(
         Hook::SettingsHeader.into(),
         Surface::SettingsPages.name(),
         SettingsPagesKind::HeaderButtonPressed.name(),
         "null",
      )
      .map_err(|err| err.name().to_string())
   });
   match settings {
      Ok(listener) => return Some(Eye::Settings { _pressed: listener }),
      Err(why) => {
         // A button whose press can't be heard would do nothing.
         remove_settings_button();
         write(
            Level::Info,
            &format!("no eye in the settings header ({why}), using the app header"),
         );
      },
   }
   let node = match Node::create(Hook::Header.into(), &header_button(solid)) {
      Ok(node) => node,
      Err(err) => {
         write(Level::Warn, &format!("no eye button: {}", err.name()));
         return None;
      },
   };
   match mount(Slot::HeaderActions.name(), &node) {
      Ok(mounted) => Some(Eye::Header { node, _mounted: mounted }),
      Err(err) => {
         write(Level::Warn, &format!("no eye button: {}", err.name()));
         None
      },
   }
}

fn define(solid: bool) {
   settings::define(&[Spec {
      key:         TOGGLE.to_owned(),
      title:       format!("Solid backgrounds: {}", if solid { "On" } else { "Off" }),
      description: Some(
         "Solid backgrounds: no see-through panels, background art or blur. Same as the eye \
          button."
            .to_owned(),
      ),
      kind:        Kind::Button(None),
   }]);
}

/// The saved choice, or the old switch's for a first run after it.
fn saved() -> bool {
   if let Some(json) = storage::get(STORED) {
      return json.trim() == "true";
   }
   matches!(settings::get(SOLID), Value::Switch(true))
}

/// Holds or lets go of the host's solid surfaces and redraws both controls.
fn apply(solid: bool) {
   let held = if solid {
      match take(Tweak::SolidSurfaces.name()) {
         Ok(held) => Some(held),
         Err(err) => {
            write(
               Level::Warn,
               &format!("solid surfaces unavailable: {}", err.name()),
            );
            None
         },
      }
   } else {
      None
   };
   let settings_eye = STATE.with_borrow_mut(|state| {
      state.solid = solid;
      // Dropping the old hold first lets go before a new one is counted.
      state.held = None;
      state.held = held;
      match &state.eye {
         Some(Eye::Header { node, .. }) => {
            let _ = node.update(&header_button(solid));
            false
         },
         Some(Eye::Settings { .. }) => true,
         None => false,
      }
   });
   if settings_eye && let Err(why) = add_settings_button(solid) {
      write(Level::Warn, &format!("could not redraw the eye: {why}"));
   }
   define(solid);
}

fn toggle() {
   let solid = !STATE.with_borrow(|state| state.solid);
   if let Err(err) = storage::set(STORED, if solid { "true" } else { "false" }) {
      write(Level::Warn, &format!("could not save the choice: {err:?}"));
   }
   apply(solid);
}

struct SolidToggle;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [surfaces],
   description: "Adds an eye button next to the X in settings that turns your theme's see-through panels, background art and blur off and back on, for clean screenshots. Remembers the choice (Desktop)",
   version: "1.1.0",
   author: "Cindercord",
   tags: Hook,
)]
impl Plugin for SolidToggle {
   async fn init() -> Result<(), String> {
      let solid = saved();
      let eye = place_eye(solid);
      STATE.with_borrow_mut(|state| state.eye = eye);
      apply(solid);
      Ok(())
   }

   async fn setting_pressed(key: String) {
      if key == TOGGLE {
         toggle();
      }
   }

   async fn ui_event(tag: Hook, event: ui_handler::Event, _place: Place) {
      if tag == Hook::Header && matches!(event, ui_handler::Event::Press) {
         toggle();
      }
   }

   async fn surface_event(tag: Hook, _area: String, kind: String, payload: String) {
      if tag != Hook::SettingsHeader || kind != SettingsPagesKind::HeaderButtonPressed.name() {
         return;
      }
      let id = Json::parse(&payload)
         .and_then(|json| json.get("id"))
         .and_then(|id| id.text());
      if id.as_deref() == Some(BUTTON_ID) {
         toggle();
      }
   }
}
