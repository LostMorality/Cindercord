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
      listen,
   },
   ui::{
      current_place,
      keys_held,
   },
};
use sunbird_sdk::{
   Api,
   ComposerKind,
   Surface,
};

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
}

/// A reply opened in the message box.
struct Reply {
   message: u64,
   author:  u64,
   /// Whether Shift was held as it opened.
   shift:   bool,
   /// The author's roles in the server it is in.
   roles:   Vec<u64>,
}

/// Replies remembered, as each channel can have one open.
const REPLIES_MAX: usize = 64;

#[derive(Default)]
struct State {
   /// The reply open now, so a draft typed under it is no new one.
   open:      Option<u64>,
   /// The newest last.
   replies:   VecDeque<Reply>,
   _hook:     Option<Interceptor>,
   _listener: Option<Listener>,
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
   STATE.with_borrow_mut(|state| {
      state.replies.retain(|reply| reply.message != message);
      if state.replies.len() >= REPLIES_MAX {
         state.replies.pop_front();
      }
      state.replies.push_back(Reply {
         message,
         author,
         shift,
         roles: Vec::new(),
      });
   });
   let roles = roles_of(author).await;
   STATE.with_borrow_mut(|state| {
      if let Some(reply) = state
         .replies
         .iter_mut()
         .find(|reply| reply.message == message)
      {
         reply.roles = roles;
      }
   });
}

struct NoReplyMention;

#[sunbird_sdk::plugin(
   grants: [discord_write, gateway, surfaces],
   settings: Options,
   description: "Disables reply pings by default",
   version: "0.3.0",
   min_sunbird: "2026.12.23.1730",
   author: "amaanq",
)]
impl Plugin for NoReplyMention {
   async fn init() -> Result<(), String> {
      let hook = intercept_requests(0, &Route {
         method:   Some(Method::Post),
         endpoint: Api::Messages.into(),
      });
      let listener = listen(
         0,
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
      STATE.with_borrow_mut(|state| {
         state._hook = Some(hook);
         state._listener = listener;
      });
      Ok(())
   }

   async fn surface_event(_tag: u32, _area: String, _kind: String, payload: String) {
      noted(&payload).await;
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
         let (shift, wanted) = STATE.with_borrow(|state| {
            let reply = state.replies.iter().find(|reply| reply.message == answered);
            reply.map_or_else(
               || {
                  let author = drawn_message(answered)
                     .and_then(|message| message.author())
                     .and_then(|author| author.id());
                  (false, should_mention(&options, author, &[], false))
               },
               |reply| {
                  let wanted =
                     should_mention(&options, Some(reply.author), &reply.roles, reply.shift);
                  (reply.shift, wanted)
               },
            )
         });
         // One that would ping but doesn't had its ping switched off by hand,
         // unless Shift did that as the reply opened.
         if message.reply_ping() != wanted && (!wanted || shift) {
            let _ = message.set_reply_ping(wanted);
         }
      }
      discord_write_handler::RequestVerdict::Keep
   }
}
