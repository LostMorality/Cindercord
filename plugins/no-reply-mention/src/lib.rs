use std::{
   cell::RefCell,
   collections::VecDeque,
};

use exports::sunbird::plugin::discord_write_handler;
use sunbird::plugin::{
   discord::{
      Interceptor,
      Method,
      Request,
      Route,
   },
   discord_write::intercept_requests,
   entities::Body,
   host::current_user,
   json::Value,
   log::{
      Level,
      write,
   },
   stores::{
      Cell,
      drawn_message,
      sql,
   },
   surfaces::{
      Listener,
      call,
      listen,
   },
   tweaks::{
      Held,
      take,
   },
   ui::{
      current_place,
      keys_held,
   },
};
use sunbird_sdk::{
   Api,
   ComposerKind,
   ComposerOp,
   Surface,
   Tweak,
};

/// `listen`: the draft's changes and replies as they open.
const DRAFT: u32 = 0;
const REPLY: u32 = 1;

/// What the listed users and roles are.
#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Listed {
   #[choice(value = "false", label = "Do not ping the listed users / roles")]
   Exempt,
   #[choice(value = "true", label = "Only ping the listed users / roles")]
   Pinged,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "userList",
      title = "User List",
      description = "List of user ids to allow or exempt pings for (separated by commas or spaces)",
      default = "1234567890123445,1234567890123445",
      multiline
   )]
   user_list:           String,
   #[setting(
      key = "roleList",
      title = "Role List",
      description = "List of role ids to allow or exempt pings for (separated by commas or spaces)",
      default = "1234567890123445,1234567890123445",
      multiline
   )]
   role_list:           String,
   #[setting(
      key = "shouldPingListed",
      title = "Should Ping Listed",
      description = "Behaviour",
      default = Listed::Pinged
   )]
   should_ping_listed:  Listed,
   #[setting(
      key = "inverseShiftReply",
      title = "Inverse Shift Reply",
      description = "Invert Discord's shift replying behaviour (enable to make shift reply \
                     mention user)",
      default = false
   )]
   inverse_shift_reply: bool,
   #[setting(
      key = "dmMentionToggle",
      title = "Dm Mention Toggle",
      description = "Show the reply mention toggle in DMs and group DMs",
      default = true
   )]
   dm_mention_toggle:   bool,
}

/// A reply opened in the message box.
struct Reply {
   message: u64,
   author:  u64,
   /// Whether Shift was held as it opened.
   shift:   bool,
   /// The author's roles in the server it is in.
   roles:   Vec<u64>,
   /// Whether it pinged as the filter had it open. The box shows and switches
   /// that one, so it goes out as it stands.
   opened:  Option<bool>,
}

/// Replies remembered, as each channel can have one open.
const REPLIES_MAX: usize = 64;

#[derive(Default)]
struct State {
   /// The reply open now, so a draft typed under it is no new one.
   open:      Option<u64>,
   /// The newest last.
   replies:   VecDeque<Reply>,
   /// Discord's own switch, which has replies open with their ping off where
   /// the client can't ask about each.
   held:      Option<Held>,
   _hook:     Option<Interceptor>,
   _listener: Option<Listener>,
   _opening:  Option<Listener>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

fn lists(ids: &str, id: u64) -> bool {
   ids.split(|c: char| !c.is_ascii_digit())
      .any(|listed| listed.parse() == Ok(id))
}

/// Whether replying to `author` pings them.
fn should_mention(options: &Options, author: Option<u64>, roles: &[u64], shift: bool) -> bool {
   let listed = author.is_some_and(|author| lists(&options.user_list, author))
      || roles.iter().any(|role| lists(&options.role_list, *role));
   let exempt = listed == (options.should_ping_listed == Listed::Pinged);
   if options.inverse_shift_reply {
      shift != exempt
   } else {
      !shift && exempt
   }
}

/// The roles of `user` in the server on screen, none outside servers.
async fn roles_of(user: u64) -> Vec<u64> {
   let Some(guild) = current_place().guild else {
      return Vec::new();
   };
   let member = sql(
      "SELECT CAST(v AS TEXT) FROM members WHERE k = ? LIMIT 1".to_owned(),
      vec![format!("{guild:020}:{user:020}")],
   )
   .await;
   let rows = match member {
      Ok(member) => member.rows,
      Err(err) => {
         write(
            Level::Warn,
            &format!("reading the member replied to: {err}"),
         );
         return Vec::new();
      },
   };
   let Some(Cell::Text(member)) = rows.first().and_then(|row| row.first()) else {
      return Vec::new();
   };
   Value::parse(member)
      .and_then(|member| member.get("roles"))
      .map(|roles| roles.items().iter().filter_map(Value::unsigned).collect())
      .unwrap_or_default()
}

/// Whether the reply bar shows the switch for the ping, which Discord leaves
/// out of private channels.
fn show_toggle(options: &Options, shown: bool, private: bool, own: bool) -> bool {
   shown || (options.dm_mention_toggle && private && !own)
}

/// Keeps `reply` in place of an older one to the same message.
fn remember(reply: Reply) {
   STATE.with_borrow_mut(|state| {
      state.replies.retain(|held| held.message != reply.message);
      if state.replies.len() >= REPLIES_MAX {
         state.replies.pop_front();
      }
      state.replies.push_back(reply);
   });
}

/// Answers whether the reply that is opening pings and shows the switch.
fn opening(payload: &str) -> Option<String> {
   let reply = Value::parse(payload)?;
   let id = |name: &str| reply.get(name)?.unsigned();
   let (channel, message, author) = (id("channel")?, id("message")?, id("author")?);
   let flag = |name: &str| reply.get(name).and_then(|flag| flag.boolean()).unwrap_or(false);
   let options = Options::load();
   let shift = flag("shift");
   // The roles are only read once it is open, see `noted`, and known already
   // when it is opened again.
   let roles = STATE.with_borrow(|state| {
      let held = state.replies.iter().find(|held| held.message == message);
      held.map(|held| held.roles.clone()).unwrap_or_default()
   });
   let mention = should_mention(&options, Some(author), &roles, shift);
   let place = current_place();
   let private = place.channel == Some(channel) && place.guild.is_none();
   let toggle = show_toggle(&options, flag("toggle"), private, current_user() == Some(author));
   remember(Reply {
      message,
      author,
      shift,
      roles,
      opened: Some(mention),
   });
   Some(format!(r#"{{"mention":{mention},"toggle":{toggle}}}"#))
}

/// Notes the reply a draft has open, with who it answers.
async fn noted(draft: &str) {
   let shift = keys_held().is_some_and(|keys| keys.shift);
   let open = Value::parse(draft)
      .and_then(|draft| draft.get("reply"))
      .and_then(|reply| {
         Some((
            reply.get("message")?.unsigned()?,
            reply.get("author")?.unsigned()?,
         ))
      });
   let message = open.map(|(message, _)| message);
   let known = STATE.with_borrow_mut(|state| std::mem::replace(&mut state.open, message));
   let Some((message, author)) = open.filter(|_| known != message) else {
      return;
   };
   let opened = STATE.with_borrow(|state| {
      let reply = state.replies.iter().find(|reply| reply.message == message)?;
      reply.opened.map(|mention| (mention, reply.shift))
   });
   if opened.is_none() {
      remember(Reply {
         message,
         author,
         shift,
         roles: Vec::new(),
         opened: None,
      });
   }
   let roles = roles_of(author).await;
   let still_open = STATE.with_borrow_mut(|state| {
      if let Some(reply) = state
         .replies
         .iter_mut()
         .find(|reply| reply.message == message)
      {
         reply.roles.clone_from(&roles);
      }
      state.open == Some(message)
   });
   let Some((mention, shift)) = opened.filter(|_| still_open) else {
      return;
   };
   let wanted = should_mention(&Options::load(), Some(author), &roles, shift);
   if wanted != mention {
      let args = format!(r#"{{"mention":{wanted}}}"#);
      if let Err(err) = call(Surface::Composer.name(), ComposerOp::SetReply.name(), &args) {
         write(
            Level::Warn,
            &format!("switching the ping of a listed role: {}", err.name()),
         );
         // It is set as the reply goes out instead.
         STATE.with_borrow_mut(|state| {
            for reply in &mut state.replies {
               if reply.message == message {
                  reply.opened = None;
               }
            }
         });
      }
   }
}

struct NoReplyMention;

#[sunbird_sdk::plugin(
   grants: [discord_write, gateway, surfaces],
   settings: Options,
   description: "Disables reply pings by default",
   version: "0.4.1",
   min_sunbird: "2027.01.02.0130",
   author: "amaanq",
)]
impl Plugin for NoReplyMention {
   async fn init() -> Result<(), String> {
      let hook = intercept_requests(0, &Route {
         method:   Some(Method::Post),
         endpoint: Api::Messages.into(),
      });
      let listener = listen(
         DRAFT,
         Surface::Composer.name(),
         ComposerKind::DraftChanged.name(),
         "null",
      )
      .inspect_err(|err| {
         write(
            Level::Info,
            &format!("no open replies here, only drawn messages: {}", err.name()),
         );
      })
      .ok();
      let opening = listen(
         REPLY,
         Surface::Composer.name(),
         ComposerKind::Reply.name(),
         "null",
      )
      .ok();
      // Without the switch either, the ping comes off as the reply is sent.
      let held = opening
         .is_none()
         .then(|| take(Tweak::RepliesWithoutPing.name()).ok())
         .flatten();
      STATE.with_borrow_mut(|state| {
         state._opening = opening;
         state.held = held;
         state._hook = Some(hook);
         state._listener = listener;
      });
      Ok(())
   }

   async fn surface_event(_tag: u32, _area: String, _kind: String, payload: String) {
      noted(&payload).await;
   }

   fn surface_filter(tag: u32, _area: String, _kind: String, payload: String) -> Option<String> {
      if tag == REPLY { opening(&payload) } else { None }
   }

   fn discord_request(
      _tag: u32,
      _request: Request,
      body: &Body,
   ) -> discord_write_handler::RequestVerdict {
      let options = Options::load();
      for message in body.messages() {
         let Some(answered) = message.reply_to() else {
            continue;
         };
         let (held, shift, wanted) = STATE.with_borrow(|state| {
            let held = state.held.is_some();
            let reply = state.replies.iter().find(|reply| reply.message == answered);
            reply.map_or_else(
               || {
                  let author = drawn_message(answered)
                     .and_then(|message| message.author())
                     .and_then(|author| author.id());
                  (held, false, should_mention(&options, author, &[], false))
               },
               |reply| {
                  if reply.opened.is_some() {
                     return (held, false, message.reply_ping());
                  }
                  let wanted =
                     should_mention(&options, Some(reply.author), &reply.roles, reply.shift);
                  (held, reply.shift, wanted)
               },
            )
         });
         // One that would ping but doesn't had its ping switched off by hand,
         // unless Shift did that as the reply opened. With Discord's own switch
         // held all open without it, so a ping was switched on by hand.
         let by_plugin = if held { wanted } else { !wanted || shift };
         if message.reply_ping() != wanted && by_plugin {
            let _ = message.set_reply_ping(wanted);
         }
      }
      discord_write_handler::RequestVerdict::Keep
   }
}
