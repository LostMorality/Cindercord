//! What a click does.

use sunbird::plugin::{
   discord_write::{
      Write,
      WriteMethod,
      send,
   },
   entities::{
      Message,
      MessageFlags,
   },
   host::{
      current_user,
      sleep,
   },
   http::open_url,
   json::Value,
   log::{
      Level,
      write,
   },
   rewrite::enqueue,
   surfaces::call,
   ui::{
      Gesture,
      copy,
      current_place,
      insert_composer,
      start_gesture,
      toast,
   },
};
use sunbird_sdk::{
   Event,
   NoticesOp,
   Surface,
   ToastKind,
   WindowOp,
   toast_args,
};

use crate::{
   DRAFTS,
   Options,
   SENDING,
   mute::{
      mute,
      unmute,
   },
   options::Action,
   permissions::{
      ADD_REACTIONS,
      MANAGE_MESSAGES,
      READ_MESSAGE_HISTORY,
      Room,
      SEND_MESSAGES,
   },
   sunbird,
};

/// Discord limits reactions to about one in this long.
const REACTION_GAP_MS: u32 = 300;
/// Plain messages, replies, and the answers of slash and menu commands.
const REPLYABLE: [u64; 4] = [0, 19, 20, 23];

/// The clicked message, kept past the handler that got it.
#[derive(Clone)]
pub struct Clicked {
   pub id:      u64,
   pub channel: u64,
   pub own:     bool,
   guild:       Option<u64>,
   author:      Option<u64>,
   content:     String,
   replyable:   bool,
   pinned:      bool,
   /// A logger keeps it in the chat after it was deleted.
   pub deleted: bool,
   /// Whether it came from an app the account installed for itself.
   from_my_app: bool,
   /// The account's own reactions.
   reacted:     Vec<String>,
}

impl Clicked {
   pub fn of(message: &Message) -> Option<Self> {
      let me = current_user();
      let place = current_place();
      let json = message.json();
      let author = message.author().and_then(|author| author.id());
      let channel = message.channel().or(place.channel)?;
      let kind = json
         .get("type")
         .and_then(|kind| kind.unsigned())
         .unwrap_or(0);
      Some(Self {
         id: message.id()?,
         channel,
         own: author.is_some() && author == me,
         guild: message
            .guild()
            .or_else(|| place.guild.filter(|_| place.channel == Some(channel))),
         author,
         content: message.content().unwrap_or_default(),
         replyable: REPLYABLE.contains(&kind) && !message.flags().contains(MessageFlags::EPHEMERAL),
         pinned: json.get("pinned").and_then(|pinned| pinned.boolean()) == Some(true),
         deleted: json.get("deleted").and_then(|deleted| deleted.boolean()) == Some(true),
         from_my_app: me.is_some() && installer(&json) == me,
         reacted: json
            .get("reactions")
            .map(|reactions| reactions.items())
            .unwrap_or_default()
            .iter()
            .filter(|one| one.get("me").and_then(|me| me.boolean()) == Some(true))
            .filter_map(|one| reaction(&one.get("emoji")?))
            .collect(),
      })
   }

   fn link(&self, room: Room) -> String {
      let guild = room
         .server()
         .or(self.guild)
         .map_or_else(|| "@me".to_owned(), |guild| guild.to_string());
      format!(
         "https://discord.com/channels/{guild}/{}/{}",
         self.channel, self.id
      )
   }

   fn path(&self) -> String {
      format!("/channels/{}/messages/{}", self.channel, self.id)
   }
}

/// Who installed the app a message came from, for one installed to an account.
fn installer(message: &Value) -> Option<u64> {
   message
      .get("interaction_metadata")?
      .get("authorizing_integration_owners")?
      .get("1")?
      .unsigned()
}

fn reaction(emoji: &Value) -> Option<String> {
   let name = emoji.get("name")?.text()?;
   Some(match emoji.get("id").and_then(|id| id.unsigned()) {
      Some(id) => format!("{name}:{id}"),
      None => name,
   })
}

fn encode(text: &str) -> String {
   text
      .bytes()
      .map(|byte| {
         if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b':') {
            char::from(byte).to_string()
         } else {
            format!("%{byte:02X}")
         }
      })
      .collect()
}

/// The original's toasts, plain where the host has only those.
fn say(text: &str, kind: ToastKind) {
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

/// Deletes the message. One already gone, which a logger kept in the chat, is
/// taken out of it.
async fn delete(clicked: &Clicked) {
   const NOT_FOUND: u16 = 404;
   if !clicked.deleted
      && request(WriteMethod::Delete, clicked.path(), "deleting").await != Some(NOT_FOUND)
   {
      return;
   }
   let guild = clicked
      .guild
      .map_or_else(String::new, |guild| format!(r#","guild_id":"{guild}""#));
   let gone = format!(
      r#"{{"id":"{}","channel_id":"{}"{guild}}}"#,
      clicked.id, clicked.channel
   );
   if enqueue(Event::MessageDelete.name(), &gone).is_err() {
      write(Level::Warn, "a message that is gone stays in the chat");
   }
}

/// Sends a request without a body and answers its status, `None` when there was
/// no answer.
async fn request(method: WriteMethod, path: String, what: &str) -> Option<u16> {
   let sent = send(Write {
      method,
      path,
      body: None,
   })
   .await;
   match sent {
      Ok(response) => {
         if !(200..300).contains(&response.status) {
            write(Level::Warn, &format!("{what}: HTTP {}", response.status));
         }
         Some(response.status)
      },
      Err(err) => {
         write(Level::Warn, &format!("{what}: {}", err.name()));
         None
      },
   }
}

async fn react(clicked: &Clicked, room: Room, options: &Options) {
   let emojis = options.emojis();
   if emojis.is_empty() {
      return;
   }
   if !room.allows(ADD_REACTIONS | READ_MESSAGE_HISTORY) {
      say("Cannot react: Missing permissions", ToastKind::Critical);
      return;
   }
   for (index, emoji) in emojis.iter().enumerate() {
      let method = if index == 0 && clicked.reacted.contains(emoji) {
         WriteMethod::Delete
      } else {
         WriteMethod::Put
      };
      if index > 0 {
         sleep(REACTION_GAP_MS).await;
      }
      let path = format!("{}/reactions/{}/@me", clicked.path(), encode(emoji));
      _ = request(method, path, "reacting").await;
   }
}

async fn pin(clicked: &Clicked, room: Room) {
   if !room.allows(MANAGE_MESSAGES) {
      say("Cannot pin: Missing permissions", ToastKind::Critical);
      return;
   }
   let method = if clicked.pinned {
      WriteMethod::Delete
   } else {
      WriteMethod::Put
   };
   let path = format!("/channels/{}/pins/{}", clicked.channel, clicked.id);
   _ = request(method, path, "pinning").await;
}

/// The part of `action` that Discord's own message box does, for the caller to
/// start. `silent` opens a reply without its ping.
pub fn gesture(
   action: Action,
   clicked: &Clicked,
   room: Room,
   options: &Options,
   silent: bool,
) -> Option<Gesture> {
   let quote = action == Action::Quote;
   match action {
      Action::Edit => clicked.own.then_some(Gesture::Edit),
      Action::Reply | Action::Quote => {
         let opens = if quote {
            options.quote_with_reply && !clicked.content.is_empty()
         } else {
            room.allows(SEND_MESSAGES)
         };
         if !opens || !clicked.replyable {
            return None;
         }
         if quote || silent {
            mute(SENDING, DRAFTS, clicked.id);
         } else {
            unmute(clicked.id);
         }
         Some(Gesture::Reply)
      },
      _ => None,
   }
}

pub fn start(clicked: &Clicked, gesture: Gesture) {
   if let Err(err) = start_gesture(clicked.id, gesture) {
      write(Level::Warn, &format!("no reply or edit: {}", err.name()));
      unmute(clicked.id);
   }
}

/// Runs all of `action` but what [`gesture`] names.
pub async fn run(action: Action, clicked: &Clicked, room: Room, options: &Options) {
   match action {
      Action::Delete => {
         if clicked.own || clicked.from_my_app || room.moderates() {
            delete(clicked).await;
         }
      },
      Action::CopyLink => {
         copy(&clicked.link(room));
         say("Link copied!", ToastKind::Success);
      },
      Action::CopyId => {
         copy(&clicked.id.to_string());
         say("Message ID copied!", ToastKind::Success);
      },
      Action::CopyContent => {
         copy(&clicked.content);
         say("Message content copied!", ToastKind::Success);
      },
      Action::CopyUserId => {
         if let Some(author) = clicked.author {
            copy(&author.to_string());
            say("User ID copied!", ToastKind::Success);
         }
      },
      Action::Quote => quote(clicked, options),
      Action::React => react(clicked, room, options).await,
      Action::Pin => pin(clicked, room).await,
      Action::OpenThread => open_thread(clicked.id),
      Action::OpenTab => {
         if let Err(err) = open_url(&clicked.link(room)) {
            write(Level::Warn, &format!("opening the message: {}", err.name()));
         }
      },
      Action::Edit | Action::Reply => {},
   }
}

/// Opens Discord's window that makes a thread of `message`.
fn open_thread(message: u64) {
   let opened = call(
      Surface::Window.name(),
      WindowOp::CreateThread.name(),
      &format!(r#"{{"message":"{message}"}}"#),
   );
   if let Err(err) = opened {
      write(Level::Warn, &format!("no thread window: {}", err.name()));
   }
}

/// What is selected in the chat, when it is a part of `content`.
fn selection(content: &str) -> Option<String> {
   let answer = call(Surface::Window.name(), WindowOp::SelectedText.name(), "{}").ok()?;
   let text = Value::parse(&answer)?.text()?;
   let text = text.trim();
   (!text.is_empty() && content.contains(text)).then(|| text.to_owned())
}

fn quote(clicked: &Clicked, options: &Options) {
   if !clicked.replyable {
      say("Cannot quote this message type", ToastKind::Critical);
      return;
   }
   let selected = options
      .use_selection_for_quote
      .then(|| selection(&clicked.content))
      .flatten();
   let content = selected.as_deref().unwrap_or(&clicked.content);
   if content.is_empty() {
      return;
   }
   let quoted = content
      .split('\n')
      .map(|line| format!("> {line}\n"))
      .collect::<String>();
   if let Err(err) = insert_composer(&quoted) {
      write(Level::Warn, &format!("quoting: {}", err.name()));
   }
}
