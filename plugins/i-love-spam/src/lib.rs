use std::cell::RefCell;

use exports::sunbird::plugin::rewrite_handler;
use sunbird::plugin::{
   discord::{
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
   rewrite::intercept,
};
use sunbird_sdk::{
   Api,
   Event,
};

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Message,
   Response,
}

/// Discord's `SPAMMER` user flag, which marks an author as a likely spammer.
const SPAMMER: u64 = 1 << 20;

thread_local! {
   static HOOKS: RefCell<Vec<Subscription>> = const { RefCell::new(Vec::new()) };
   static INTERCEPTORS: RefCell<Vec<Interceptor>> = const { RefCell::new(Vec::new()) };
}

/// Clears the spammer bit from the `author` of `message`.
fn clear_author(message: &Value) {
   let Some(author) = message.get("author") else {
      return;
   };
   for key in ["public_flags", "flags"] {
      let Some(flags) = author.get(key).and_then(|value| value.unsigned()) else {
         continue;
      };
      if flags & SPAMMER != 0 && !author.set(key, &(flags & !SPAMMER).to_string()) {
         write(Level::Warn, &format!("could not clear author {key}"));
      }
   }
}

fn clear_message(message: &Message) {
   clear_author(&message.json());
   if let Some(referenced) = message.referenced() {
      clear_author(&referenced.json());
   }
   for snapshot in message.snapshots() {
      clear_author(&snapshot.json());
   }
}

struct ILoveSpam;

#[sunbird_sdk::plugin(
   grants: [rewrite, discord_write],
   description: "Do not hide messages from 'likely spammers'",
   version: "1.0.1",
   author: "Cindercord",
   tags: Hook,
)]
impl Plugin for ILoveSpam {
   async fn init() -> Result<(), String> {
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let hooks = vec![
         intercept(Hook::Message.into(), Event::MessageCreate.name(), all)?,
         intercept(Hook::Message.into(), Event::MessageUpdate.name(), all)?,
      ];
      HOOKS.set(hooks);
      let interceptors = [Api::Messages, Api::Message, Api::Search, Api::Pins]
         .into_iter()
         .map(|api| {
            intercept_responses(Hook::Response.into(), &Route {
               method:   Some(Method::Get),
               endpoint: api.into(),
            })
         })
         .collect();
      INTERCEPTORS.set(interceptors);
      Ok(())
   }

   fn rewrite(_tag: Hook, payload: &Payload) -> rewrite_handler::Verdict {
      if let Some(message) = payload.message() {
         clear_message(&message);
      } else {
         clear_author(&payload.json());
      }
      rewrite_handler::Verdict::Keep
   }

   async fn discord_rewrite_response(
      _tag: Hook,
      _request: Request,
      status: u16,
      body: &Body,
   ) -> Option<Response> {
      if (200..300).contains(&status) {
         for message in body.messages() {
            clear_message(&message);
         }
      }
      None
   }
}
