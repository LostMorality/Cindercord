//! Hides single messages on this device until Discord restarts.

use std::{
   cell::RefCell,
   collections::BTreeSet,
};

use exports::sunbird::plugin::rewrite_handler::Verdict;
use sunbird::plugin::{
   discord::{
      self,
      Interceptor,
      Method,
      Request,
      Response,
      Route,
   },
   discord_write::intercept_responses,
   entities::{
      Body,
      Message,
   },
   gateway::{
      Filter,
      Payload,
      Subscription,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   rewrite::{
      enqueue,
      intercept,
   },
   ui::{
      Action,
      Choice,
      MenuSide,
      MessageAction,
      UiError,
      add_message_action,
      toast,
   },
};
use sunbird_sdk::{
   Api,
   Event,
   MenuRow,
};

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Hide,
   Update,
   Page,
}

/// The most messages Discord sends at once.
const MAX_PAGE: usize = 100;

thread_local! {
   static HIDDEN: RefCell<BTreeSet<u64>> = const { RefCell::new(BTreeSet::new()) };
   static ACTION: RefCell<Option<Action>> = const { RefCell::new(None) };
   static UPDATES: RefCell<Option<Subscription>> = const { RefCell::new(None) };
   static PAGES: RefCell<Option<Interceptor>> = const { RefCell::new(None) };
}

fn hidden(id: u64) -> bool {
   HIDDEN.with_borrow(|hidden| hidden.contains(&id))
}

/// Has Discord take a message off the screen and out of its cache, as if it
/// had been deleted.
fn drop_message(channel: u64, id: u64) {
   let payload = format!(r#"{{"id":"{id}","channel_id":"{channel}"}}"#);
   if let Err(err) = enqueue(Event::MessageDelete.name(), &payload) {
      write(
         Level::Warn,
         &format!("hide-messages: dropping a message: {err:?}"),
      );
   }
}

fn id_of(message: &Value) -> Option<u64> {
   message.get("id")?.unsigned()
}

/// The JSON of the messages in `page` that are not hidden.
fn visible(page: &[Value]) -> Vec<String> {
   page
      .iter()
      .filter(|message| !id_of(message).is_some_and(hidden))
      .map(Value::to_text)
      .collect()
}

/// `missing` more messages from past the far end of `page`, since Discord
/// takes a page shorter than it asked for as the end of the channel.
async fn refill(channel: u64, after: bool, page: &[Value], missing: usize) -> Option<Vec<String>> {
   // Discord lists the newest first whichever way it was asked.
   let (direction, edge) = if after {
      ("after", page.first())
   } else {
      ("before", page.last())
   };
   let edge = id_of(edge?)?;
   let response = discord::get(format!(
      "/channels/{channel}/messages?limit={MAX_PAGE}&{direction}={edge}"
   ))
   .await
   .ok()?;
   if !(200..300).contains(&response.status) {
      return None;
   }
   let mut more = visible(&Value::parse(&response.body)?.items());
   if after {
      more.drain(..more.len().saturating_sub(missing));
   } else {
      more.truncate(missing);
   }
   Some(more)
}

struct HideMessages;

#[sunbird_sdk::plugin(
   grants: [rewrite, discord_write],
   description: "Adds Hide message to the message menu, which hides it on this device until Discord restarts",
   version: "0.1.0",
   min_sunbird: "2027.01.02.0130",
   author: "mantikafasi",
   tags: Hook,
)]
impl Plugin for HideMessages {
   async fn init() -> Result<(), String> {
      let action = add_message_action(Hook::Hide.into(), &MessageAction {
         row:         Choice {
            label:  "Hide message".to_owned(),
            icon:   None,
            danger: true,
         },
         priority:    0,
         conditional: false,
         children:    vec![],
      })
      .map_err(|err| err.name())?;
      // Phones have one place for it.
      if let Err(err) = action.place(MenuSide::After, MenuRow::Delete.name())
         && err != UiError::NotOnThisPlatform
      {
         write(
            Level::Warn,
            &format!("hide-messages: the row stays last: {}", err.name()),
         );
      }
      ACTION.set(Some(action));
      UPDATES.set(Some(intercept(
         Hook::Update.into(),
         Event::MessageUpdate.name(),
         Filter {
            channel: None,
            guild:   None,
            author:  None,
         },
      )?));
      PAGES.set(Some(intercept_responses(Hook::Page.into(), &Route {
         method:   Some(Method::Get),
         endpoint: Api::Messages.into(),
      })));
      Ok(())
   }

   async fn message_action(_tag: Hook, _child: Option<u32>, message: &Message) {
      let (Some(id), Some(channel)) = (message.id(), message.channel()) else {
         toast("Message is not available");
         return;
      };
      HIDDEN.with_borrow_mut(|hidden| hidden.insert(id));
      drop_message(channel, id);
   }

   /// An edit or a late embed would otherwise bring a hidden message back.
   fn rewrite(_tag: Hook, payload: &Payload) -> Verdict {
      if id_of(&payload.json()).is_some_and(hidden) {
         Verdict::Drop
      } else {
         Verdict::Keep
      }
   }

   async fn discord_rewrite_response(
      _tag: Hook,
      request: Request,
      status: u16,
      body: &Body,
   ) -> Option<Response> {
      if !(200..300).contains(&status) || HIDDEN.with_borrow(BTreeSet::is_empty) {
         return None;
      }
      let page = Value::parse(&body.text()?)?.items();
      let mut kept = visible(&page);
      let missing = page.len() - kept.len();
      if missing == 0 {
         return None;
      }
      let asked = |name: &str| {
         request
            .query
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
      };
      let limit = asked("limit")
         .and_then(|limit| limit.parse().ok())
         .unwrap_or(50);
      if let Some(channel) = request.channel
         && page.len() >= limit
         && asked("around").is_none()
      {
         let after = asked("after").is_some();
         let more = refill(channel, after, &page, missing)
            .await
            .unwrap_or_default();
         kept.splice(if after { 0..0 } else { kept.len()..kept.len() }, more);
      }
      Some(Response {
         status,
         body: format!("[{}]", kept.join(",")),
      })
   }
}
