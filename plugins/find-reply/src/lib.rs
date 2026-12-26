use std::{
   cell::RefCell,
   collections::{
      BTreeMap,
      HashSet,
   },
};

use sunbird::plugin::{
   discord::{
      Endpoint,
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
   log::{
      Level,
      write,
   },
   stores::{
      Cell,
      sql,
   },
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::Icon,
   ui::{
      Action,
      Choice,
      HoverAction,
      HoverButton,
      MessageAction,
      add_hover_button,
      add_message_action,
      open_url,
      toast,
   },
};
use sunbird_sdk::{
   Api,
   ComposerKind,
   ComposerOp,
   Event,
   NoticesOp,
   Surface,
   ToastKind,
   toast_args,
};

const ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20"><path d="M 7 3 L 7 11 C 7 11 7 12 6 12 L 5 12 C 4 12 4 12 4.983 13.115 L 8.164 17.036 C 9 18 9 18 9.844 17.018 L 12.991 13.277 C 14 12 14 12 13.006 11.985 L 12 12 C 12 12 11 12 11 11 L 11 3 C 11 2 11 2 10 2 L 8 2 C 7 2 7 2 7 3"/></svg>"#;

/// A reply's `Message::type`; crossposts and pins carry a reference too.
const REPLY: u64 = 19;
/// The most messages kept, past which the oldest half goes.
const MAX_KEPT: usize = 60_000;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "includePings",
      title = "Include Pings",
      description = "Will also search for messages that @ the author directly",
      default = false
   )]
   include_pings:  bool,
   #[setting(
      key = "includeAuthor",
      title = "Include Author",
      description = "Will also search for messages that reply to the author in general, not just that exact message",
      default = false
   )]
   include_author: bool,
   #[setting(
      key = "hideButtonIfNoReply",
      title = "Hide Button If No Reply",
      description = "Hides the button if there are no replies to the message",
      default = true
   )]
   hide_button:    bool,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Jump,
   Added,
   Removed,
   History,
   Pager,
}

/// What the search needs of a message the client has loaded.
struct Kept {
   author:   Option<u64>,
   reply_to: Option<u64>,
   /// Users its text pings as `<@id>`.
   pings:    Vec<u64>,
}

/// The replies the pager goes through.
struct Found {
   guild:   Option<u64>,
   channel: u64,
   replies: Vec<u64>,
   /// The reply opened last, for clients that draw no pager.
   message: u64,
   at:      usize,
}

#[derive(Default)]
struct State {
   /// By channel, then message, so a channel's messages are in order.
   kept:       BTreeMap<(u64, u64), Kept>,
   found:      Option<Found>,
   _jump:      Option<HoverAction>,
   _action:    Option<Action>,
   _hooks:     Vec<Subscription>,
   _history:   Vec<Interceptor>,
   _listeners: Vec<Listener>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

fn id_at(json: &Value, path: &[&str]) -> Option<u64> {
   let mut value = json.get(path.first()?)?;
   for key in &path[1..] {
      value = value.get(key)?;
   }
   value.unsigned()
}

/// The users `text` pings as `<@id>`, the only form the original looks for.
fn pings(text: &str) -> Vec<u64> {
   text
      .split("<@")
      .skip(1)
      .filter_map(|rest| rest.split_once('>')?.0.parse().ok())
      .collect()
}

fn keep(state: &mut State, channel: u64, id: u64, kept: Kept) {
   state.kept.insert((channel, id), kept);
   if state.kept.len() > MAX_KEPT {
      let mut ids = state.kept.keys().map(|&(_, id)| id).collect::<Vec<_>>();
      let (_, &mut middle, _) = ids.select_nth_unstable(MAX_KEPT / 2);
      state.kept.retain(|&(_, id), _| id >= middle);
   }
}

fn remember(json: &Value) {
   let (Some(id), Some(channel)) = (id_at(json, &["id"]), id_at(json, &["channel_id"])) else {
      return;
   };
   // An edit can come without its author, and changes nothing kept but pings.
   let author = id_at(json, &["author", "id"]);
   let text = json.get("content").and_then(|content| content.text());
   STATE.with_borrow_mut(|state| {
      let old = state.kept.remove(&(channel, id));
      let (old_author, old_reply, old_pings) = old
         .map_or((None, None, Vec::new()), |old| (old.author, old.reply_to, old.pings));
      keep(state, channel, id, Kept {
         author:   author.or(old_author),
         reply_to: id_at(json, &["message_reference", "message_id"])
            .filter(|_| json.get("type").and_then(|kind| kind.unsigned()).is_none_or(|kind| kind == REPLY))
            .or(old_reply),
         pings:    text.map_or(old_pings, |text| pings(&text)),
      });
   });
}

/// Keeps what the client has cached from before the plugin started.
async fn load() -> Result<(), String> {
   let rows = sql(
      "SELECT CAST(json_extract(j, '$.channel_id') AS TEXT), CAST(json_extract(j, '$.id') AS \
       TEXT), CAST(json_extract(j, '$.author.id') AS TEXT), CASE WHEN COALESCE(json_extract(j, \
       '$.type'), 19) = 19 THEN CAST(json_extract(j, '$.message_reference.message_id') AS TEXT) END, CASE WHEN \
       json_extract(j, '$.content') LIKE '%<@%' THEN json_extract(j, '$.content') END FROM \
       (SELECT CAST(v AS TEXT) AS j FROM messages) WHERE json_valid(j) AND \
       COALESCE(json_extract(j, '$.deleted'), 0) = 0"
         .to_owned(),
      Vec::new(),
   )
   .await?;
   STATE.with_borrow_mut(|state| {
      for row in rows.rows {
         let mut cells = row.into_iter().map(|cell| {
            match cell {
               Cell::Text(text) => Some(text),
               _ => None,
            }
         });
         let mut next = || cells.next().flatten();
         let id = |text: Option<String>| text.and_then(|text| text.parse::<u64>().ok());
         let (channel, message, author, reply_to) =
            (id(next()), id(next()), id(next()), id(next()));
         let text = next();
         if let (Some(channel), Some(message)) = (channel, message)
            && !state.kept.contains_key(&(channel, message))
         {
            keep(state, channel, message, Kept {
               author,
               reply_to,
               pings: text.map_or_else(Vec::new, |text| pings(&text)),
            });
         }
      }
   });
   Ok(())
}

/// The replies after `target`, oldest first, among `kept`, as the original
/// searches Discord's loaded messages.
fn replies<'a>(
   kept: &'a BTreeMap<(u64, u64), Kept>,
   channel: u64,
   target: u64,
   author: Option<u64>,
   options: &'a Options,
) -> impl Iterator<Item = u64> + 'a {
   kept
      .range((channel, target + 1)..=(channel, u64::MAX))
      .filter(move |(_, message)| {
         message.reply_to == Some(target)
            || author.is_some_and(|author| {
               options.include_pings && message.pings.contains(&author)
                  || options.include_author
                     && message
                        .reply_to
                        .and_then(|to| kept.get(&(channel, to)))
                        .is_some_and(|to| to.author == Some(author))
            })
      })
      .map(|(&(_, id), _)| id)
}

fn show_pager(pages: Option<usize>) -> bool {
   let args = pages.map_or_else(
      || r#"{"pages":null}"#.to_owned(),
      |pages| format!(r#"{{"page":1,"pages":{pages}}}"#),
   );
   call(Surface::Composer.name(), ComposerOp::SetPager.name(), &args).is_ok()
}

/// Opens reply `at` of those found, if there is one.
fn open(at: usize) {
   let url = STATE.with_borrow_mut(|state| {
      let found = state.found.as_mut()?;
      let reply = *found.replies.get(at)?;
      found.at = at;
      let place = found.guild.map_or_else(|| "@me".to_owned(), |guild| guild.to_string());
      Some(format!("discord://-/channels/{place}/{}/{reply}", found.channel))
   });
   if let Some(url) = url
      && let Err(err) = open_url(&url)
   {
      write(Level::Warn, &format!("opening reply: {}", err.name()));
      show(ToastKind::Critical, "Failed to jump to the reply.");
   }
}

/// A toast that looks like `kind`, or a plain one where the client has no others.
fn show(kind: ToastKind, text: &str) {
   if call(
      Surface::Notices.name(),
      NoticesOp::Toast.name(),
      &toast_args(text, kind),
   )
   .is_err()
   {
      toast(text);
   }
}

/// Opens the earliest reply to `message`, and the pager when there are more.
fn jump(message: &Message) {
   let (Some(id), Some(channel)) = (message.id(), message.channel()) else {
      show(ToastKind::Critical, "Couldn't find a reply.");
      return;
   };
   let author = message.author().and_then(|author| author.id());
   let options = Options::load();
   let (count, at) = STATE.with_borrow_mut(|state| {
      let replies = replies(&state.kept, channel, id, author, &options).collect::<Vec<_>>();
      let count = replies.len();
      // Without a pager, pressing again goes on to the next reply.
      let at = state
         .found
         .take()
         .filter(|found| state._listeners.is_empty() && found.message == id)
         .and_then(|found| {
            let last = *found.replies.get(found.at)?;
            replies.iter().position(|&reply| reply > last)
         })
         .unwrap_or(0);
      state.found = (count > 0).then(|| Found {
         guild: message.guild(),
         channel,
         replies,
         message: id,
         at,
      });
      (count, at)
   });
   if count == 0 {
      show(ToastKind::Critical, "Couldn't find a reply.");
      return;
   }
   open(at);
   if count > 1 {
      if STATE.with_borrow(|state| !state._listeners.is_empty()) && show_pager(Some(count)) {
         show(ToastKind::Message, "Use the bottom panel to navigate between replies.");
      } else {
         STATE.with_borrow_mut(|state| state._listeners.clear());
         show(ToastKind::Message, &format!("Reply {} of {count}, press again for the next.", at + 1));
      }
   }
}

struct FindReply;

#[sunbird_sdk::plugin(
   grants: [gateway, discord_read, surfaces],
   description: "Jumps to the earliest reply to a message in a channel (lets you follow past conversations more easily).",
   version: "1.0.1",
   author: "Cindercord",
   tags: Hook,
   settings: Options,
)]
impl Plugin for FindReply {
   async fn init() -> Result<(), String> {
      let row = || {
         Choice {
            label:  "Jump to Reply".to_owned(),
            icon:   Some(Icon::Svg(ICON.to_owned())),
            danger: false,
         }
      };
      let button = add_hover_button(Hook::Jump.into(), &HoverButton {
         row:         row(),
         priority:    0,
         conditional: true,
      });
      // The menu takes over only where the hover bar can't be reached.
      let action = match &button {
         Ok(_) => None,
         Err(err) => {
            write(Level::Info, &format!("no hover bar button: {}", err.name()));
            Some(
               add_message_action(Hook::Jump.into(), &MessageAction {
                  row:         row(),
                  priority:    0,
                  conditional: true,
                  children:    Vec::new(),
               })
               .map_err(|err| format!("no message action: {}", err.name()))?,
            )
         },
      };
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let hooks = [
         (Hook::Added, Event::MessageCreate),
         (Hook::Added, Event::MessageUpdate),
         (Hook::Removed, Event::MessageDelete),
         (Hook::Removed, Event::MessageDeleteBulk),
      ]
      .into_iter()
      .filter_map(|(hook, event)| subscribe(hook.into(), event.name(), all).ok())
      .collect();
      let history = [Api::Messages, Api::Message]
         .into_iter()
         .map(|api| {
            observe(Hook::History.into(), &Route {
               method:   Some(Method::Get),
               endpoint: Endpoint::Named(api.name().to_owned()),
            })
         })
         .collect();
      let listeners =
         listen(Hook::Pager.into(), Surface::Composer.name(), ComposerKind::Popup.name(), "null")
            .map_err(|err| write(Level::Info, &format!("no reply pager: {}", err.name())))
            .into_iter()
            .collect();
      STATE.with_borrow_mut(|state| {
         state._jump = button.ok();
         state._action = action;
         state._hooks = hooks;
         state._history = history;
         state._listeners = listeners;
      });
      if let Err(err) = load().await {
         write(Level::Warn, &format!("reading cached messages: {err}"));
      }
      Ok(())
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      if tag == Hook::Added {
         if let Some(message) = payload.message() {
            remember(&message.json());
         }
         return;
      }
      let json = payload.json();
      let Some(channel) = id_at(&json, &["channel_id"]) else {
         return;
      };
      let ids = json
         .get("ids")
         .map(|ids| ids.items().iter().filter_map(|id| id.unsigned()).collect::<HashSet<_>>())
         .unwrap_or_default()
         .into_iter()
         .chain(id_at(&json, &["id"]));
      STATE.with_borrow_mut(|state| {
         for id in ids {
            state.kept.remove(&(channel, id));
         }
      });
   }

   async fn discord_response(_tag: Hook, _request: Request, status: u16, body: &Body) {
      if (200..300).contains(&status) {
         for message in body.messages() {
            remember(&message.json());
         }
      }
   }

   fn action_visible(_tag: Hook, message: &Message) -> bool {
      let options = Options::load();
      if !options.hide_button {
         return true;
      }
      let (Some(id), Some(channel)) = (message.id(), message.channel()) else {
         return false;
      };
      let author = message.author().and_then(|author| author.id());
      STATE.with_borrow(|state| {
         replies(&state.kept, channel, id, author, &options).next().is_some()
      })
   }

   async fn message_action(_tag: Hook, _child: Option<u32>, message: &Message) {
      jump(message);
   }

   async fn surface_event(_tag: Hook, _area: String, _kind: String, payload: String) {
      let Some(json) = Value::parse(&payload) else {
         return;
      };
      match json.get("action").and_then(|action| action.text()).as_deref() {
         Some("page") => {
            let page = id_at(&json, &["page"]).and_then(|page| usize::try_from(page).ok());
            if let Some(page) = page.filter(|&page| page > 0) {
               open(page - 1);
            }
         },
         Some("page-close") => STATE.with_borrow_mut(|state| state.found = None),
         _ => {},
      }
   }
}
