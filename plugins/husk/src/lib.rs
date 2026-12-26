//! Port of Equicord's Husk by nin0dev.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/husk

use std::cell::RefCell;

use sunbird::plugin::{
   discord_write::{
      Write,
      WriteMethod,
      send,
   },
   entities::Message,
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
      current_place,
   },
};

const ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M12,2C6.47,2 2,6.47 2,12C2,17.53 6.47,22 12,22A10,10 0 0,0 22,12C22,6.47 17.5,2 12,2M12,20A8,8 0 0,1 4,12A8,8 0 0,1 12,4A8,8 0 0,1 20,12A8,8 0 0,1 12,20M16.18,7.76L15.12,8.82L14.06,7.76L13,8.82L14.06,9.88L13,10.94L14.06,12L15.12,10.94L16.18,12L17.24,10.94L16.18,9.88L17.24,8.82L16.18,7.76M7.82,12L8.88,10.94L9.94,12L11,10.94L9.94,9.88L11,8.82L9.94,7.76L8.88,8.82L7.82,7.76L6.76,8.82L7.82,9.88L6.76,10.94L7.82,12M12,14C9.67,14 7.69,15.46 6.89,17.5H17.11C16.31,15.46 14.33,14 12,14Z"/></svg>"#;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "findInServer",
      title = "Find In Server",
      description = "Attempt to find emoji of same name in server before using ID in settings \
                     (useful if no nitro)",
      default = true
   )]
   find_in_server: bool,
   #[setting(
      key = "emojiName",
      title = "Emoji Name",
      description = "Emoji name (default (from Vencord Server): husk)",
      default = "husk"
   )]
   emoji_name:     String,
   #[setting(
      key = "emojiID",
      title = "Emoji ID",
      description = "Emoji ID (default (from Vencord Server): 1026532993923293184)",
      default = "1026532993923293184"
   )]
   emoji_id:       String,
}

thread_local! {
   static BUTTON: RefCell<Option<HoverAction>> = const { RefCell::new(None) };
   /// Stands in for the button where the bar over messages can't be reached.
   static ROW: RefCell<Option<Action>> = const { RefCell::new(None) };
}

/// The id of the last emoji named `name` in server `guild`.
async fn server_emoji(guild: u64, name: &str) -> Option<String> {
   let query = "SELECT json_extract(e.value, '$.id') FROM guild_emojis AS g, json_each(CAST(g.v \
                AS TEXT)) AS e WHERE g.k = ? AND json_extract(e.value, '$.name') = ?";
   // Older builds keep a server's emojis in its own row.
   let old = "SELECT json_extract(e.value, '$.id') FROM guilds, \
              json_each(json_extract(CAST(guilds.v AS TEXT), '$.emojis')) AS e WHERE guilds.k = ? \
              AND json_extract(e.value, '$.name') = ?";
   let args = vec![format!("{guild:020}"), name.to_owned()];
   let found = match sql(query.to_owned(), args.clone()).await {
      Ok(found) => Ok(found),
      Err(_) => sql(old.to_owned(), args).await,
   };
   match found {
      Ok(found) => {
         match found.rows.last()?.first()? {
            Cell::Text(id) => Some(id.clone()),
            Cell::Integer(id) => Some(id.to_string()),
            _ => None,
         }
      },
      Err(err) => {
         write(Level::Warn, &format!("reading server emojis: {err}"));
         None
      },
   }
}

/// `text` as one part of a path.
fn encode(text: &str) -> String {
   text
      .bytes()
      .map(|byte| {
         if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            char::from(byte).to_string()
         } else {
            format!("%{byte:02X}")
         }
      })
      .collect()
}

struct Husk;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [gateway, discord_write],
   description: "Adds Husk button (check settings to change used emoji)",
   version: "1.0.1",
   min_sunbird: "2026.12.24.1700",
   author: "nin0dev",
)]
impl Plugin for Husk {
   async fn init() -> Result<(), String> {
      let row = || {
         Choice {
            label:  "Husk".to_owned(),
            icon:   Some(Icon::Svg(ICON.to_owned())),
            danger: false,
         }
      };
      let button = add_hover_button(0, &HoverButton {
         row:         row(),
         priority:    0,
         conditional: false,
      });
      match button {
         Ok(button) => BUTTON.set(Some(button)),
         Err(err) => {
            write(
               Level::Info,
               &format!("no button over messages: {}", err.name()),
            );
            let action = add_message_action(0, &MessageAction {
               row:         row(),
               priority:    0,
               conditional: false,
               children:    Vec::new(),
            })
            .map_err(|err| format!("no message button: {}", err.name()))?;
            ROW.set(Some(action));
         },
      }
      Ok(())
   }

   async fn message_action(_tag: u32, _child: Option<u32>, message: &Message) {
      let (Some(channel), Some(id)) = (message.channel(), message.id()) else {
         return;
      };
      let options = Options::load();
      let place = current_place();
      let guild = message
         .guild()
         .or_else(|| place.guild.filter(|_| place.channel == Some(channel)));
      let found = match guild {
         Some(guild) if options.find_in_server => server_emoji(guild, &options.emoji_name).await,
         _ => None,
      };
      let emoji = found.unwrap_or(options.emoji_id);
      let path = format!(
         "/channels/{channel}/messages/{id}/reactions/{}:{}/@me",
         encode(&options.emoji_name),
         encode(emoji.trim())
      );
      match send(Write {
         method: WriteMethod::Put,
         path,
         body: None,
      })
      .await
      {
         Ok(response) if (200..300).contains(&response.status) => {},
         Ok(response) => write(Level::Warn, &format!("reacting: HTTP {}", response.status)),
         Err(err) => write(Level::Warn, &format!("reacting: {}", err.name())),
      }
   }
}
