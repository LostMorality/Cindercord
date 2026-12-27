//! Port of Equicord's MessageBurst by port.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/messageBurst

mod draft;
mod recent;

use std::{
   cell::RefCell,
   collections::VecDeque,
};

use exports::sunbird::plugin::{
   discord_write_handler::RequestVerdict,
   messages_handler::Verdict,
};
use recent::Recent;
use sunbird::plugin::{
   discord::{
      Interceptor,
      Method,
      Request,
      Route,
   },
   discord_write::{
      Write,
      WriteMethod,
      intercept_requests,
      send,
   },
   entities::Body,
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      current_user,
      defer,
   },
   log::{
      Level,
      write,
   },
   messages::{
      SendHook,
      hook_send,
      is_preview,
   },
   types::Place,
   ui::{
      copy,
      current_place,
      insert_composer,
      toast,
   },
};
use sunbird_sdk::{
   Api,
   Event,
};

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "timePeriod",
      title = "Time Period",
      description = "The duration of bursts (in seconds).",
      default = 3.0
   )]
   time_period:                  f64,
   #[setting(
      key = "shouldMergeWithAttachment",
      title = "Should Merge With Attachment",
      description = "Should the message be merged if the last message has an attachment?",
      default = false
   )]
   should_merge_with_attachment: bool,
   #[setting(
      key = "useSpace",
      title = "Use Space",
      description = "Whether to add a space between messages when merging instead of new lines.",
      default = false
   )]
   use_space:                    bool,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Send,
   Merge,
   Composer,
   Upload,
   Post,
   Created,
   Updated,
   Deleted,
}

struct Merge {
   /// The account that sent it.
   user:    Option<u64>,
   channel: u64,
   message: u64,
   /// What the message says without `added`.
   before:  String,
   after:   String,
   added:   String,
}

#[derive(Default)]
struct State {
   merges:  VecDeque<Merge>,
   /// Whether merges are being sent, one after another.
   sending: bool,
   _send:   Option<SendHook>,
   _post:   Option<Interceptor>,
   _watch:  Option<draft::Watch>,
   _events: Vec<Subscription>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
}

/// The message in `channel` one sent now goes into.
fn target(channel: u64, options: &Options) -> Option<Recent> {
   #[expect(clippy::cast_precision_loss, reason = "ages are far below 2^53")]
   let fresh = |last: &Recent| last.age_ms() as f64 <= options.time_period * 1000.0;
   recent::last(channel).filter(|last| {
      last.editable
         && !last.named
         && Some(last.author) == current_user()
         && (!last.files || options.should_merge_with_attachment)
         && fresh(last)
   })
}

/// Whether `text` is an edit like `s/old/new`, which is none to merge.
fn is_sed(text: &str) -> bool {
   let mut rest = text.chars();
   rest.next() == Some('s')
      && rest
         .next()
         .is_some_and(|mark| "/|$#@!".contains(mark) && rest.as_str().contains(mark))
}

/// Adds `text` to the last message of `channel`, `false` when it has to go
/// out on its own.
fn merge(channel: u64, text: &str) -> bool {
   if is_sed(text) {
      return false;
   }
   let options = Options::load();
   let Some(last) = target(channel, &options) else {
      return false;
   };
   let after = format!(
      "{}{}{text}",
      last.content,
      if options.use_space { " " } else { "\n" }
   );
   // The next one adds to this text even before Discord told of the edit.
   recent::change(channel, last.id, |message| {
      message.content.clone_from(&after);
      message.edits += 1;
   });
   STATE.with_borrow_mut(|state| {
      state.merges.push_back(Merge {
         user: current_user(),
         channel,
         message: last.id,
         before: last.content,
         after,
         added: text.to_owned(),
      });
   });
   defer(Hook::Merge.into(), 0);
   true
}

/// Sends the edit, `Err` with why it did not go through.
async fn patch(merge: &Merge) -> Result<(), String> {
   if current_user() != merge.user {
      return Err("the account was switched".to_owned());
   }
   let response = send(Write {
      method: WriteMethod::Patch,
      path:   format!("/channels/{}/messages/{}", merge.channel, merge.message),
      body:   Some(format!(r#"{{"content":{}}}"#, merge.after.to_json())),
   })
   .await
   .map_err(|err| format!("{err:?}"))?;
   if (200..300).contains(&response.status) {
      Ok(())
   } else {
      Err(format!("HTTP {}", response.status))
   }
}

/// Gives back a text that never went out, on the clipboard when the message
/// box it was typed in is not the one on screen.
fn restore(merge: &Merge) {
   if current_user() == merge.user
      && current_place().channel == Some(merge.channel)
      && insert_composer(&merge.added).is_ok()
   {
      return;
   }
   copy(&merge.added);
   toast("Unsent message copied to clipboard.");
}

async fn edit(merge: Merge) {
   let result = patch(&merge).await;
   recent::change(merge.channel, merge.message, |message| {
      message.edits = message.edits.saturating_sub(1);
   });
   let Err(reason) = result else {
      return;
   };
   write(Level::Warn, &format!("not merged: {reason}"));
   // The next merge into the message holds this text too, and tries again.
   let retried = STATE.with_borrow_mut(|state| {
      let next = state
         .merges
         .iter_mut()
         .find(|next| next.channel == merge.channel && next.message == merge.message);
      next.is_some_and(|next| {
         let Some(added) = next.after.get(merge.before.len() + 1..) else {
            return false;
         };
         next.added = added.to_owned();
         next.before.clone_from(&merge.before);
         true
      })
   });
   if retried {
      return;
   }
   recent::change(merge.channel, merge.message, |message| {
      if message.content == merge.after {
         message.content.clone_from(&merge.before);
      }
   });
   restore(&merge);
}

struct MessageBurst;

#[sunbird_sdk::plugin(
   platform: "desktop",
   tags: Hook,
   settings: Options,
   grants: [messages, surfaces, gateway, discord_write],
   description: "Merges messages sent within a time period with your previous sent message if no one else sends a message before you.",
   version: "1.0.1",
   min_sunbird: "2026.12.24.1700",
   author: "port",
)]
impl Plugin for MessageBurst {
   async fn init() -> Result<(), String> {
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let events = [
         (Hook::Created, Event::MessageCreate),
         (Hook::Updated, Event::MessageUpdate),
         (Hook::Deleted, Event::MessageDelete),
         (Hook::Deleted, Event::MessageDeleteBulk),
      ]
      .into_iter()
      .map(|(hook, event)| subscribe(hook.into(), event.name(), all))
      .collect::<Result<Vec<_>, _>>()?;
      STATE.set(State {
         _send: Some(hook_send(Hook::Send.into())),
         _post: Some(intercept_requests(Hook::Post.into(), &Route {
            method:   Some(Method::Post),
            endpoint: Api::Messages.into(),
         })),
         _watch: Some(draft::watch()),
         _events: events,
         ..State::default()
      });
      Ok(())
   }

   fn send(_tag: Hook, text: String, place: Place) -> Verdict {
      let Some(channel) = place.channel.filter(|_| !is_preview()) else {
         return Verdict::Keep;
      };
      let replies = draft::take_reply(channel);
      if let Some(sending) = draft::sending() {
         draft::take_upload(channel);
         if sending.alone {
            return Verdict::Keep;
         }
         if sending.extra {
            draft::uploaded(channel);
         }
      } else if replies {
         draft::take_upload(channel);
         return Verdict::Keep;
      }
      // One with files or stickers is left to its request, which still has to
      // go out.
      if !text.is_empty() && !draft::has_upload(channel) && merge(channel, &text) {
         return Verdict::Drop;
      }
      Verdict::Keep
   }

   fn discord_request(tag: Hook, request: Request, body: &Body) -> RequestVerdict {
      let Some(channel) = request.channel else {
         return RequestVerdict::Keep;
      };
      if tag == Hook::Upload {
         draft::uploaded(channel);
         return RequestVerdict::Keep;
      }
      if is_preview() || !draft::take_upload(channel) {
         return RequestVerdict::Keep;
      }
      for message in body.messages() {
         let text = message.content().unwrap_or_default();
         let stickers = message
            .json()
            .get("sticker_ids")
            .is_some_and(|ids| !ids.items().is_empty());
         if !text.is_empty()
            && (stickers || !message.attachments().is_empty())
            && message.reply_to().is_none()
            && merge(channel, &text)
         {
            let _ = message.set_content("");
         }
      }
      RequestVerdict::Keep
   }

   async fn deferred(_tag: Hook, _id: u64) {
      if STATE.with_borrow_mut(|state| std::mem::replace(&mut state.sending, true)) {
         return;
      }
      while let Some(merge) = STATE.with_borrow_mut(|state| state.merges.pop_front()) {
         edit(merge).await;
      }
      STATE.with_borrow_mut(|state| state.sending = false);
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      if tag == Hook::Deleted {
         recent::deleted(payload);
      } else {
         recent::told(payload, tag == Hook::Created).await;
      }
   }

   fn surface_filter(_tag: Hook, _area: String, _kind: String, payload: String) -> Option<String> {
      draft::key_pressed(&payload);
      None
   }

   async fn surface_event(_tag: Hook, _area: String, _kind: String, payload: String) {
      draft::drafted(&payload);
   }
}
