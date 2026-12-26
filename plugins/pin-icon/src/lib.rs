//! Port of Equicord's PinIcon by i am me.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/pinIcon

use std::{
   cell::RefCell,
   collections::VecDeque,
};

use sunbird::plugin::{
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::defer,
   log::{
      Level,
      write,
   },
   stores::drawn_message,
   surfaces::{
      Listener,
      listen,
   },
   ui::{
      Decorator,
      Rendered,
      decorate,
   },
};
use sunbird_sdk::{
   Decoration,
   DecorationsKind,
   Event,
   Pin,
   PinLayer,
   PinPlace,
   Surface,
};

const ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M19.38 11.38a3 3 0 0 0 4.24 0l.03-.03a.5.5 0 0 0 0-.7L13.35.35a.5.5 0 0 0-.7 0l-.03.03a3 3 0 0 0 0 4.24L13 5l-2.92 2.92-3.65-.34a2 2 0 0 0-1.6.58l-.62.63a1 1 0 0 0 0 1.42l9.58 9.58a1 1 0 0 0 1.42 0l.63-.63a2 2 0 0 0 .58-1.6l-.34-3.64L19 11l.38.38ZM9.07 17.07a.5.5 0 0 1-.08.77l-5.15 3.43a.5.5 0 0 1-.63-.06l-.42-.42a.5.5 0 0 1-.06-.63L6.16 15a.5.5 0 0 1 .77-.08l2.14 2.14Z"/></svg>"#;
/// The box Discord draws one message in, which has the message's id beside its
/// name.
const MESSAGE_BOX: &str = "chat-visit-*";
/// Pinned messages kept, more than are ever on screen.
const KEPT: usize = 512;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Drawn,
   Updated,
   Show,
   Icon,
}

#[derive(Default)]
struct State {
   /// The pinned messages seen, oldest first.
   pinned:    VecDeque<u64>,
   /// The icon on each of them.
   icon:      Option<Listener>,
   /// Whether a change of [`Self::pinned`] waits to be shown.
   waiting:   bool,
   decorator: Option<Decorator>,
   hook:      Option<Subscription>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
}

/// Notes whether `message` is pinned, and shows it once Discord is done with
/// what it is doing.
fn learn(message: u64, pinned: bool) {
   let changed = STATE.with_borrow_mut(|state| {
      let at = state.pinned.iter().position(|known| *known == message);
      match (at, pinned) {
         (None, true) => {
            state.pinned.push_back(message);
            if state.pinned.len() > KEPT {
               state.pinned.pop_front();
            }
         },
         (Some(at), false) => {
            state.pinned.remove(at);
         },
         _ => return false,
      }
      !std::mem::replace(&mut state.waiting, true)
   });
   if changed {
      defer(Hook::Show.into(), 0);
   }
}

fn show() {
   let pinned = STATE.with_borrow_mut(|state| {
      state.waiting = false;
      state.pinned.iter().copied().collect::<Vec<_>>()
   });
   let icon = (!pinned.is_empty()).then(|| put_on(&pinned)).transpose();
   match icon {
      Ok(icon) => STATE.with_borrow_mut(|state| state.icon = icon),
      Err(err) => write(Level::Warn, &format!("no pin icons: {err}")),
   }
}

/// The icon in the top right corner of the messages `ids`.
fn put_on(ids: &[u64]) -> Result<Listener, String> {
   let pin = Pin {
      on: MESSAGE_BOX,
      ids,
      place: PinPlace::Over,
      inset: [Some(0.0), Some(0.0), None, None],
      size: Some(16.0),
      icon: &[PinLayer {
         svg:   ICON,
         color: None,
      }],
      color: Some("text-default"),
      ..Pin::default()
   };
   listen(
      Hook::Icon.into(),
      Surface::Decorations.name(),
      DecorationsKind::Pin.name(),
      &pin.json(),
   )
   .map_err(|err| err.name().to_owned())
}

struct PinIcon;

#[sunbird_sdk::plugin(
   platform: "desktop",
   tags: Hook,
   grants: [gateway, surfaces],
   description: "Adds a pin icon to pinned messages",
   version: "1.0.0",
   min_sunbird: "2026.12.26.0600",
   author: "i am me",
)]
impl Plugin for PinIcon {
   async fn init() -> Result<(), String> {
      // Every message Discord draws is asked about here, though nothing is
      // drawn this way.
      let decorator = decorate(Hook::Drawn.into(), Decoration::MessageContent.name(), 0)
         .map_err(|err| format!("can't follow the messages on screen: {}", err.name()))?;
      let hook = subscribe(Hook::Updated.into(), Event::MessageUpdate.name(), Filter {
         channel: None,
         guild:   None,
         author:  None,
      })
      .map_err(|err| format!("can't follow message changes: {}", err.name()))?;
      STATE.with_borrow_mut(|state| {
         state.decorator = Some(decorator);
         state.hook = Some(hook);
      });
      Ok(())
   }

   fn render(_tag: Hook, id: u64) -> Option<Rendered> {
      let pinned = drawn_message(id)?.json().get("pinned")?.boolean()?;
      learn(id, pinned);
      None
   }

   async fn gateway_event(_tag: Hook, payload: &Payload) {
      if let Some(id) = payload.id()
         && let Some(pinned) = payload
            .json()
            .get("pinned")
            .and_then(|pinned| pinned.boolean())
      {
         learn(id, pinned);
      }
   }

   async fn deferred(_tag: Hook, _id: u64) {
      show();
   }
}
