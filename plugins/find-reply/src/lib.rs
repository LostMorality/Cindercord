use std::{
   cell::RefCell,
   collections::HashSet,
};

use sunbird::plugin::{
   entities::Message,
   json::Value,
   log::{
      Level,
      write,
   },
   stores::{
      Cell,
      sql,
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

const ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20"><path d="M 7 3 L 7 11 C 7 11 7 12 6 12 L 5 12 C 4 12 4 12 4.983 13.115 L 8.164 17.036 C 9 18 9 18 9.844 17.018 L 12.991 13.277 C 14 12 14 12 13.006 11.985 L 12 12 C 12 12 11 12 11 11 L 11 3 C 11 2 11 2 10 2 L 8 2 C 7 2 7 2 7 3"/></svg>"#;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "includePings",
      title = "Include pings",
      description = "Also find later messages that @ the author directly",
      default = false
   )]
   include_pings:  bool,
   #[setting(
      key = "includeAuthor",
      title = "Include author",
      description = "Also find replies to any message by the author, not just this one",
      default = false
   )]
   include_author: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Find,
   Jump,
}

/// A message the search looked at, as the client cached it.
struct Cached {
   id:           u64,
   author:       Option<u64>,
   content:      String,
   reply_to:     Option<u64>,
   reply_author: Option<u64>,
}

/// The message last pressed on and the reply it opened, so pressing
/// again on the same message goes on to the next.
struct Cycle {
   message: u64,
   last:    u64,
}

#[derive(Default)]
struct State {
   action: Option<Action>,
   jump:   Option<HoverAction>,
   cycle:  Option<Cycle>,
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

fn cached(json: &Value) -> Option<Cached> {
   Some(Cached {
      id:           id_at(json, &["id"])?,
      author:       id_at(json, &["author", "id"]),
      content:      json
         .get("content")
         .and_then(|content| content.text())
         .unwrap_or_default(),
      reply_to:     id_at(json, &["message_reference", "message_id"]),
      reply_author: id_at(json, &["referenced_message", "author", "id"]),
   })
}

/// The channel's cached messages after `after`, oldest first: what the client
/// has loaded, like Discord's own message store that Equicord's version
/// searches.
async fn later_messages(channel: u64, after: u64) -> Result<Vec<Cached>, String> {
   let rows = sql(
      "SELECT CAST(v AS TEXT) FROM messages WHERE CAST(json_extract(CAST(v AS TEXT), \
       '$.channel_id') AS TEXT) = ?"
         .to_owned(),
      vec![channel.to_string()],
   )
   .await?;
   let mut messages = rows
      .rows
      .into_iter()
      .filter_map(|row| {
         match row.into_iter().next()? {
            Cell::Text(text) => Some(text),
            Cell::Blob(bytes) => String::from_utf8(bytes).ok(),
            _ => None,
         }
      })
      .filter_map(|text| Value::parse(&text))
      .filter(|json| json.get("deleted").and_then(|flag| flag.boolean()) != Some(true))
      .filter_map(|json| cached(&json))
      .collect::<Vec<_>>();
   messages.sort_by_key(|message| message.id);
   messages.dedup_by_key(|message| message.id);
   let start = messages.partition_point(|message| message.id <= after);
   Ok(messages.split_off(start))
}

fn find_replies(
   target: u64,
   author: Option<u64>,
   earlier_by_author: &HashSet<u64>,
   messages: &[Cached],
   options: &Options,
) -> Vec<u64> {
   let ping = author.map(|author| (format!("<@{author}>"), format!("<@!{author}>")));
   let by_author: HashSet<u64> = earlier_by_author
      .iter()
      .copied()
      .chain(
         messages
            .iter()
            .filter(|message| author.is_some() && message.author == author)
            .map(|message| message.id),
      )
      .collect();
   messages
      .iter()
      .filter(|message| {
         if message.reply_to == Some(target) {
            return true;
         }
         if options.include_pings
            && let Some((plain, nick)) = &ping
            && (message.content.contains(plain.as_str()) || message.content.contains(nick.as_str()))
         {
            return true;
         }
         options.include_author
            && author.is_some()
            && (message.reply_author == author
               || message.reply_to.is_some_and(|id| by_author.contains(&id)))
      })
      .map(|message| message.id)
      .collect()
}

/// The author's own messages up to and including `target`, which later replies
/// can point at.
async fn earlier_by_author(channel: u64, target: u64, author: u64) -> HashSet<u64> {
   let rows = sql(
      "SELECT CAST(v AS TEXT) FROM messages WHERE CAST(json_extract(CAST(v AS TEXT), \
       '$.channel_id') AS TEXT) = ? AND CAST(json_extract(CAST(v AS TEXT), '$.author.id') AS \
       TEXT) = ?"
         .to_owned(),
      vec![channel.to_string(), author.to_string()],
   )
   .await;
   let Ok(rows) = rows else {
      return HashSet::from([target]);
   };
   rows
      .rows
      .into_iter()
      .filter_map(|row| {
         match row.into_iter().next()? {
            Cell::Text(text) => Value::parse(&text),
            Cell::Blob(bytes) => Value::parse(&String::from_utf8(bytes).ok()?),
            _ => None,
         }
      })
      .filter_map(|json| id_at(&json, &["id"]))
      .filter(|&id| id <= target)
      .chain([target])
      .collect()
}

/// The replies to `message` the search finds, with where they are, or `None`
/// after telling the user why there are none to read.
async fn search(message: &Message) -> Option<(Option<u64>, u64, u64, Vec<u64>)> {
   let (Some(id), Some(channel)) = (message.id(), message.channel()) else {
      toast("Couldn't find a reply.");
      return None;
   };
   let guild = message.guild();
   let author = message.author().and_then(|author| author.id());
   let options = Options::load();
   let messages = match later_messages(channel, id).await {
      Ok(messages) => messages,
      Err(err) => {
         write(Level::Warn, &format!("reading cached messages: {err}"));
         toast("Couldn't read messages.");
         return None;
      },
   };
   let earlier = match author {
      Some(author) if options.include_author => earlier_by_author(channel, id, author).await,
      _ => HashSet::from([id]),
   };
   let replies = find_replies(id, author, &earlier, &messages, &options);
   Some((guild, channel, id, replies))
}

/// Opens the earliest reply, like Equicord's Jump to Reply. Pressing again on
/// the same message opens the next one, standing in for its reply navigator.
async fn jump(message: &Message) {
   let Some((guild, channel, id, replies)) = search(message).await else {
      return;
   };
   if replies.is_empty() {
      STATE.with_borrow_mut(|state| state.cycle = None);
      toast("Couldn't find a reply.");
      return;
   }
   // Goes on from the reply opened last, not its index: opening a reply loads
   // more of the channel, so the list can grow between presses.
   let at = STATE.with_borrow(|state| {
      state
         .cycle
         .as_ref()
         .filter(|cycle| cycle.message == id)
         .and_then(|cycle| replies.iter().position(|&reply| reply > cycle.last))
         .unwrap_or(0)
   });
   let reply = replies[at];
   let place = guild.map_or_else(|| "@me".to_owned(), |guild| guild.to_string());
   if let Err(err) = open_url(&format!("discord://-/channels/{place}/{channel}/{reply}")) {
      write(Level::Warn, &format!("opening reply: {}", err.name()));
      toast("Failed to jump to the reply.");
      return;
   }
   if replies.len() > 1 {
      toast(&format!(
         "Reply {} of {}, press again for the next.",
         at + 1,
         replies.len()
      ));
   }
   STATE.with_borrow_mut(|state| {
      state.cycle = Some(Cycle {
         message: id,
         last:    reply,
      });
   });
}

struct FindReply;

#[sunbird_sdk::plugin(
   grants: [gateway],
   description: "Jumps to the earliest reply to a message in the channel",
   version: "0.1.0",
   author: "Cindercord",
   tags: Hook,
   settings: Options,
)]
impl Plugin for FindReply {
   async fn init() -> Result<(), String> {
      let action = add_message_action(Hook::Find.into(), &MessageAction {
         row:         Choice {
            label:  "Find Reply".to_owned(),
            icon:   Some(Icon::Svg(ICON.to_owned())),
            danger: false,
         },
         priority:    0,
         conditional: false,
         children:    Vec::new(),
      })
      .map_err(|err| format!("no message action: {}", err.name()))?;
      let jump = match add_hover_button(Hook::Jump.into(), &HoverButton {
         row:         Choice {
            label:  "Jump to Reply".to_owned(),
            icon:   Some(Icon::Svg(ICON.to_owned())),
            danger: false,
         },
         priority:    0,
         conditional: false,
      }) {
         Ok(jump) => Some(jump),
         Err(err) => {
            write(Level::Info, &format!("no hover bar button: {}", err.name()));
            None
         },
      };
      STATE.with_borrow_mut(|state| {
         state.action = Some(action);
         state.jump = jump;
      });
      Ok(())
   }

   async fn message_action(_tag: Hook, _child: Option<u32>, message: &Message) {
      jump(message).await;
   }
}
