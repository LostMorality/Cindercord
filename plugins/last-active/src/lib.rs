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
   types::Icon,
   ui::{
      Action,
      Choice,
      MenuAction,
      MenuTarget,
      current_place,
      open_url,
      toast,
   },
};

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Channel,
   User,
}

const COLOR: &str = "#aa6746";
const CLOCK: &str = "M12 2a10 10 0 1 1 0 20 10 10 0 0 1 0-20Zm0 2a8 8 0 1 0 0 16 8 8 0 0 0 0-16Zm0 \
                     2a1 1 0 0 1 1 .88V11.59l1.7 1.7a1 1 0 0 1-1.32 1.5l-.09-.08-2-2A1 1 0 0 1 \
                     11 12V7a1 1 0 0 1 1-1Z";
const CHEVRONS: &str = "M11.4 21.6 24.9 7.9a1.6 1.6 0 0 1 2.2 0l13.5 13.7a1.6 1.6 0 0 1 0 2.2L38.4 \
                        26a1.6 1.6 0 0 1-2.2 0l-9.1-9.4a1.6 1.6 0 0 0-2.2 0l-9.1 9.3a1.6 1.6 0 0 \
                        1-2.2 0l-2.2-2.2a1.6 1.6 0 0 1 0-2.1ZM11.4 39.7 24.9 26a1.6 1.6 0 0 1 2.2 \
                        0l13.5 13.7a1.6 1.6 0 0 1 0 2.2l-2.2 2.2a1.6 1.6 0 0 1-2.2 0l-9.1-9.4a1.6 \
                        1.6 0 0 0-2.2 0L15.8 44a1.6 1.6 0 0 1-2.2 0l-2.2-2.2a1.6 1.6 0 0 1 \
                        0-2.1Z";

thread_local! {
   static ACTIONS: RefCell<Vec<Action>> = const { RefCell::new(Vec::new()) };
}

fn icon(view_box: &str, path: &str) -> Icon {
   Icon::Svg(format!(
      r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{view_box}" fill="{COLOR}"><path d="{path}"/></svg>"#
   ))
}

fn row(label: &str, icon: Icon, conditional: bool) -> MenuAction {
   MenuAction {
      row: Choice {
         label: label.to_owned(),
         icon: Some(icon),
         danger: false,
      },
      priority: 0,
      conditional,
      children: Vec::new(),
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
            toast("Failed to jump to message.");
         }
      },
      Ok(Found::None) => toast("Couldn't find any recent messages from this user."),
      Ok(Found::Indexing) => toast("Discord is still indexing this channel. Try again shortly."),
      Err(err) => {
         write(Level::Warn, &format!("finding last message: {err}"));
         toast("Failed to find messages.");
      },
   }
}

struct LastActive;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [discord_read],
   description: "Jump to the last message from yourself or another user in a channel",
   version: "1.0.1",
   author: "Cindercord",
   tags: Hook,
)]
impl Plugin for LastActive {
   async fn init() -> Result<(), String> {
      let channel = sunbird::plugin::ui::add_menu_action(
         Hook::Channel.into(),
         MenuTarget::Channel,
         &row("Your Last Message", icon("0 0 24 24", CLOCK), false),
      )
      .map_err(|err| format!("no menu row on channels: {}", err.name()))?;
      let user = sunbird::plugin::ui::add_menu_action(
         Hook::User.into(),
         MenuTarget::User,
         &row("User's Last Message", icon("0 0 52 52", CHEVRONS), true),
      )
      .map_err(|err| format!("no menu row on people: {}", err.name()))?;
      ACTIONS.set(vec![channel, user]);
      Ok(())
   }

   fn menu_action_visible(tag: Hook, _target: MenuTarget, _id: u64) -> bool {
      tag != Hook::User || current_place().channel.is_some()
   }

   async fn menu_action(tag: Hook, _child: Option<u32>, _target: MenuTarget, id: u64) {
      match tag {
         Hook::Channel => {
            let Some(me) = current_user() else {
               toast("Not signed in yet.");
               return;
            };
            match guild_of(id).await {
               Ok(guild) => jump(guild, id, me).await,
               Err(err) => {
                  write(Level::Warn, &format!("looking up channel {id}: {err}"));
                  toast("Channel information not available.");
               },
            }
         },
         Hook::User => {
            let place = current_place();
            let Some(channel) = place.channel else {
               toast("Channel information not available.");
               return;
            };
            let guild = match place.guild {
               Some(guild) => Some(guild),
               None => match guild_of(channel).await {
                  Ok(guild) => guild,
                  Err(err) => {
                     write(Level::Warn, &format!("looking up channel {channel}: {err}"));
                     toast("Channel information not available.");
                     return;
                  },
               },
            };
            jump(guild, channel, id).await;
         },
      }
   }
}
