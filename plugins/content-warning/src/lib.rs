//! Port of Equicord's ContentWarning by camila314.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/contentWarning

mod words;

use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::HashSet,
   fmt::Write as _,
};

use exports::sunbird::plugin::ui_handler::Event as UiEvent;
use sunbird::plugin::{
   appearance::{
      Look,
      LookError,
      element_rules,
   },
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::defer,
   json::Value,
   log::{
      Level,
      write,
   },
   settings::{
      self,
      Field,
      FieldKind,
      Kind,
      SwitchSpec,
      define_page,
   },
   storage,
   stores::drawn_message,
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::Place,
   ui::{
      Decorator,
      Rendered,
      decorate,
   },
};
use sunbird_sdk::{
   Decoration,
   DecorationPart,
   DecorationParts,
   DecorationsKind,
   DecorationsOp,
   Event,
   Pin,
   PinPlace,
   Surface,
   pin_ids,
};

const KEPT: &str = "ContentWarning_words";
const FLAGGED: &str = "flagged";
const ON_CLICK: &str = "onClick";
/// Messages covered at once, the newest drawn.
const MOST: usize = 500;
/// What Discord names the box around a message's text, before its id.
const BOX: &str = "message-content-";
/// Where the host can't blur text it fades until it can't be read, on a patch
/// that shows there is something.
const COVERED: &str = "opacity: 0.06; background: #808080; border-radius: 4px;";
const SHOWN: &str = "opacity: 1; background: #00000000;";
/// What the original's class says, on the text and the pictures in it. The
/// host lifts it while the message paints with a whole percent of opacity,
/// which is how it hears of the pointer.
const FILTER: &str = "filter: blur(5px) brightness(30%);";
const CLEAR: &str = "filter: blur(0px) brightness(100%);";
const AWAY: &str = "opacity: 0.998;";
const OVER: &str = "opacity: 1;";

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Seen,
   Edited,
   Cover,
   Pressed,
}

#[derive(Default)]
struct State {
   /// The messages on screen of late that hold a flagged word.
   flagged:  Vec<u64>,
   /// Those a click showed.
   revealed: HashSet<u64>,
   /// The rules in effect and what they were made of.
   rules:    Option<(String, Look)>,
   presses:  Option<(String, Listener)>,
   /// A call to cover them is on its way.
   waiting:  bool,
}

struct Held {
   seen:    Decorator,
   _edited: Subscription,
}

thread_local! {
   /// The last is the empty box at the end of the list.
   static WORDS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
   static STATE: RefCell<State> = RefCell::default();
   static HELD: RefCell<Option<Held>> = const { RefCell::new(None) };
   /// Whether the host blurs text. Without that it fades until it can't be read.
   static BLURS: Cell<bool> = const { Cell::new(false) };
}

fn load() -> Vec<String> {
   let kept = storage::get(KEPT)
      .and_then(|kept| Value::parse(&kept))
      .map(|kept| {
         kept
            .items()
            .iter()
            .filter_map(Value::text)
            .collect::<Vec<_>>()
      })
      .unwrap_or_default();
   let mut words = kept;
   if words.last().is_none_or(|last| !last.is_empty()) {
      words.push(String::new());
   }
   words
}

fn save() {
   let list = WORDS.with_borrow(|words| {
      words
         .iter()
         .map(|word| word.to_json())
         .collect::<Vec<_>>()
         .join(",")
   });
   if storage::set(KEPT, &format!("[{list}]")).is_err() {
      write(Level::Warn, "the flagged words were not saved");
   }
}

/// Looks at every message on screen again.
fn changed() {
   HELD.with_borrow(|held| {
      if let Some(held) = held {
         held.seen.invalidate(None);
      }
   });
}

fn is_flagged(content: &str) -> bool {
   WORDS.with_borrow(|words| {
      words
         .iter()
         .any(|word| !word.is_empty() && content.contains(word.as_str()))
   })
}

/// Notes whether message `id` is one to cover, and whether that is news.
fn note(id: u64, content: &str) -> bool {
   let flagged = is_flagged(content);
   STATE.with_borrow_mut(|state| {
      let known = state.flagged.iter().position(|&message| message == id);
      match (known, flagged) {
         (Some(at), false) => {
            state.flagged.remove(at);
            state.revealed.remove(&id);
         },
         (None, true) => {
            if state.flagged.len() >= MOST {
               let oldest = state.flagged.remove(0);
               state.revealed.remove(&oldest);
            }
            state.flagged.push(id);
         },
         _ => return false,
      }
      true
   })
}

fn on_click() -> bool {
   matches!(settings::get(ON_CLICK), settings::Value::Switch(true))
}

/// The rules where the host can blur text. `bared` are the ones a click
/// showed, which ease to their own look.
fn blurred(covered: &[u64], bared: &[u64], hover: bool) -> String {
   let mut css = String::new();
   let every = covered.iter().map(|id| (id, FILTER)).chain(bared.iter().map(|id| (id, CLEAR)));
   for (id, filter) in every {
      let _ = writeln!(css, "#{BOX}{id} {{ {AWAY} }}");
      if hover {
         let _ = writeln!(css, "#{BOX}{id}:hover {{ {OVER} }}");
      }
      let _ = writeln!(css, "#{BOX}{id}::text, #{BOX}{id}::image {{ {filter} }}");
   }
   css
}

fn css(covered: &[u64], hover: bool) -> String {
   let mut css = String::new();
   for id in covered {
      let _ = writeln!(css, "#{BOX}{id} {{ {COVERED} }}");
      if hover {
         let _ = writeln!(css, "#{BOX}{id}:hover {{ {SHOWN} }}");
      }
   }
   css
}

/// Covers the messages to cover now, and has a click on one show it when that
/// is what the setting says.
fn cover() {
   let click = on_click();
   let (covered, rules, presses) = STATE.with_borrow_mut(|state| {
      let covered = state
         .flagged
         .iter()
         .filter(|id| !click || !state.revealed.contains(id))
         .copied()
         .collect::<Vec<_>>();
      (covered, state.rules.take(), state.presses.take())
   });

   let blurs = BLURS.get();
   let bared = if click && blurs {
      STATE.with_borrow(|state| {
         state
            .flagged
            .iter()
            .filter(|id| state.revealed.contains(id))
            .copied()
            .collect::<Vec<_>>()
      })
   } else {
      Vec::new()
   };
   let wanted = if blurs {
      blurred(&covered, &bared, !click)
   } else {
      css(&covered, !click)
   };
   let kept = rules.filter(|(held, _)| *held == wanted);
   let rules = if wanted.is_empty() || kept.is_some() {
      kept
   } else {
      match element_rules(&wanted) {
         Ok(look) => Some((wanted, look)),
         Err(err) => {
            let why = match err {
               LookError::Failed(why) => why,
               LookError::NotOnThisPlatform => "not on this Discord build".to_owned(),
            };
            write(Level::Warn, &format!("messages can't be covered: {why}"));
            None
         },
      }
   };

   let press = Pin {
      on: &format!("{BOX}*"),
      ids: &covered,
      place: PinPlace::Over,
      inset: [Some(0.0); 4],
      fill: true,
      background: Some("#808080"),
      // Over a blurred text it is there for the click alone.
      fade: blurs.then_some([[0.0, 0.0], [1.0, 0.0]]),
      press: true,
      ..Pin::default()
   }
   .json();
   let kept = presses.filter(|(held, _)| *held == press);
   let presses = if !click || covered.is_empty() {
      None
   } else if kept.is_some() {
      kept
   } else {
      listen(
         Hook::Pressed.into(),
         Surface::Decorations.name(),
         DecorationsKind::Pin.name(),
         &press,
      )
      .map_err(|err| {
         write(
            Level::Warn,
            &format!("covered messages take no click: {}", err.name()),
         );
      })
      .ok()
      .map(|listener| (press, listener))
   };
   STATE.with_borrow_mut(|state| {
      state.rules = rules;
      state.presses = presses;
   });
}

struct ContentWarning;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [gateway, surfaces],
   description: "Allows you to specify certain trigger words that will be blurred by default. Hovering/Clicking on the blurred content will reveal it.",
   version: "1.0.0",
   author: "camila314",
   min_sunbird: "2026.12.26.0600",
)]
impl Plugin for ContentWarning {
   async fn init() -> Result<(), String> {
      WORDS.set(load());
      let parts = call(
         Surface::Decorations.name(),
         DecorationsOp::Supports.name(),
         "null",
      );
      BLURS.set(parts.is_ok_and(|parts| DecorationParts::new(parts).has(DecorationPart::TextBlur)));
      let embedded = words::embed(FLAGGED).is_ok();
      define_page(&[
         Field {
            key:         FLAGGED.to_owned(),
            title:       "Flagged Words".to_owned(),
            description: None,
            kind:        if embedded {
               FieldKind::Notice(false)
            } else {
               FieldKind::Basic(Kind::Button(None))
            },
         },
         Field {
            key:         ON_CLICK.to_owned(),
            title:       "On Click".to_owned(),
            description: Some("Only show trigger content on click instead of hover".to_owned()),
            kind:        FieldKind::Basic(Kind::Switch(SwitchSpec {
               default: false,
               holds:   None,
            })),
         },
      ]);
      let seen = decorate(Hook::Seen.into(), Decoration::MessageMark.name(), 0)
         .map_err(|err| format!("no word of the messages drawn: {}", err.name()))?;
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let edited = subscribe(Hook::Edited.into(), Event::MessageUpdate.name(), all)
         .map_err(|err| format!("MESSAGE_UPDATE: {err:?}"))?;
      HELD.set(Some(Held {
         seen,
         _edited: edited,
      }));
      Ok(())
   }

   /// Draws nothing: it is how the messages on screen are known.
   fn render(_tag: u32, id: u64) -> Option<Rendered> {
      let content = drawn_message(id)?.content()?;
      if note(id, &content)
         && !STATE.with_borrow_mut(|state| std::mem::replace(&mut state.waiting, true))
      {
         defer(Hook::Cover.into(), id);
      }
      None
   }

   async fn gateway_event(_tag: u32, payload: &Payload) {
      let Some(message) = payload.message() else {
         return;
      };
      let (Some(id), Some(content)) = (message.id(), message.content()) else {
         return;
      };
      // Of a message never drawn only its drawing tells.
      let known = STATE.with_borrow(|state| state.flagged.contains(&id));
      if (known || is_flagged(&content)) && note(id, &content) {
         cover();
      }
   }

   async fn deferred(_tag: u32, _id: u64) {
      STATE.with_borrow_mut(|state| state.waiting = false);
      cover();
   }

   async fn setting_changed(key: String, _value: settings::Value) {
      if key == ON_CLICK {
         STATE.with_borrow_mut(|state| state.revealed.clear());
         cover();
      }
   }

   async fn setting_pressed(key: String) {
      if key == FLAGGED {
         words::open();
      }
   }

   async fn surface_event(_tag: u32, _area: String, _kind: String, payload: String) {
      let ids = pin_ids(&payload);
      STATE.with_borrow_mut(|state| {
         let shown = state
            .flagged
            .iter()
            .filter(|id| ids.contains(id))
            .copied()
            .collect::<Vec<_>>();
         state.revealed.extend(shown);
      });
      cover();
   }

   async fn ui_event(tag: u32, event: UiEvent, _place: Place) {
      words::event(tag, event);
   }
}
