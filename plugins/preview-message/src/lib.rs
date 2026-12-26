//! `PreviewMessage`, a port of Vencord's.

use std::cell::RefCell;

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   host::current_user,
   json::Value,
   log::{
      Level,
      write,
   },
   messages::{
      LocalMessage,
      composer_text,
      show_local_as_self,
   },
   surfaces::{
      Listener,
      call,
      listen,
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
      current_place,
      mount,
      toast,
   },
};
use sunbird_sdk::{
   ComposerKind,
   ComposerOp,
   Slot,
   Surface,
};

/// The original's eye, 1.096 times larger.
const EYE: &str = concat!(
   r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="1.05 1.05 21.9 21.9">"##,
   r##"<path fill="currentColor" d="M15.56 11.77c.2-.1.44.02.44.23a4 4 0 1 1-4-4c.21 0 .33.25.2"##,
   r##"3.44a2.5 2.5 0 0 0 3.32 3.32Z"/><path fill="currentColor" fill-rule="evenodd" d="M22.89 "##,
   r##"11.7c.07.2.07.4 0 .6C22.27 13.9 19.1 21 12 21c-7.11 0-10.27-7.11-10.89-8.7a.83.83 0 0 1 "##,
   r##"0-.6C1.73 10.1 4.9 3 12 3c7.11 0 10.27 7.11 10.89 8.7Zm-4.5-3.62A15.11 15.11 0 0 1 20.85"##,
   r##" 12c-.38.88-1.18 2.47-2.46 3.92C16.87 17.62 14.8 19 12 19c-2.8 0-4.87-1.38-6.39-3.08A15."##,
   r##"11 15.11 0 0 1 3.15 12c.38-.88 1.18-2.47 2.46-3.92C7.13 6.38 9.2 5 12 5c2.8 0 4.87 1.38 "##,
   r##"6.39 3.08Z"/></svg>"##,
);

#[derive(Default)]
struct State {
   button:   Option<Node>,
   /// The button in the chat bar, only while there is something to preview.
   mounted:  Option<Mounted>,
   previews: Vec<LocalMessage>,
   _draft:   Option<Listener>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

/// Puts the button in the chat bar, or takes it out.
fn show(on: bool) -> Result<(), String> {
   STATE.with_borrow_mut(|state| {
      if !on {
         state.mounted = None;
      } else if state.mounted.is_none()
         && let Some(button) = &state.button
      {
         let mounted = mount(Slot::ComposerActions.name(), button)
            .map_err(|err| format!("no composer button: {}", err.name()))?;
         state.mounted = Some(mounted);
      }
      Ok(())
   })
}

/// Whether the `draft` a composer event or call has holds any text.
fn has_text(draft: &str) -> bool {
   Value::parse(draft)
      .and_then(|draft| draft.get("text")?.text())
      .is_some_and(|text| !text.trim().is_empty())
}

struct PreviewMessage;

#[sunbird_sdk::plugin(
   grants: [messages, surfaces],
   description: "Lets you preview your message before sending it.",
   version: "1.2.0",
   min_sunbird: "2026.12.25.1200",
   author: "DarkPhilosophy",
)]
impl Plugin for PreviewMessage {
   async fn init() -> Result<(), String> {
      let button = Node::create(
         0,
         &Component::Button(Button {
            label:    "Preview Message".to_owned(),
            icon:     Some(Icon::Svg(EYE.to_owned())),
            style:    ButtonStyle::Icon,
            active:   false,
            disabled: false,
         }),
      )?;
      let composer = Surface::Composer.name();
      let draft = listen(0, composer, ComposerKind::DraftChanged.name(), "null").ok();
      // Where the client tells no drafts, the button always shows.
      let shown = draft.is_none()
         || call(composer, ComposerOp::GetDraft.name(), "{}").is_ok_and(|draft| has_text(&draft));
      STATE.with_borrow_mut(|state| {
         state.button = Some(button);
         state._draft = draft;
      });
      show(shown)
   }

   async fn surface_event(_tag: u32, _area: String, _kind: String, payload: String) {
      if let Err(err) = show(has_text(&payload)) {
         write(Level::Warn, &err);
      }
   }

   async fn ui_event(_tag: u32, event: Event, place: Place) {
      if !matches!(event, Event::Press) {
         return;
      }
      let user = current_user();
      let here = || place.channel == current_place().channel && current_user() == user;
      if !here() {
         return;
      }
      let Some(text) = composer_text() else {
         toast("No message box to preview");
         return;
      };
      if text.trim().is_empty() {
         toast("Nothing to preview yet");
         return;
      }
      if !here() {
         return;
      }
      match show_local_as_self(place, &text) {
         // Kept, as a preview goes once the plugin lets go of it.
         Some(message) => STATE.with_borrow_mut(|state| state.previews.push(message)),
         None => toast("Could not preview here"),
      }
   }
}
