use std::cell::RefCell;

use exports::sunbird::plugin::ui_handler;
use sunbird::plugin::{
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
   Slot,
   Tweak,
};

/// The setting a first version kept the choice in, read once to carry it over.
const SOLID: &str = "solid";
/// Where the choice is kept, so the header button and the settings row share
/// it.
const STORED: &str = "solid";
const TOGGLE: &str = "toggle";

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Header,
}

#[derive(Default)]
struct State {
   solid:  bool,
   held:   Option<Held>,
   button: Option<(Node, Mounted)>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

/// The eye, slashed while panels are solid, like the original's button.
fn button(solid: bool) -> Component {
   let (label, icon) = if solid {
      ("Show see-through", "EyeSlash")
   } else {
      ("Solid backgrounds", "Eye")
   };
   Component::Button(Button {
      label:    label.to_owned(),
      icon:     Some(Icon::Mana(icon.to_owned())),
      style:    ButtonStyle::Icon,
      active:   solid,
      disabled: false,
   })
}

fn define(solid: bool) {
   settings::define(&[Spec {
      key:         TOGGLE.to_owned(),
      title:       format!("Solid backgrounds: {}", if solid { "On" } else { "Off" }),
      description: Some(
         "No see-through panels, background art or blur. Same as the eye button in the header."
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
   STATE.with_borrow_mut(|state| {
      state.solid = solid;
      // Dropping the old hold first lets go before a new one is counted.
      state.held = None;
      state.held = held;
      if let Some((node, _)) = &state.button {
         let _ = node.update(&button(solid));
      }
   });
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
   grants: [],
   description: "Adds an eye button that turns your theme's see-through panels, background art and blur off and back on, for clean screenshots. Remembers the choice (Desktop)",
   version: "1.0.0",
   author: "Cindercord",
   tags: Hook,
)]
impl Plugin for SolidToggle {
   async fn init() -> Result<(), String> {
      let solid = saved();
      let node = Node::create(Hook::Header.into(), &button(solid))?;
      match mount(Slot::HeaderActions.name(), &node) {
         Ok(mounted) => STATE.with_borrow_mut(|state| state.button = Some((node, mounted))),
         Err(err) => write(Level::Warn, &format!("no header button: {}", err.name())),
      }
      apply(solid);
      Ok(())
   }

   async fn setting_pressed(key: String) {
      if key == TOGGLE {
         toggle();
      }
   }

   async fn ui_event(_tag: Hook, event: ui_handler::Event, _place: Place) {
      if matches!(event, ui_handler::Event::Press) {
         toggle();
      }
   }
}
