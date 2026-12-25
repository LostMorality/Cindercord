use std::cell::RefCell;

use sunbird::plugin::{
   discord::{
      RequestError,
      get,
   },
   host::current_user,
   json::{
      Kind,
      Value,
   },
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
      listen,
   },
   types::Icon,
   ui::{
      Action,
      Choice,
      MenuAction,
      MenuTarget,
      UiError,
      add_menu_action,
      current_place,
      open_url,
      toast,
   },
};
use sunbird_sdk::{
   MenusKind,
   Surface,
};

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Channel,
   User,
   Rows,
   Pressed,
}

/// The row's id on the `menus` surface.
const ROW: &str = "last-active";
const OWN: &str = "Your Last Message";
const OWN_ICON: &str = "Clock";
const USER: &str = "User's Last Message";
/// Mana has no double chevron pointing up, the original's mark.
const USER_ICON: &str = "ChevronLargeUp";

thread_local! {
   static ACTIONS: RefCell<Vec<Action>> = const { RefCell::new(Vec::new()) };
   static LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
}

fn row(label: &str, icon: &str, conditional: bool) -> MenuAction {
   MenuAction {
      row: Choice {
         label: label.to_owned(),
         icon: Some(Icon::Mana(icon.to_owned())),
         danger: false,
      },
      priority: 0,
      conditional,
      children: Vec::new(),
   }
}

/// Has the `menus` surface ask for rows on `target`, and tell of presses on
/// them.
fn listen_rows(target: &str) -> Result<[Listener; 2], UiError> {
   let menus = Surface::Menus.name();
   let options = format!(r#"{{"target":"{target}"}}"#);
   Ok([
      listen(Hook::Rows.into(), menus, MenusKind::Rows.name(), &options)?,
      listen(
         Hook::Pressed.into(),
         menus,
         MenusKind::Pressed.name(),
         &options,
      )?,
   ])
}

/// The channel or thread a `menus` surface payload is about, `None` on a group
/// DM. The host sends the `channel` target for each of them, with the type once
/// anything listens on `thread`, and a thread's row comes from its own target.
fn channel_of(payload: &Value) -> Option<u64> {
   let context = payload.get("context")?;
   let kind = context.get("type").and_then(|kind| kind.unsigned());
   let thread = payload.get("target")?.text()? == "thread";
   if kind == Some(3) || (!thread && matches!(kind, Some(10..=12))) {
      return None;
   }
   context.get("channel_id")?.unsigned()
}

/// The person a `menus` surface payload is about, `None` on a channel's.
fn user_of(payload: &Value) -> Option<u64> {
   if payload.get("target")?.text()? != "user" {
      return None;
   }
   payload.get("context")?.get("user_id")?.unsigned()
}

/// Whether a user menu's payload says it opened on someone in the DM list or
/// in a DM, whose channel then is the one the row is about.
fn on_dm(payload: &Value) -> bool {
   payload
      .get("context")
      .and_then(|context| context.get("location")?.text())
      .as_deref()
      == Some("DMUserContextMenu")
}

/// The DM with `user`, from the channels the client has stored.
async fn dm_with(user: u64) -> Option<u64> {
   let rows = sql(
      "SELECT k, CAST(v AS TEXT) FROM channels WHERE k LIKE ? AND CAST(v AS TEXT) LIKE ?"
         .to_owned(),
      vec![format!("{:020}:%", 0), format!("%{user}%")],
   )
   .await
   .ok()?;
   rows.rows.iter().find_map(|row| {
      let text = |cell: Option<&Cell>| {
         match cell? {
            Cell::Text(text) => Some(text.clone()),
            Cell::Blob(bytes) => String::from_utf8(bytes.clone()).ok(),
            _ => None,
         }
      };
      let channel = Value::parse(&text(row.get(1))?)?;
      if channel.get("type")?.unsigned() != Some(1) {
         return None;
      }
      let list = |key: &str| {
         channel
            .get(key)
            .map(|list| list.items())
            .unwrap_or_default()
      };
      let with = list("recipient_ids")
         .iter()
         .any(|id| id.unsigned() == Some(user))
         || list("recipients")
            .iter()
            .any(|person| person.get("id").and_then(|id| id.unsigned()) == Some(user));
      if !with {
         return None;
      }
      text(row.first())?.rsplit(':').next()?.parse().ok()
   })
}

/// Jumps to the last message of `user` in the channel that is open.
async fn jump_to_theirs(user: u64) {
   let place = current_place();
   let Some(channel) = place.channel else {
      toast("Channel information not available.");
      return;
   };
   let guild = match place.guild {
      Some(guild) => Some(guild),
      None => {
         match guild_of(channel).await {
            Ok(guild) => guild,
            Err(err) => {
               write(Level::Warn, &format!("looking up channel {channel}: {err}"));
               toast("Channel information not available.");
               return;
            },
         }
      },
   };
   jump(guild, channel, user).await;
}

/// Jumps to the reader's own last message in `channel`.
async fn jump_to_own(channel: u64) {
   let Some(me) = current_user() else {
      toast("Not signed in yet.");
      return;
   };
   match guild_of(channel).await {
      Ok(guild) => jump(guild, channel, me).await,
      Err(err) => {
         write(Level::Warn, &format!("looking up channel {channel}: {err}"));
         toast("Channel information not available.");
      },
   }
}

fn describe(err: &RequestError) -> &'static str {
   match err {
      RequestError::NoSessionYet => "not signed in yet",
      RequestError::BadPath => "bad request path",
      RequestError::Network => "network error",
   }
}

/// The server `channel` is in, or none for a DM or group DM.
async fn guild_of(channel: u64) -> Result<Option<u64>, String> {
   let response = get(format!("/channels/{channel}"))
      .await
      .map_err(|err| describe(&err).to_owned())?;
   if !(200..300).contains(&response.status) {
      return Err(format!("channel lookup HTTP {}", response.status));
   }
   let data = Value::parse(&response.body).ok_or("channel lookup JSON")?;
   Ok(data.get("guild_id").and_then(|id| id.unsigned()))
}

enum Found {
   Message(u64),
   None,
   Indexing,
}

/// The newest message `user` sent in `channel`, through Discord's search.
async fn last_message(guild: Option<u64>, channel: u64, user: u64) -> Result<Found, String> {
   let base = match guild {
      Some(guild) => format!("/guilds/{guild}/messages/search"),
      None => format!("/channels/{channel}/messages/search"),
   };
   let path = format!(
      "{base}?author_id={user}&channel_id={channel}&sort_by=timestamp&sort_order=desc&offset=0"
   );
   let response = get(path).await.map_err(|err| describe(&err).to_owned())?;
   if response.status == 202 {
      return Ok(Found::Indexing);
   }
   if !(200..300).contains(&response.status) {
      return Err(format!("search HTTP {}", response.status));
   }
   let data = Value::parse(&response.body).ok_or("search JSON")?;
   let Some(groups) = data.get("messages") else {
      return Ok(Found::None);
   };
   for group in groups.items() {
      let messages = if group.kind() == Kind::Array {
         group.items()
      } else {
         vec![group]
      };
      for message in messages {
         let author = message
            .get("author")
            .and_then(|author| author.get("id"))
            .and_then(|id| id.unsigned());
         if author != Some(user) {
            continue;
         }
         if let Some(id) = message.get("id").and_then(|id| id.unsigned()) {
            return Ok(Found::Message(id));
         }
      }
   }
   Ok(Found::None)
}

async fn jump(guild: Option<u64>, channel: u64, user: u64) {
   match last_message(guild, channel, user).await {
      Ok(Found::Message(id)) => {
         let guild = guild.map_or_else(|| "@me".to_owned(), |guild| guild.to_string());
         if let Err(err) = open_url(&format!("discord://-/channels/{guild}/{channel}/{id}")) {
            write(Level::Warn, &format!("opening message: {}", err.name()));
            toast("Failed to jump to message. Check console for details.");
         }
      },
      Ok(Found::None) => toast("Couldn't find any recent messages from this user."),
      Ok(Found::Indexing) => toast("Discord is still indexing this channel. Try again shortly."),
      Err(err) => {
         write(Level::Warn, &format!("finding last message: {err}"));
         toast("Failed to find messages. Check console for details.");
      },
   }
}

struct LastActive;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [discord_read, gateway, surfaces],
   description: "A plugin to jump to last active message from yourself or another user in a channel/server.",
   version: "1.1.0",
   author: "Cindercord",
   tags: Hook,
)]
impl Plugin for LastActive {
   async fn init() -> Result<(), String> {
      let mut actions = Vec::with_capacity(2);
      let rows = listen_rows("channel")
         .and_then(|channel| listen_rows("thread").map(|thread| (channel, thread)));
      match rows {
         Ok((channel, thread)) => LISTENERS.set(channel.into_iter().chain(thread).collect()),
         Err(err) => {
            write(
               Level::Info,
               &format!("channel menu surface: {}; using a plain row", err.name()),
            );
            let channel = add_menu_action(
               Hook::Channel.into(),
               MenuTarget::Channel,
               &row(OWN, OWN_ICON, false),
            )
            .map_err(|err| format!("no menu row on channels: {}", err.name()))?;
            actions.push(channel);
         },
      }
      match listen_rows("user") {
         Ok(user) => LISTENERS.with_borrow_mut(|listeners| listeners.extend(user)),
         Err(_) => {
            let user = add_menu_action(
               Hook::User.into(),
               MenuTarget::User,
               &row(USER, USER_ICON, true),
            )
            .map_err(|err| format!("no menu row on people: {}", err.name()))?;
            actions.push(user);
         },
      }
      ACTIONS.set(actions);
      Ok(())
   }

   fn menu_action_visible(tag: Hook, _target: MenuTarget, _id: u64) -> bool {
      tag != Hook::User || current_place().channel.is_some()
   }

   async fn menu_action(tag: Hook, _child: Option<u32>, _target: MenuTarget, id: u64) {
      match tag {
         Hook::Channel => jump_to_own(id).await,
         Hook::User => jump_to_theirs(id).await,
         Hook::Rows | Hook::Pressed => {},
      }
   }

   fn surface_filter(tag: Hook, _area: String, _kind: String, payload: String) -> Option<String> {
      if tag != Hook::Rows {
         return None;
      }
      let payload = Value::parse(&payload)?;
      let (label, icon) = if user_of(&payload).is_some() {
         if !on_dm(&payload) && current_place().channel.is_none() {
            return None;
         }
         (USER, USER_ICON)
      } else {
         channel_of(&payload)?;
         (OWN, OWN_ICON)
      };
      Some(format!(
         r#"[{{"id":"{ROW}","label":"{label}","icon":"{icon}"}}]"#
      ))
   }

   async fn surface_event(tag: Hook, _area: String, _kind: String, payload: String) {
      if tag != Hook::Pressed {
         return;
      }
      let Some(pressed) = Value::parse(&payload) else {
         return;
      };
      if pressed.get("id").and_then(|id| id.text()).as_deref() != Some(ROW) {
         return;
      }
      if let Some(user) = user_of(&pressed) {
         let dm = if on_dm(&pressed) {
            dm_with(user).await
         } else {
            None
         };
         match dm {
            Some(channel) => jump(None, channel, user).await,
            None => jump_to_theirs(user).await,
         }
      } else if let Some(channel) = channel_of(&pressed) {
         jump_to_own(channel).await;
      }
   }
}
