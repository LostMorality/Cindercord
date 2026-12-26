//! What a channel is called and its picture, by Discord's cache.

use crate::sunbird::plugin::{
   json::Value,
   log::{
      Level,
      write,
   },
   stores::{
      Cell,
      sql,
   },
};

const DM: u64 = 1;
const GROUP_DM: u64 = 3;

pub struct Info {
   pub name:    String,
   pub picture: Option<String>,
   pub private: bool,
}

impl Info {
   fn new(name: &str) -> Self {
      Self {
         name:    name.to_owned(),
         picture: None,
         private: true,
      }
   }

   /// The name as the dialogs show it.
   pub fn title(&self) -> String {
      if self.private {
         self.name.clone()
      } else {
         format!("#{}", self.name)
      }
   }
}

fn unsigned(value: &Value, key: &str) -> Option<u64> {
   value.get(key)?.unsigned()
}

fn text(value: &Value, key: &str) -> Option<String> {
   value.get(key)?.text().filter(|text| !text.is_empty())
}

async fn row(table: &str, key: &str, id: String) -> Option<Value> {
   let query = format!("SELECT CAST(v AS TEXT) FROM {table} WHERE {key} = ?");
   match sql(query, vec![id]).await {
      Ok(found) => {
         match found.rows.first()?.as_slice() {
            [Cell::Text(row)] => Value::parse(row),
            _ => None,
         }
      },
      Err(err) => {
         write(Level::Warn, &format!("reading Discord's cache: {err}"));
         None
      },
   }
}

fn recipient(channel: &Value) -> Option<u64> {
   let first = |key: &str| channel.get(key)?.items().into_iter().next();
   first("recipient_ids")
      .and_then(|id| id.unsigned())
      .or_else(|| unsigned(&first("recipients")?, "id"))
}

pub async fn info(channel: u64) -> Info {
   let Some(about) = row(
      "channels",
      "json_extract(CAST(v AS TEXT), '$.id')",
      channel.to_string(),
   )
   .await
   else {
      return Info::new("Unknown");
   };
   let picture = |kind: &str, id: u64, hash: String| {
      format!("https://cdn.discordapp.com/{kind}/{id}/{hash}.webp?size=64")
   };
   match unsigned(&about, "type") {
      Some(DM) => {
         let found = match recipient(&about) {
            Some(id) => {
               row("users", "k", format!("{id:020}"))
                  .await
                  .map(|user| (id, user))
            },
            None => None,
         };
         let Some((id, user)) = found else {
            return Info::new("DM");
         };
         let name = text(&user, "global_name").or_else(|| text(&user, "username"));
         Info {
            picture: Some(text(&user, "avatar").map_or_else(
               || {
                  format!(
                     "https://cdn.discordapp.com/embed/avatars/{}.png",
                     (id >> 22) % 6
                  )
               },
               |hash| picture("avatars", id, hash),
            )),
            ..Info::new(name.as_deref().unwrap_or("DM"))
         }
      },
      Some(GROUP_DM) => {
         Info {
            picture: text(&about, "icon").map(|hash| picture("channel-icons", channel, hash)),
            ..Info::new(text(&about, "name").as_deref().unwrap_or("Group DM"))
         }
      },
      _ => {
         let icon = match unsigned(&about, "guild_id") {
            Some(id) => {
               row("guilds", "k", format!("{id:020}"))
                  .await
                  .and_then(|guild| text(&guild.get("properties")?, "icon"))
                  .map(|hash| picture("icons", id, hash))
            },
            None => None,
         };
         Info {
            name:    text(&about, "name").unwrap_or_else(|| "Channel".to_owned()),
            picture: icon,
            private: false,
         }
      },
   }
}
