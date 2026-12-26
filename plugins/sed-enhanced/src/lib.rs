//! Port of Equicord's SedEnhanced by dawn, Willow and kat.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/sedEnhanced

mod draft;
mod own;

use std::{
   cell::RefCell,
   collections::{
      HashMap,
      HashSet,
      VecDeque,
   },
};

use draft::Reply;
use exports::sunbird::plugin::{
   discord_write_handler::RequestVerdict,
   messages_handler::Verdict,
};
use own::Own;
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
   regex::{
      Pattern,
      PatternFlags,
   },
   types::Place,
};
use sunbird_sdk::{
   Api,
   Event,
};

const SED: &str =
   r"^s([/|$#@!])((?!\1)(?:(?![^\\]\1).)*.|)\1((?!\1)(?:(?![^\\]\1).)*.|)\1?([rgmisudyv]*)$";

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "regexByDefault",
      title = "Regex By Default",
      description = "Inverts the `r` flag, so using the `r` flag enables non-regex mode, and \
                     omitting it uses regex mode.",
      default = false
   )]
   regex_by_default: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Send,
   Run,
   Composer,
   Upload,
   Post,
   Told,
   Deleted,
}

struct Sed {
   find:    String,
   replace: String,
   modes:   String,
}

struct Job {
   /// The account that sent it.
   user:    Option<u64>,
   channel: u64,
   reply:   Option<Reply>,
   sed:     Sed,
}

#[derive(Default)]
struct State {
   sed:     Option<Pattern>,
   jobs:    VecDeque<Job>,
   /// Whether jobs are being done, one after another.
   running: bool,
   /// Messages with files, which their own request settles.
   filed:   HashMap<u64, Job>,
   _send:   Option<SendHook>,
   _post:   Option<Interceptor>,
   _watch:  Option<draft::Watch>,
   _events: Vec<Subscription>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
}

fn parse(text: &str) -> Option<Sed> {
   STATE.with_borrow(|state| {
      let found = state.sed.as_ref()?.find(text).into_iter().next()?;
      let group = |at: usize| {
         let span = (*found.groups.get(at)?)?;
         let from = usize::try_from(span.start).ok()?;
         text
            .get(from..usize::try_from(span.end).ok()?)
            .map(str::to_owned)
      };
      Some(Sed {
         find:    group(1)?,
         replace: group(2)?,
         modes:   group(3)?,
      })
   })
}

/// `text` with the backslashes before `*`, `?`, `+` and `/` off.
fn unescape(text: &str) -> String {
   let mut out = String::with_capacity(text.len());
   let mut chars = text.chars().peekable();
   while let Some(letter) = chars.next() {
      match chars.peek() {
         Some(&next) if letter == '\\' && matches!(next, '*' | '?' | '+' | '/') => {
            out.push(next);
            chars.next();
         },
         _ => out.push(letter),
      }
   }
   out
}

/// A pattern that matches `text` as it is.
fn literal(text: &str) -> String {
   let mut out = String::with_capacity(text.len());
   for letter in text.chars() {
      if r"\^$.*+?()[]{}|/".contains(letter) {
         out.push('\\');
      }
      out.push(letter);
   }
   out
}

/// `content` after `sed`, `None` when its pattern or flags are no regex.
fn apply(sed: &Sed, content: &str) -> Option<String> {
   let has = |flag: char| sed.modes.contains(flag);
   let global = if has('g') {
      PatternFlags::GLOBAL
   } else {
      PatternFlags::empty()
   };
   if has('r') == Options::load().regex_by_default {
      let find = Pattern::parse(&literal(&unescape(&sed.find)), global).ok()?;
      return Some(find.replace(content, &unescape(&sed.replace)));
   }
   let given = sed
      .modes
      .chars()
      .filter(|&flag| flag != 'r')
      .collect::<Vec<_>>();
   if given.iter().collect::<HashSet<_>>().len() != given.len() || has('u') && has('v') {
      return None;
   }
   let mut flags = global;
   for (letter, flag) in [
      ('i', PatternFlags::IGNORE_CASE),
      ('m', PatternFlags::MULTILINE),
      ('s', PatternFlags::DOT_ALL),
      ('u', PatternFlags::UNICODE),
      ('v', PatternFlags::UNICODE),
   ] {
      if has(letter) {
         flags |= flag;
      }
   }
   let find = Pattern::parse(&sed.find, flags).ok()?;
   if !has('y') {
      return Some(find.replace(content, &sed.replace));
   }
   // Sticky: only matches that follow each other from the start count.
   let mut end = 0;
   for found in find.find(content) {
      if found.whole.start != end {
         break;
      }
      end = found.whole.end;
      if !has('g') {
         break;
      }
   }
   let first = find.find(content).first().map(|found| found.whole.start);
   if first != Some(0) {
      return Some(content.to_owned());
   }
   if !has('g') {
      return Some(find.replace(content, &sed.replace));
   }
   let end = usize::try_from(end).ok()?;
   let (matched, rest) = content.split_at_checked(end)?;
   Some(format!("{}{rest}", find.replace(matched, &sed.replace)))
}

async fn target(job: &Job) -> Option<Own> {
   match job.reply {
      Some(reply) if Some(reply.author) != current_user() => None,
      Some(reply) => own::message(job.channel, reply.message).await,
      None => own::last(job.channel).await,
   }
}

async fn run(job: Job) {
   let Some(own) = target(&job).await else {
      return;
   };
   let Some(replaced) = apply(&job.sed, &own.content) else {
      return;
   };
   // A request goes out as whichever account is in front.
   if current_user() != job.user {
      write(Level::Warn, "not changed: another account is signed in");
      return;
   }
   let path = format!("/channels/{}/messages/{}", job.channel, own.id);
   let emptied = replaced.trim().is_empty() && !own.files;
   let request = if emptied {
      Write {
         method: WriteMethod::Delete,
         path,
         body: None,
      }
   } else if replaced != own.content {
      Write {
         method: WriteMethod::Patch,
         path,
         body: Some(format!(r#"{{"content":{}}}"#, replaced.to_json())),
      }
   } else {
      return;
   };
   match send(request).await {
      Ok(response)
         if (200..300).contains(&response.status) && current_user() != job.user =>
      {
         // Those kept are the account's in front.
      },
      // The next edit starts from here, even before Discord told of this one.
      Ok(response) if (200..300).contains(&response.status) => {
         if emptied {
            own::forget(job.channel, &[own.id]);
         } else {
            own::keep(job.channel, Own {
               content: replaced,
               ..own
            });
         }
      },
      Ok(response) => {
         write(
            Level::Warn,
            &format!("not changed: HTTP {}", response.status),
         )
      },
      Err(err) => write(Level::Warn, &format!("not changed: {err:?}")),
   }
}

fn queue(job: Job) {
   STATE.with_borrow_mut(|state| state.jobs.push_back(job));
   defer(Hook::Run.into(), 0);
}

struct SedEnhanced;

#[sunbird_sdk::plugin(
   platform: "desktop",
   tags: Hook,
   settings: Options,
   grants: [messages, surfaces, gateway, discord_write],
   description: "Expands on Discord's rudimentary `sed` support.",
   version: "1.0.0",
   min_sunbird: "2026.12.24.1700",
   author: "dawn, Willow, kat",
)]
impl Plugin for SedEnhanced {
   async fn init() -> Result<(), String> {
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let events = [
         (Hook::Told, Event::MessageCreate),
         (Hook::Told, Event::MessageUpdate),
         (Hook::Deleted, Event::MessageDelete),
         (Hook::Deleted, Event::MessageDeleteBulk),
      ]
      .into_iter()
      .map(|(hook, event)| subscribe(hook.into(), event.name(), all))
      .collect::<Result<Vec<_>, _>>()?;
      let state = State {
         sed: Some(Pattern::parse(SED, PatternFlags::empty())?),
         _send: Some(hook_send(Hook::Send.into())),
         _post: Some(intercept_requests(Hook::Post.into(), &Route {
            method:   Some(Method::Post),
            endpoint: Api::Messages.into(),
         })),
         _watch: Some(draft::watch()),
         _events: events,
         ..State::default()
      };
      STATE.set(state);
      Ok(())
   }

   fn send(_tag: Hook, text: String, place: Place) -> Verdict {
      let Some(channel) = place.channel else {
         return Verdict::Keep;
      };
      let sed = parse(&text);
      if is_preview() {
         return sed.map_or(Verdict::Keep, |_| Verdict::Drop);
      }
      let (reply, files) = (draft::take_reply(channel), draft::take_upload(channel));
      STATE.with_borrow_mut(|state| state.filed.remove(&channel));
      let Some(sed) = sed else {
         return Verdict::Keep;
      };
      let job = Job {
         user: current_user(),
         channel,
         reply,
         sed,
      };
      if files {
         STATE.with_borrow_mut(|state| state.filed.insert(channel, job));
         return Verdict::Keep;
      }
      queue(job);
      Verdict::Drop
   }

   fn discord_request(tag: Hook, request: Request, body: &Body) -> RequestVerdict {
      let Some(channel) = request.channel else {
         return RequestVerdict::Keep;
      };
      if tag == Hook::Upload {
         draft::uploaded(channel);
         return RequestVerdict::Keep;
      }
      if is_preview() {
         return RequestVerdict::Keep;
      }
      let Some(job) = STATE.with_borrow_mut(|state| state.filed.remove(&channel)) else {
         return RequestVerdict::Keep;
      };
      let Some(message) = body
         .messages()
         .into_iter()
         .find(|message| message.content().is_some_and(|text| parse(&text).is_some()))
      else {
         return RequestVerdict::Keep;
      };
      // The files still go out, without the text. Those uploaded may have been
      // taken off the message since.
      let kept = !message.attachments().is_empty() && message.set_content("").is_ok();
      queue(job);
      if kept {
         RequestVerdict::Keep
      } else {
         RequestVerdict::Drop
      }
   }

   async fn deferred(_tag: Hook, _id: u64) {
      if STATE.with_borrow_mut(|state| std::mem::replace(&mut state.running, true)) {
         return;
      }
      while let Some(job) = STATE.with_borrow_mut(|state| state.jobs.pop_front()) {
         run(job).await;
      }
      STATE.with_borrow_mut(|state| state.running = false);
   }

   async fn account_switched(_user: u64) {
      own::clear();
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      if tag == Hook::Deleted {
         own::deleted(payload);
      } else {
         own::told(payload);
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
