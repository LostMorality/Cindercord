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
      composer_text_in,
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
      Action,
      Button,
      ButtonStyle,
      Choice as Row,
      Component,
      MenuAction,
      MenuTarget,
      Mounted,
      Node,
      add_attach_action,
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

const LABEL: &str = "Preview Message";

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

#[derive(Clone, Copy, PartialEq, sunbird_sdk::Choice)]
enum Shown {
   #[choice(value = "bar", label = "In the chat bar")]
   Bar,
   #[choice(value = "menu", label = "In the + menu")]
   Menu,
   #[choice(value = "both", label = "In both")]
   Both,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "shown",
      title = "Where Preview shows",
      description = "The + menu takes it on Windows and Linux. Elsewhere it stays in the chat bar",
      default = Shown::Bar
   )]
   shown: Shown,
}

#[derive(Default)]
struct State {
   button:   Option<Node>,
   /// The button in the chat bar, only while there is something to preview.
   mounted:  Option<Mounted>,
   /// The row in the `+` menu.
   row:      Option<Action>,
   /// Whether the chat bar is to have the button.
   in_bar:   bool,
   /// Whether the message box holds any text, as last told.
   text:     bool,
   previews: Vec<LocalMessage>,
   _draft:   Option<Listener>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

/// Puts the button in the chat bar, or takes it out.
fn show() -> Result<(), String> {
   STATE.with_borrow_mut(|state| {
      if !(state.in_bar && state.text) {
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

/// Puts Preview where the user wants it, and in the chat bar where the client
/// has no place for it in the `+` menu.
fn arrange(shown: Shown) -> Result<(), String> {
   STATE.with_borrow_mut(|state| {
      // The one there now goes first, so none shows twice.
      state.row = None;
      if shown != Shown::Bar {
         state.row = add_attach_action(0, &MenuAction {
            row:         Row {
               label:  LABEL.to_owned(),
               // Menus draw Discord's own icons only.
               icon:   Some(Icon::Mana("Eye".to_owned())),
               danger: false,
            },
            priority:    0,
            conditional: false,
            children:    Vec::new(),
         })
         .ok();
      }
      state.in_bar = shown != Shown::Menu || state.row.is_none();
   });
   show()
}

/// Shows what is typed in the message box at `place` as the account's message.
fn preview(place: Place) {
   let user = current_user();
   let Some(text) = place.channel.and_then(composer_text_in) else {
      toast("No message box to preview");
      return;
   };
   if text.trim().is_empty() {
      toast("Nothing to preview yet");
      return;
   }
   if current_user() != user {
      return;
   }
   match show_local_as_self(place, &text) {
      // Kept, as a preview goes once the plugin lets go of it.
      Some(message) => STATE.with_borrow_mut(|state| state.previews.push(message)),
      None => toast("Could not preview here"),
   }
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
   settings: Options,
   description: "Lets you preview your message before sending it.",
   version: "1.2.2",
   min_sunbird: "2027.01.02.0130",
   author: "DarkPhilosophy",
)]
impl Plugin for PreviewMessage {
   async fn init() -> Result<(), String> {
      let button = Node::create(
         0,
         &Component::Button(Button {
            label:    LABEL.to_owned(),
            icon:     Some(Icon::Svg(EYE.to_owned())),
            style:    ButtonStyle::Icon,
            active:   false,
            disabled: false,
         }),
      )?;
      let composer = Surface::Composer.name();
      let draft = listen(0, composer, ComposerKind::DraftChanged.name(), "null").ok();
      // Where the client tells no drafts, the button always shows.
      let text = draft.is_none()
         || call(composer, ComposerOp::GetDraft.name(), "{}").is_ok_and(|draft| has_text(&draft));
      STATE.with_borrow_mut(|state| {
         state.button = Some(button);
         state._draft = draft;
         state.text = text;
      });
      arrange(Options::load().shown)
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      if let Err(why) = arrange(options.shown) {
         toast(&why);
      }
   }

   async fn surface_event(_tag: u32, _area: String, _kind: String, payload: String) {
      STATE.with_borrow_mut(|state| state.text = has_text(&payload));
      if let Err(err) = show() {
         write(Level::Warn, &err);
      }
   }

   async fn menu_action(_tag: u32, _child: Option<u32>, _target: MenuTarget, channel: u64) {
      // Two message boxes on screen are a channel's and its thread's, in one
      // server.
      preview(Place {
         channel: Some(channel),
         ..current_place()
      });
   }

   async fn ui_event(_tag: u32, event: Event, place: Place) {
      if matches!(event, Event::Press) {
         preview(place);
      }
   }
}
