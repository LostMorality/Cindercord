use std::{
   cell::RefCell,
   collections::HashMap,
};

use sunbird::plugin::{
   discord::{
      Interceptor,
      Method,
      Request,
      Response,
      Route,
      get,
   },
   discord_write::intercept_responses,
   entities::Body,
   json::{
      Kind,
      Value,
   },
};
use sunbird_sdk::Api;

/// Discord's message type for a reply.
const REPLY: u64 = 19;
/// Lookups one page of messages may wait on, so a page full of old replies still opens quickly.
const LOOKUPS_PER_PAGE: usize = 5;
const CACHE_MAX: usize = 2_000;

/// What a lookup found for a replied-to message.
#[derive(Clone)]
enum Found {
   /// The message as Discord's JSON.
   Loaded(String),
   Deleted,
}

thread_local! {
   static CACHE: RefCell<HashMap<u64, Found>> = RefCell::new(HashMap::new());
   static INTERCEPTOR: RefCell<Option<Interceptor>> = const { RefCell::new(None) };
}

/// The channel and id of the message `message` replies to, when Discord sent no copy of it.
fn missing_reference(message: &Value) -> Option<(u64, u64)> {
   if message.get("type").and_then(|kind| kind.unsigned()) != Some(REPLY)
      || message.get("referenced_message").is_some()
   {
      return None;
   }
   let reference = message.get("message_reference")?;
   // Type 1 is a forward, which carries its own snapshot.
   if reference
      .get("type")
      .and_then(|kind| kind.unsigned())
      .is_some_and(|kind| kind != 0)
   {
      return None;
   }
   let id = reference.get("message_id")?.unsigned()?;
   let channel = reference
      .get("channel_id")
      .and_then(|channel| channel.unsigned())
      .or_else(|| message.get("channel_id")?.unsigned())?;
   Some((channel, id))
}

enum Lookup {
   Found(Found),
   Unknown,
   RateLimited,
}

async fn look_up(channel: u64, id: u64) -> Lookup {
   if let Some(found) = CACHE.with_borrow(|cache| cache.get(&id).cloned()) {
      return Lookup::Found(found);
   }
   let Ok(response) = get(format!("/channels/{channel}/messages?limit=1&around={id}")).await
   else {
      return Lookup::Unknown;
   };
   match response.status {
      200 => {},
      429 => return Lookup::RateLimited,
      _ => return Lookup::Unknown,
   }
   let Some(first) = Value::parse(&response.body).and_then(|list| list.items().into_iter().next())
   else {
      return Lookup::Unknown;
   };
   let found = if first.get("id").and_then(|found| found.unsigned()) == Some(id) {
      Found::Loaded(first.to_text())
   } else {
      // The nearest message is another one, so this one is gone.
      Found::Deleted
   };
   CACHE.with_borrow_mut(|cache| {
      if cache.len() >= CACHE_MAX {
         cache.clear();
      }
      cache.insert(id, found.clone());
   });
   Lookup::Found(found)
}

struct ValidReply;

#[sunbird_sdk::plugin(
   grants: [discord_write],
   description: "Loads replied-to messages Discord left out, so replies stop showing \"could not be loaded\"",
   version: "1.0.0",
   author: "Cindercord",
)]
impl Plugin for ValidReply {
   async fn init() -> Result<(), String> {
      INTERCEPTOR.set(Some(intercept_responses(0, &Route {
         method:   Some(Method::Get),
         endpoint: Api::Messages.into(),
      })));
      Ok(())
   }

   async fn discord_rewrite_response(
      _tag: u32,
      _request: Request,
      status: u16,
      body: &Body,
   ) -> Option<Response> {
      if status != 200 {
         return None;
      }
      let list = body.json()?;
      if list.kind() != Kind::Array {
         return None;
      }
      let items = list.items();
      let wanted = items.iter().filter_map(missing_reference).collect::<Vec<_>>();
      if wanted.is_empty() {
         return None;
      }

      let mut found = HashMap::new();
      let mut asked = 0;
      for (channel, id) in wanted {
         if found.contains_key(&id) {
            continue;
         }
         let cached = CACHE.with_borrow(|cache| cache.contains_key(&id));
         if !cached {
            if asked == LOOKUPS_PER_PAGE {
               continue;
            }
            asked += 1;
         }
         match look_up(channel, id).await {
            Lookup::Found(message) => {
               found.insert(id, message);
            },
            Lookup::Unknown => {},
            Lookup::RateLimited => break,
         }
      }
      if found.is_empty() {
         return None;
      }

      let mut out = String::from("[");
      for (index, item) in items.iter().enumerate() {
         if index > 0 {
            out.push(',');
         }
         let filled = missing_reference(item)
            .and_then(|(_, id)| found.get(&id))
            .and_then(|message| {
               let copy = Value::parse(&item.to_text())?;
               let json = match message {
                  Found::Loaded(json) => json.as_str(),
                  Found::Deleted => "null",
               };
               copy.set("referenced_message", json).then(|| copy.to_text())
            });
         out.push_str(&filled.unwrap_or_else(|| item.to_text()));
      }
      out.push(']');
      Some(Response {
         status,
         body: out,
      })
   }
}
