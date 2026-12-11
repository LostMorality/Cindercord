use std::{
   cell::RefCell,
   collections::{
      HashMap,
      HashSet,
      VecDeque,
   },
};

use sunbird::plugin::{
   discord::{
      Interceptor,
      Method,
      Request,
      Route,
      observe,
   },
   entities::{
      Body,
      Message,
   },
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::defer,
   json::Value,
   stores::find_message,
   ui::{
      Action,
      Choice as UiChoice,
      Decorator,
      MessageAction,
      Piece,
      Rendered,
      add_message_action,
      decorate,
   },
};
use sunbird_sdk::{
   Api,
   Decoration,
   Event,
};

const PREVIEW_CHARS: usize = 20;
const MAX_MESSAGES: usize = 4000;
/// Discord sends at most ten embeds on a message.
const MAX_VIDEOS: usize = 10;
const COLLAPSED: u32 = 0;
const EXPANDED: u32 = 1;
const LOOKUP: u32 = 0;
const TOGGLE_ONLY: u32 = 0;

#[derive(Default)]
struct Descriptions {
   texts:    HashMap<u64, Vec<String>>,
   seen:     HashSet<u64>,
   order:    VecDeque<u64>,
   pending:  HashSet<u64>,
   expanded: HashSet<(u64, usize)>,
}

impl Descriptions {
   fn put(&mut self, id: u64, texts: Vec<String>) -> bool {
      self.pending.remove(&id);
      if self.seen.insert(id) {
         self.order.push_back(id);
         while self.order.len() > MAX_MESSAGES {
            if let Some(oldest) = self.order.pop_front() {
               self.seen.remove(&oldest);
               self.texts.remove(&oldest);
               self.expanded.retain(|(key, _)| *key != oldest);
            }
         }
      }
      if texts.is_empty() {
         if self.texts.remove(&id).is_none() {
            return false;
         }
         self.expanded.retain(|(key, _)| *key != id);
         return true;
      }
      let count = texts.len();
      let changed = self.texts.insert(id, texts.clone()).is_none_or(|previous| previous != texts);
      self.expanded.retain(|(key, slot)| *key != id || *slot < count);
      changed
   }

   fn long_slots(&self, id: u64) -> Vec<usize> {
      self.texts.get(&id).map_or_else(Vec::new, |texts| {
         texts
            .iter()
            .enumerate()
            .filter(|(_, text)| is_long(text))
            .map(|(slot, _)| slot)
            .collect()
      })
   }
}

struct Hooks {
   _create:    Subscription,
   _update:    Subscription,
   _history:   Interceptor,
   _actions:   Vec<Action>,
   decorators: Vec<Decorator>,
}

thread_local! {
   static STATE: RefCell<Descriptions> = RefCell::new(Descriptions::default());
   static HOOKS: RefCell<Option<Hooks>> = const { RefCell::new(None) };
}

fn redraw(id: u64) {
   HOOKS.with_borrow(|hooks| {
      if let Some(hooks) = hooks.as_ref() {
         for decorator in &hooks.decorators {
            decorator.invalidate(Some(id));
         }
      }
   });
}

/// None when the JSON carries no `embeds` key (a partial update); otherwise the
/// descriptions of its video embeds in order, which may be none.
fn video_descriptions(json: &Value) -> Option<Vec<String>> {
   let embeds = json.get("embeds")?;
   Some(
      embeds
         .items()
         .into_iter()
         .filter(|embed| {
            embed
               .get("type")
               .and_then(|kind| kind.text())
               .is_some_and(|kind| kind == "video")
         })
         .filter_map(|embed| embed.get("description").and_then(|text| text.text()))
         .map(|text| text.trim().to_owned())
         .filter(|text| !text.is_empty())
         .take(MAX_VIDEOS)
         .collect(),
   )
}

fn record_json(id: u64, json: &Value) {
   let Some(texts) = video_descriptions(json) else {
      return;
   };
   if STATE.with_borrow_mut(|state| state.put(id, texts)) {
      redraw(id);
   }
}

fn record(message: &Message) {
   if let Some(id) = message.id() {
      record_json(id, &message.json());
   }
}

fn preview(text: &str) -> String {
   let mut chars = text.chars();
   let head = chars.by_ref().take(PREVIEW_CHARS).collect::<String>();
   if chars.next().is_some() {
      format!("{head}...")
   } else {
      head
   }
}

fn is_long(text: &str) -> bool {
   text.chars().nth(PREVIEW_CHARS).is_some()
}

fn piece(text: String) -> Rendered {
   Rendered {
      pieces: vec![Piece {
         text,
         color: None,
         icons: vec![],
      }],
      tint:   None,
   }
}

fn row(label: String) -> MessageAction {
   MessageAction {
      row:         UiChoice {
         label,
         icon: None,
         danger: false,
      },
      priority:    0,
      conditional: true,
      children:    vec![],
   }
}

/// The description slot action `tag` toggles on message `id`, if it shows there.
fn slot_for(tag: u32, id: u64) -> Option<usize> {
   let longs = STATE.with_borrow(|state| state.long_slots(id));
   match tag {
      TOGGLE_ONLY => (longs.len() == 1).then(|| longs[0]),
      numbered => {
         let slot = usize::try_from(numbered).ok()? - 1;
         (longs.len() > 1 && longs.contains(&slot)).then_some(slot)
      },
   }
}

struct YoutubeDescription;

#[sunbird_sdk::plugin(
   grants: [gateway, discord_read],
   description: "Shows the description of each video embed under the message, shortened until you expand it from the message menu",
   version: "0.2.0",
   author: "Cindercord",
)]
impl Plugin for YoutubeDescription {
   async fn init() -> Result<(), String> {
      let all = || {
         Filter {
            channel: None,
            guild:   None,
            author:  None,
         }
      };
      let create = subscribe(0, Event::MessageCreate.name(), all())?;
      let update = subscribe(0, Event::MessageUpdate.name(), all())?;
      let history = observe(0, &Route {
         method:   Some(Method::Get),
         endpoint: Api::Messages.into(),
      });
      let mut decorators = Vec::with_capacity(MAX_VIDEOS * 2);
      for slot in 0..MAX_VIDEOS {
         let base = u32::try_from(slot * 2).unwrap_or_default();
         let priority = i32::try_from(slot).unwrap_or_default();
         decorators.push(decorate(
            base + COLLAPSED,
            Decoration::MessageContent.name(),
            priority,
         )?);
         decorators.push(decorate(
            base + EXPANDED,
            Decoration::MessageContentMarkup.name(),
            priority,
         )?);
      }
      let mut actions = vec![add_message_action(
         TOGGLE_ONLY,
         &row("Toggle description".to_owned()),
      )?];
      for slot in 1..=MAX_VIDEOS {
         actions.push(add_message_action(
            u32::try_from(slot).unwrap_or_default(),
            &row(format!("Toggle description {slot}")),
         )?);
      }
      HOOKS.set(Some(Hooks {
         _create: create,
         _update: update,
         _history: history,
         _actions: actions,
         decorators,
      }));
      Ok(())
   }

   async fn gateway_event(_tag: u32, payload: &Payload) {
      if let Some(message) = payload.message() {
         record(&message);
      }
   }

   async fn discord_response(_tag: u32, _request: Request, status: u16, body: &Body) {
      if status != 200 {
         return;
      }
      for message in body.messages() {
         record(&message);
      }
   }

   async fn deferred(_tag: u32, id: u64) {
      if STATE.with_borrow(|state| state.seen.contains(&id)) {
         return;
      }
      let texts = find_message(id)
         .await
         .and_then(|message| video_descriptions(&message.json()))
         .unwrap_or_default();
      if STATE.with_borrow_mut(|state| !state.seen.contains(&id) && state.put(id, texts)) {
         redraw(id);
      }
   }

   fn action_visible(tag: u32, message: &Message) -> bool {
      let Some(id) = message.id() else {
         return false;
      };
      if !STATE.with_borrow(|state| state.texts.contains_key(&id)) {
         record(message);
      }
      slot_for(tag, id).is_some()
   }

   async fn message_action(tag: u32, _child: Option<u32>, message: &Message) {
      let Some(id) = message.id() else {
         return;
      };
      record(message);
      let Some(slot) = slot_for(tag, id) else {
         return;
      };
      STATE.with_borrow_mut(|state| {
         if !state.expanded.remove(&(id, slot)) {
            state.expanded.insert((id, slot));
         }
      });
      redraw(id);
   }

   fn render(tag: u32, id: u64) -> Option<Rendered> {
      let slot = usize::try_from(tag / 2).ok()?;
      let kind = tag % 2;
      let lookup = STATE.with_borrow_mut(|state| {
         !state.seen.contains(&id) && slot == 0 && kind == COLLAPSED && state.pending.insert(id)
      });
      if lookup {
         defer(LOOKUP, id);
      }
      STATE.with_borrow(|state| {
         if !state.seen.contains(&id) {
            return None;
         }
         let text = state.texts.get(&id)?.get(slot)?;
         let open = !is_long(text) || state.expanded.contains(&(id, slot));
         match kind {
            EXPANDED if open => Some(piece(text.clone())),
            COLLAPSED if !open => Some(piece(preview(text))),
            _ => None,
         }
      })
   }
}
