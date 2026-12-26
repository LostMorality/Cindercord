//! The account's private channels as Discord's cache holds them.

use std::collections::HashMap;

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
/// Discord's picture for a group without one.
const GROUP_PICTURE: &str = "https://discord.com/assets/c6851bd0b03f1cca5a8c1e720ea6ea17.png";

#[derive(Clone)]
pub struct Direct {
   pub channel: u64,
   pub name:    String,
   pub picture: Option<String>,
}

fn unsigned(value: &Value, key: &str) -> Option<u64> {
   value.get(key)?.unsigned()
}

/// The text at `key`, none when it is null or empty.
fn text(value: &Value, key: &str) -> Option<String> {
   value.get(key)?.text().filter(|text| !text.is_empty())
}

fn person(channel: &Value) -> Option<u64> {
   match channel.get("recipient_ids").map(|ids| ids.items()) {
      Some(ids) if !ids.is_empty() => ids.first()?.unsigned(),
      _ => unsigned(channel.get("recipients")?.items().first()?, "id"),
   }
}

async fn read(query: String, args: Vec<String>) -> Vec<Value> {
   match sql(query, args).await {
      Ok(found) => {
         found
            .rows
            .iter()
            .filter_map(|row| {
               match row.first()? {
                  Cell::Text(text) => Value::parse(text),
                  _ => None,
               }
            })
            .collect()
      },
      Err(err) => {
         write(Level::Warn, &format!("reading Discord's cache: {err}"));
         Vec::new()
      },
   }
}

/// The rows of `table` for `people`, by the person.
async fn about(table: &str, people: &[u64]) -> HashMap<u64, Value> {
   if people.is_empty() {
      return HashMap::new();
   }
   let marks = vec!["?"; people.len()].join(",");
   read(
      format!("SELECT CAST(v AS TEXT) FROM {table} WHERE k IN ({marks})"),
      people.iter().map(|id| format!("{id:020}")).collect(),
   )
   .await
   .into_iter()
   .filter_map(|row| Some((unsigned(&row, "id")?, row)))
   .collect()
}

fn avatar(person: u64, user: &Value) -> String {
   match text(user, "avatar") {
      Some(hash) if hash.starts_with("a_") => {
         format!("https://cdn.discordapp.com/avatars/{person}/{hash}.webp?size=64&animated=true")
      },
      Some(hash) => format!("https://cdn.discordapp.com/avatars/{person}/{hash}.webp?size=64"),
      None => {
         // Bots still have a discriminator, which picks among the first five.
         let pick = text(user, "discriminator")
            .and_then(|number| number.parse::<u64>().ok())
            .filter(|&number| number != 0)
            .map_or((person >> 22) % 6, |number| number % 5);
         format!("https://cdn.discordapp.com/embed/avatars/{pick}.png")
      },
   }
}

/// Those of `ids` that are still DMs or group DMs, at most `most`, in order.
pub async fn directs(ids: &[u64], most: usize) -> Vec<Direct> {
   let query = format!(
      "SELECT CAST(v AS TEXT) FROM channels WHERE json_extract(CAST(v AS TEXT), '$.type') IN \
       ({DM}, {GROUP_DM})"
   );
   let mut channels = read(query, Vec::new())
      .await
      .into_iter()
      .filter_map(|channel| Some((unsigned(&channel, "id")?, channel)))
      .collect::<HashMap<_, _>>();
   let kept = ids
      .iter()
      .filter_map(|id| channels.remove_entry(id))
      .take(most)
      .collect::<Vec<_>>();
   let people = kept
      .iter()
      .filter(|(_, channel)| unsigned(channel, "type") == Some(DM))
      .filter_map(|(_, channel)| person(channel))
      .collect::<Vec<_>>();
   let users = about("users", &people).await;
   let friends = about("relationships", &people).await;
   kept
      .into_iter()
      .map(|(id, channel)| {
         if unsigned(&channel, "type") == Some(GROUP_DM) {
            return Direct {
               channel: id,
               name:    text(&channel, "name").unwrap_or_else(|| "Group DM".to_owned()),
               picture: Some(text(&channel, "icon").map_or_else(
                  || GROUP_PICTURE.to_owned(),
                  |hash| {
                     format!("https://cdn.discordapp.com/channel-icons/{id}/{hash}.png?size=64")
                  },
               )),
            };
         }
         let with = person(&channel);
         let user = with.and_then(|with| users.get(&with));
         let nickname = with
            .and_then(|with| friends.get(&with))
            .and_then(|friend| text(friend, "nickname"));
         Direct {
            channel: id,
            name:    nickname
               .or_else(|| text(user?, "global_name"))
               .or_else(|| text(user?, "username"))
               .unwrap_or_else(|| "DM".to_owned()),
            picture: with.zip(user).map(|(with, user)| avatar(with, user)),
         }
      })
      .collect()
}
