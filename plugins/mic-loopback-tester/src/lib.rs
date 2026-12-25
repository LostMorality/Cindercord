//! Equicord's `MicLoopbackTester`: a button in the account row that plays your
//! microphone back to you. The host runs Discord's own microphone test, which
//! deafens you to a call meanwhile, and ends it when the plugin lets go of it.

use std::cell::RefCell;

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   log::{
      Level,
      write,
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
   Slot,
   Tweak,
};

// The original's icon, its slash and the gap around the slash.
const WAVES: &str = "M12 3a1 1 0 0 0-1-1h-.06a1 1 0 0 0-.74.32L5.92 7H3a1 1 0 0 0-1 1v8a1 1 0 0 0 1 1h2.92l4.28 4.68a1 1 0 0 0 .74.32H11a1 1 0 0 0 1-1V3ZM15.1 20.75c-.58.14-1.1-.33-1.1-.92v-.03c0-.5.37-.92.85-1.05a7 7 0 0 0 0-13.5A1.11 1.11 0 0 1 14 4.2v-.03c0-.6.52-1.06 1.1-.92a9 9 0 0 1 0 17.5ZM15.16 16.51c-.57.28-1.16-.2-1.16-.83v-.14c0-.43.28-.8.63-1.02a3 3 0 0 0 0-5.04c-.35-.23-.63-.6-.63-1.02v-.14c0-.63.59-1.1 1.16-.83a5 5 0 0 1 0 9.02Z";
const SLASH: &str = "M22.7 2.7a1 1 0 0 0-1.4-1.4l-20 20a1 1 0 1 0 1.4 1.4Z";
const GAP: &str = "M23.27 4.73 19.27 .73 -.27 20.27 3.73 24.27Z";

#[derive(Default)]
struct State {
   button: Option<(Node, Mounted)>,
   /// The running test.
   test:   Option<Held>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
}

/// Red and slashed while the test is off.
fn button(on: bool) -> Component {
   let (style, svg) = if on {
      (
         ButtonStyle::Icon,
         format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill-rule="evenodd" d="{WAVES}"/></svg>"#
         ),
      )
   } else {
      (
         ButtonStyle::Danger,
         format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><mask id="gap"><rect fill="#fff" width="24" height="24"/><path d="{GAP}"/></mask><path mask="url(#gap)" fill-rule="evenodd" d="{WAVES}"/><path d="{SLASH}"/></svg>"##
         ),
      )
   };
   Component::Button(Button {
      label: "Mic Test Loopback".to_owned(),
      icon: Some(Icon::Svg(svg)),
      style,
      active: false,
      disabled: false,
   })
}

struct MicLoopbackTester;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [],
   description: "Adds mic loopback test icon to the user panel",
   version: "1.0.0",
   min_sunbird: "2026.12.24.1700",
   author: "benjii",
)]
impl Plugin for MicLoopbackTester {
   async fn init() -> Result<(), String> {
      let node = Node::create(0, &button(false))?;
      let mounted = mount(Slot::AccountActions.name(), &node)?;
      STATE.with_borrow_mut(|state| state.button = Some((node, mounted)));
      Ok(())
   }

   async fn ui_event(_tag: u32, event: Event, _place: Place) {
      if !matches!(event, Event::Press) {
         return;
      }
      STATE.with_borrow_mut(|state| {
         if state.test.take().is_none() {
            match take(Tweak::MicLoopback.name()) {
               Ok(held) => state.test = Some(held),
               Err(err) => {
                  write(Level::Warn, &format!("no microphone test: {}", err.name()));
               },
            }
         }
         if let Some((node, _)) = &state.button {
            let _ = node.update(&button(state.test.is_some()));
         }
      });
   }
}
