//! `SilentMessageToggle`, a port of Vencord's.

use std::cell::{
   Cell,
   RefCell,
};

use exports::sunbird::plugin::{
   discord_write_handler::RequestVerdict,
   ui_handler::Event as UiEvent,
};
use sunbird::plugin::{
   discord::{
      Interceptor,
      Method,
      Request,
      Route,
   },
   discord_write::intercept_requests,
   entities::{
      Body,
      MessageFlags,
   },
   host::defer,
   json::Value,
   log::{
      Level,
      write,
   },
   messages::is_preview,
   settings::{
      self,
      Kind,
      Spec,
      SwitchSpec,
   },
   storage,
   surfaces::{
      Listener,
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
      mount,
   },
};
use sunbird_sdk::{
   Api,
   ComposerKind,
   Slot,
   Surface,
};

/// Storage: whether the next message goes out silently.
const SILENT: &str = "silent";
/// Storage: the settings of the plugin's earlier page were carried over.
const MOVED: &str = "movedSettings";
/// The type of a message reference that forwards a message.
const FORWARD: u64 = 1;

/// The original's bell, its 1.2 times larger drawing cut into the view box.
macro_rules! bell {
   ($before:literal, $after:literal) => {
      concat!(
         r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="2 2 20 20">"##,
         $before,
         r##"<path fill="currentColor" d="M18 10.7101C15.1085 9.84957 13 7.17102 13 4c0-.30736.01"##,
         r##"98-.6101.0582-.907C12.7147 3.03189 12.3611 3 12 3 8.686 3 6 5.686 6 9v5c0 1.657-1.3"##,
         r##"44 3-3 3v1h18v-1c-1.656 0-3-1.343-3-3v-3.2899ZM8.55493 19c.693 1.19 1.96897 2 3.444"##,
         r##"97 2s2.752-.81 3.445-2H8.55493ZM18.2624 5.50209 21 2.5V1h-4.9651v1.49791h2.4411L16 "##,
         r##"5.61088V7h5V5.50209h-2.7376Z"/>"##,
         $after,
         "</svg>"
      )
   };
}

const BELL: &str = bell!("", "");
/// Struck through in red, with a gap cut around the line.
const STRUCK: &str = bell!(
   r##"<defs><mask id="cut" maskUnits="userSpaceOnUse" x="0" y="0" width="24" height="24"><path fill="#fff" d="M0 0h24v24H0Z"/><path stroke="#000" stroke-width="5.99068" d="M0 24 24 0"/></mask></defs><g mask="url(#cut)">"##,
   r##"</g><path class="status-danger" fill="#f23f43" d="m21.178 1.70703 1.414 1.414L4.12103 21.593l-1.414-1.415L21.178 1.70703Z"/>"##
);

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Persist {
   #[choice(value = "none", label = "Don't persist (reset on channel change)")]
   None,
   #[choice(value = "channels", label = "Persist between channels")]
   Channels,
   #[choice(value = "restarts", label = "Persist between channels and restarts")]
   Restarts,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "persistState",
      title = "Persist State",
      description = "How to persist the silent message toggle state",
      default = Persist::None
   )]
   persist_state: Persist,
   #[setting(
      key = "autoDisable",
      title = "Auto Disable",
      description = "Automatically disable the silent message toggle again after sending one",
      default = true
   )]
   auto_disable:  bool,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Button,
   Draft,
   Send,
}

#[derive(Default)]
struct State {
   button: Option<(Node, Mounted)>,
   /// Tells the open channel, where the client does.
   draft:  Option<Listener>,
   _send:  Option<Interceptor>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
   static ON: Cell<bool> = const { Cell::new(false) };
   /// The channel whose message box is open.
   static OPEN: Cell<Option<u64>> = const { Cell::new(None) };
}

fn button(silent: bool) -> Component {
   let (label, icon) = if silent {
      ("Disable Silent Message", BELL)
   } else {
      ("Enable Silent Message", STRUCK)
   };
   Component::Button(Button {
      label:    label.to_owned(),
      icon:     Some(Icon::Svg(icon.to_owned())),
      style:    ButtonStyle::Icon,
      active:   false,
      disabled: false,
   })
}

fn set_silent(on: bool) {
   if ON.replace(on) == on {
      return;
   }
   if let Err(err) = storage::set(SILENT, if on { "true" } else { "false" }) {
      write(Level::Warn, &format!("saving {SILENT}: {}", err.name()));
   }
   STATE.with_borrow(|state| {
      if let Some((node, _)) = &state.button {
         let _ = node.update(&button(on));
      }
   });
}

/// Takes `channel` as the open one, which turns the toggle off when it is not
/// kept between channels.
fn opened(channel: Option<u64>) {
   if OPEN.replace(channel) != channel && Options::load().persist_state == Persist::None {
      set_silent(false);
   }
}

/// Carries "Send every message silently" of the plugin's earlier settings page
/// over, as a toggle that stays on.
fn move_old() {
   const ALWAYS: &str = "always";
   if storage::get(MOVED).is_some() {
      return;
   }
   let mut specs = Options::specs().to_vec();
   specs.push(Spec {
      key:         ALWAYS.to_owned(),
      title:       ALWAYS.to_owned(),
      description: None,
      kind:        Kind::Switch(SwitchSpec {
         default: false,
         holds:   None,
      }),
   });
   settings::define(&specs);
   if matches!(settings::get(ALWAYS), settings::Value::Switch(true)) {
      settings::set(
         "persistState",
         &settings::Value::Text(Persist::Restarts.as_str().to_owned()),
      );
      settings::set("autoDisable", &settings::Value::Switch(false));
      let _ = storage::set(SILENT, "true");
   }
   Options::define();
   let _ = storage::set(MOVED, "true");
}

struct SilentMessageToggle;

#[sunbird_sdk::plugin(
   tags: Hook,
   settings: Options,
   grants: [discord_write, messages, surfaces],
   description: "Adds a button to the chat bar to toggle sending a silent message.",
   version: "1.2.0",
   min_sunbird: "2026.12.24.1700",
   author: "Lil Poop",
)]
impl Plugin for SilentMessageToggle {
   async fn init() -> Result<(), String> {
      move_old();
      let kept = Options::load().persist_state == Persist::Restarts
         && storage::get(SILENT).as_deref() == Some("true");
      ON.set(kept);
      let node = Node::create(Hook::Button.into(), &button(kept))?;
      let mounted = mount(Slot::ComposerActions.name(), &node)
         .map_err(|err| format!("no chat bar button: {}", err.name()))?;
      let draft = listen(
         Hook::Draft.into(),
         Surface::Composer.name(),
         ComposerKind::DraftChanged.name(),
         "null",
      )
      .ok();
      let requests = intercept_requests(Hook::Send.into(), &Route {
         method:   Some(Method::Post),
         endpoint: Api::Messages.into(),
      });
      STATE.with_borrow_mut(|state| {
         state.button = Some((node, mounted));
         state.draft = draft;
         state._send = Some(requests);
      });
      Ok(())
   }

   async fn setting_changed(key: OptionsKey, options: Options) {
      if key == OptionsKey::PersistState && options.persist_state == Persist::None {
         set_silent(false);
      }
   }

   async fn ui_event(_tag: Hook, event: UiEvent, place: Place) {
      if matches!(event, UiEvent::Press) {
         if place.channel.is_some() {
            OPEN.set(place.channel);
         }
         set_silent(!ON.get());
      }
   }

   async fn surface_event(_tag: Hook, _area: String, _kind: String, payload: String) {
      let channel = Value::parse(&payload).and_then(|draft| draft.get("channel")?.unsigned());
      if channel.is_some() {
         opened(channel);
      }
   }

   async fn deferred(_tag: Hook, _id: u64) {
      set_silent(false);
   }

   fn discord_request(_tag: Hook, request: Request, body: &Body) -> RequestVerdict {
      if !ON.get() || is_preview() {
         return RequestVerdict::Keep;
      }
      let messages = body.messages();
      let forwards = messages.iter().any(|message| {
         message
            .json()
            .get("message_reference")
            .and_then(|reference| reference.get("type")?.unsigned())
            == Some(FORWARD)
      });
      if forwards {
         return RequestVerdict::Keep;
      }
      let options = Options::load();
      if options.persist_state == Persist::None
         && OPEN.get().is_some_and(|open| Some(open) != request.channel)
      {
         // With the open channel known this is another message box, else the
         // toggle was left on in another channel.
         if STATE.with_borrow(|state| state.draft.is_none()) {
            defer(Hook::Send.into(), 0);
         }
         return RequestVerdict::Keep;
      }
      for message in messages {
         let _ = message.set_flags(message.flags() | MessageFlags::SUPPRESS_NOTIFICATIONS);
      }
      if options.auto_disable {
         defer(Hook::Send.into(), 0);
      }
      RequestVerdict::Keep
   }
}
