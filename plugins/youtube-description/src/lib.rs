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
   json::Value,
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
const MAX_MESSAGES: usize = 2000;
const COLLAPSED: u32 = 0;
const EXPANDED: u32 = 1;

#[derive(Default)]
struct Descriptions {
   texts:    HashMap<u64, String>,
   order:    VecDeque<u64>,
   expanded: HashSet<u64>,
}

impl Descriptions {
   fn put(&mut self, id: u64, text: String) -> bool {
      match self.texts.insert(id, text.clone()) {
         Some(previous) => previous != text,
         None => {
            self.order.push_back(id);
            while self.order.len() > MAX_MESSAGES {
               if let Some(oldest) = self.order.pop_front() {
                  self.texts.remove(&oldest);
                  self.expanded.remove(&oldest);
               }
            }
            true
         },
      }
   }

   fn drop_id(&mut self, id: u64) -> bool {
      if self.texts.remove(&id).is_none() {
         return false;
      }
      self.order.retain(|key| *key != id);
      self.expanded.remove(&id);
      true
   }
}

struct Hooks {
   _create:    Subscription,
   _update:    Subscription,
   _history:   Interceptor,
   _action:    Action,
   collapsed:  Decorator,
   expanded:   Decorator,
}

thread_local! {
   static STATE: RefCell<Descriptions> = RefCell::new(Descriptions::default());
   static HOOKS: RefCell<Option<Hooks>> = const { RefCell::new(None) };
}

fn redraw(id: u64) {
   HOOKS.with_borrow(|hooks| {
      if let Some(hooks) = hooks.as_ref() {
         hooks.collapsed.invalidate(Some(id));
         hooks.expanded.invalidate(Some(id));
      }
   });
}

/// None when the JSON carries no `embeds` key (a partial update); otherwise the joined
/// descriptions of its video embeds, which may be empty.
fn video_descriptions(json: &Value) -> Option<String> {
   let embeds = json.get("embeds")?;
   let texts = embeds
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
      .collect::<Vec<_>>();
   Some(texts.join("\n\n"))
}

fn record(message: &Message) {
   let Some(id) = message.id() else {
      return;
   };
   let Some(text) = video_descriptions(&message.json()) else {
      return;
   };
   let changed = STATE.with_borrow_mut(|state| {
      if text.is_empty() {
         state.drop_id(id)
      } else {
         state.put(id, text)
      }
   });
   if changed {
      redraw(id);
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

struct YoutubeDescription;

#[sunbird_sdk::plugin(
   grants: [gateway, discord_read],
   description: "Shows the description of video embeds under the message, shortened until you expand it from the message menu",
   version: "0.1.0",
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
      let collapsed = decorate(COLLAPSED, Decoration::MessageContent.name(), 0)?;
      let expanded = decorate(EXPANDED, Decoration::MessageContentMarkup.name(), 0)?;
      let action = add_message_action(0, &MessageAction {
         row:         UiChoice {
            label:  "Toggle description".to_owned(),
            icon:   None,
            danger: false,
         },
         priority:    0,
         conditional: true,
         children:    vec![],
      })?;
      HOOKS.set(Some(Hooks {
         _create: create,
         _update: update,
         _history: history,
         _action: action,
         collapsed,
         expanded,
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

   fn action_visible(_tag: u32, message: &Message) -> bool {
      let Some(id) = message.id() else {
         return false;
      };
      let cached = STATE.with_borrow(|state| state.texts.get(&id).map(|text| is_long(text)));
      match cached {
         Some(long) => long,
         None => {
            record(message);
            STATE.with_borrow(|state| state.texts.get(&id).is_some_and(|text| is_long(text)))
         },
      }
   }

   async fn message_action(_tag: u32, _child: Option<u32>, message: &Message) {
      let Some(id) = message.id() else {
         return;
      };
      record(message);
      let toggled = STATE.with_borrow_mut(|state| {
         if !state.texts.get(&id).is_some_and(|text| is_long(text)) {
            return false;
         }
         if !state.expanded.remove(&id) {
            state.expanded.insert(id);
         }
         true
      });
      if toggled {
         redraw(id);
      }
   }

   fn render(tag: u32, id: u64) -> Option<Rendered> {
      STATE.with_borrow(|state| {
         let text = state.texts.get(&id)?;
         let open = !is_long(text) || state.expanded.contains(&id);
         match tag {
            EXPANDED if open => Some(piece(text.clone())),
            COLLAPSED if !open => Some(piece(preview(text))),
            _ => None,
         }
      })
   }
}
