use std::{
   cell::RefCell,
   collections::VecDeque,
};

use exports::sunbird::plugin::rewrite_handler::Verdict;
use sunbird::plugin::{
   gateway::{
      Filter,
      Payload,
      Subscription,
   },
   host::current_user,
   json::Value,
   rewrite::intercept,
   surfaces::call,
};
use sunbird_sdk::{
   Event,
   SettingsPagesOp,
   Surface,
};

const OWN_MESSAGES_MAX: usize = 500;
/// Looks of the settings the page has no word for. Older clients leave them out.
const FIELDS: &str = r##"{"fields":{"replyPingWhitelist":{"off_while":{"key":"alwaysPingOnReply","is":true}}}}"##;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "alwaysPingOnReply",
      title = "Always Ping On Reply",
      description = "Always get pinged when someone replies to your messages",
      default = false
   )]
   always_ping_on_reply: bool,
   #[setting(
      key = "replyPingWhitelist",
      title = "Reply Ping Whitelist",
      description = "Comma-separated list of User IDs to always receive reply pings from",
      default = ""
   )]
   reply_ping_whitelist: String,
   #[setting(
      key = "replyPingBlacklist",
      title = "Reply Ping Blacklist",
      description = "Comma-separated list of User IDs to never receive reply pings from",
      default = ""
   )]
   reply_ping_blacklist: String,
}

struct Own {
   message: u64,
   author:  String,
}

thread_local! {
   static HOOK: RefCell<Option<Subscription>> = const { RefCell::new(None) };
   static OWN: RefCell<VecDeque<Own>> = const { RefCell::new(VecDeque::new()) };
}

fn id_of(value: &Value) -> Option<u64> {
   value.get("id")?.unsigned()
}

fn lists(ids: &str, user: u64) -> bool {
   let user = user.to_string();
   ids.split(',').any(|id| id.trim() == user)
}

/// Who wrote the message `message` refers to. Discord quotes that message in a reply, as null once
/// it is deleted, but not in a forward or a pin notice, which refer to one the same way.
fn referenced_author(message: &Value) -> Option<Value> {
   let id = message.get("message_reference")?.get("message_id")?.unsigned()?;
   if let Some(quoted) = message.get("referenced_message") {
      return quoted.get("author");
   }
   OWN.with_borrow(|own| {
      let known = own.iter().find(|known| known.message == id)?;
      Value::parse(&known.author)
   })
}

fn remember(message: &Value, author: &Value) {
   let Some(message) = id_of(message) else {
      return;
   };
   OWN.with_borrow_mut(|own| {
      if own.len() >= OWN_MESSAGES_MAX {
         own.pop_front();
      }
      own.push_back(Own {
         message,
         author: author.to_text(),
      });
   });
}

fn modify_mentions(message: &Value) {
   let (Some(me), Some(author)) = (current_user(), message.get("author")) else {
      return;
   };
   let Some(author_id) = id_of(&author) else {
      return;
   };
   if author_id == me {
      remember(message, &author);
      return;
   }
   let Some(user) = referenced_author(message).filter(|user| id_of(user) == Some(me)) else {
      return;
   };

   let options = Options::load();
   let pings = !lists(&options.reply_ping_blacklist, author_id)
      && (options.always_ping_on_reply || lists(&options.reply_ping_whitelist, author_id));

   let mentions = message
      .get("mentions")
      .map_or_else(Vec::new, |mentions| mentions.items());
   let pinged = mentions.iter().any(|mention| id_of(mention) == Some(me));
   if pings == pinged {
      return;
   }
   let mut mentions: Vec<String> = mentions
      .iter()
      .filter(|mention| id_of(mention) != Some(me))
      .map(Value::to_text)
      .collect();
   if pings {
      mentions.push(user.to_text());
   }
   message.set("mentions", &format!("[{}]", mentions.join(",")));
}

struct ReplyPingControl;

#[sunbird_sdk::plugin(
   settings: Options,
   grants: [rewrite, surfaces],
   description: "Control whether to always or never get pinged on message replies, with whitelist and blacklist features",
   version: "1.0.1",
   author: "ant0n, MrDiamond, Key",
)]
impl Plugin for ReplyPingControl {
   async fn init() -> Result<(), String> {
      let _ = call(
         Surface::SettingsPages.name(),
         SettingsPagesOp::StyleFields.name(),
         FIELDS,
      );
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      HOOK.set(Some(intercept(0, Event::MessageCreate.name(), all)?));
      Ok(())
   }

   fn rewrite(_tag: u32, payload: &Payload) -> Verdict {
      modify_mentions(&payload.json());
      Verdict::Keep
   }
}
