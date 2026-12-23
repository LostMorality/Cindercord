mod target;

use std::cell::RefCell;

use sunbird::plugin::{
   discord::{
      Endpoint,
      Interceptor,
      Method,
      Pattern,
      Request,
      Route,
      observe,
   },
   entities::Body,
   json::Value,
   log::{
      Level,
      write,
   },
   stores::find_message,
   surfaces::{
      Listener,
      call,
      listen,
   },
   tweaks::{
      Held,
      take,
   },
};
use sunbird_sdk::{
   ComposerKind,
   ComposerOp,
   Surface,
   Tweak,
};

use crate::target::{
   CommandOption,
   Commands,
};

const SUBCOMMAND: u64 = 1;
const SUBCOMMAND_GROUP: u64 = 2;
const USER: u64 = 6;
const MENTIONABLE: u64 = 9;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "fillPerson",
      title = "Fill In The Person",
      description = "Puts whoever you are replying to in the command's first empty box for a \
                     person",
      default = true
   )]
   fill_person: bool,
}

#[derive(Clone, Copy, sunbird_sdk::Tag)]
enum Hook {
   Commands,
   Draft,
}

/// The message box's text and the reply open over it.
#[derive(PartialEq, Eq)]
struct Draft {
   channel: u64,
   text:    String,
   message: String,
   author:  u64,
}

/// What was filled in last: the reply's message and the command. Emptying the
/// box again leaves it empty until the command itself goes.
#[derive(PartialEq, Eq)]
struct Filled {
   message: String,
   command: String,
}

impl Filled {
   fn is_open_in(&self, draft: &Draft) -> bool {
      self.message == draft.message
         && draft
            .text
            .strip_prefix('/')
            .and_then(|typed| typed.strip_prefix(&self.command))
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
   }
}

#[derive(Default)]
struct State {
   commands:   Commands,
   filled:     Option<Filled>,
   _held:      Option<Held>,
   _seen:      Option<Interceptor>,
   _listeners: Vec<Listener>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

fn text_at(value: &Value, key: &str) -> Option<String> {
   value.get(key).and_then(|field| field.text())
}

fn kind_of(value: &Value) -> u64 {
   value
      .get("type")
      .and_then(|kind| kind.unsigned())
      .unwrap_or_default()
}

/// Its name, and the one shown in the user's language.
fn names_of(value: &Value) -> Vec<String> {
   let mut names = ["name", "name_localized"]
      .iter()
      .filter_map(|key| text_at(value, key))
      .collect::<Vec<_>>();
   names.dedup();
   names
}

/// Learns the options of `command`, or of each command inside it.
fn learn(commands: &mut Commands, app: &str, before: &str, command: &Value) {
   let options = command
      .get("options")
      .map(|options| options.items())
      .unwrap_or_default();
   for name in names_of(command) {
      let words = format!("{before}{name}");
      let mut own = Vec::new();
      for option in &options {
         match kind_of(option) {
            SUBCOMMAND | SUBCOMMAND_GROUP => learn(commands, app, &format!("{words} "), option),
            kind => {
               own.push(CommandOption {
                  names:  names_of(option),
                  person: matches!(kind, USER | MENTIONABLE),
               });
            },
         }
      }
      commands.learn(words, app, own);
   }
}

/// The draft with the reply it goes under, none when nothing is replied to or
/// the caret is not at its end.
fn replying(json: &str) -> Option<Draft> {
   let draft = Value::parse(json)?;
   let reply = draft.get("reply")?;
   let message = text_at(&reply, "message")?;
   let author = text_at(&reply, "author")?.parse().ok()?;
   let text = text_at(&draft, "text")?;
   let end = u64::try_from(text.encode_utf16().count()).ok()?;
   let at_end = draft
      .get("selection")?
      .items()
      .iter()
      .all(|side| side.unsigned() == Some(end));
   let channel = text_at(&draft, "channel")?.parse().ok()?;
   at_end.then_some(Draft {
      channel,
      text,
      message,
      author,
   })
}

/// Whether the reply is to a message of the draft's own channel, as the reply
/// known is the one of the message box drawn last.
async fn belongs(draft: &Draft) -> bool {
   let Ok(id) = draft.message.parse() else {
      return false;
   };
   find_message(id)
      .await
      .and_then(|message| message.channel())
      .is_some_and(|channel| channel == draft.channel)
}

async fn fill(json: &str) {
   let Some(draft) = replying(json) else {
      return;
   };
   let candidate = STATE.with_borrow_mut(|state| {
      if state
         .filled
         .as_ref()
         .is_some_and(|last| last.is_open_in(&draft))
      {
         return None;
      }
      state.filled = None;
      state.commands.blank(&draft.text).map(|command| {
         Filled {
            message: draft.message.clone(),
            command: command.to_owned(),
         }
      })
   });
   let Some(filled) = candidate.filter(|_| Options::load().fill_person) else {
      return;
   };
   if !belongs(&draft).await {
      return;
   }
   let composer = Surface::Composer.name();
   // Typed on since the event was sent: the box is no longer empty.
   let now = call(composer, ComposerOp::GetDraft.name(), "{}").ok();
   if now.as_deref().and_then(replying).as_ref() != Some(&draft) {
      return;
   }
   let args = format!("{{\"text\":\"<@{}>\"}}", draft.author);
   match call(composer, ComposerOp::Insert.name(), &args) {
      Ok(_) => STATE.with_borrow_mut(|state| state.filled = Some(filled)),
      Err(err) => {
         write(
            Level::Warn,
            &format!("filling in the person: {}", err.name()),
         );
      },
   }
}

struct ReplyCommands;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [surfaces, discord_read, gateway],
   description: "Keeps bots' slash commands in the / list while you reply to a message, and fills in who you are replying to (Desktop)",
   version: "1.0.0",
   min_sunbird: "2026.12.23.1730",
   author: "Cindercord",
   settings: Options,
)]
impl Plugin for ReplyCommands {
   async fn init() -> Result<(), String> {
      let held = take(Tweak::CommandsWhileReplying.name())
         .map_err(|err| format!("the / list can't be changed here: {}", err.name()))?;
      let seen = observe(Hook::Commands.into(), &Route {
         method:   Some(Method::Get),
         endpoint: Endpoint::Path(Pattern {
            prefix: "/".to_owned(),
            suffix: Some("/application-command-index".to_owned()),
         }),
      });
      let draft = listen(
         Hook::Draft.into(),
         Surface::Composer.name(),
         ComposerKind::DraftChanged.name(),
         "null",
      )
      .map_err(|err| {
         write(
            Level::Warn,
            &format!("nobody gets filled in: {}", err.name()),
         );
      });
      STATE.with_borrow_mut(|state| {
         state._held = Some(held);
         state._seen = Some(seen);
         state._listeners = draft.into_iter().collect();
      });
      Ok(())
   }

   async fn discord_response(_tag: u32, _request: Request, status: u16, body: &Body) {
      if !(200..300).contains(&status) {
         return;
      }
      let Some(list) = body
         .json()
         .and_then(|index| index.get("application_commands"))
      else {
         return;
      };
      STATE.with_borrow_mut(|state| {
         for command in list.items() {
            // The right-click ones have no options and can share a slash command's name.
            if command.get("type").and_then(|kind| kind.unsigned()).is_some_and(|kind| kind != 1) {
               continue;
            }
            let app = text_at(&command, "application_id").unwrap_or_default();
            learn(&mut state.commands, &app, "", &command);
         }
      });
   }

   async fn surface_event(_tag: u32, _area: String, _kind: String, payload: String) {
      fill(&payload).await;
   }
}
