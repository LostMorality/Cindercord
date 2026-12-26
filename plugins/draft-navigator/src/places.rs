//! Which channel each draft is in, by Discord's cache.

use std::collections::{
   BTreeMap,
   HashMap,
};

use crate::{
   Draft,
   sunbird::plugin::{
      json::Value,
      log::{
         Level,
         write,
      },
      stores::{
         Cell,
         sql,
      },
   },
};

const DM: u64 = 1;
const GROUP_DM: u64 = 3;

pub struct Entry {
   pub channel:  u64,
   /// The server, none for a private channel.
   pub guild:    Option<u64>,
   pub name:     String,
   pub location: String,
   pub content:  String,
   pub at:       u64,
   /// Whether Discord knows the channel.
   pub known:    bool,
}

fn unsigned(value: &Value, key: &str) -> Option<u64> {
   value.get(key)?.unsigned()
}

fn text(value: &Value, key: &str) -> Option<String> {
   value.get(key)?.text().filter(|text| !text.is_empty())
}

/// The rows of `table` whose `key` is one of `ids`, by id.
async fn read(table: &str, key: &str, ids: Vec<String>) -> HashMap<u64, Value> {
   if ids.is_empty() {
      return HashMap::new();
   }
   let marks = vec!["?"; ids.len()].join(",");
   let query = format!("SELECT k, CAST(v AS TEXT) FROM {table} WHERE {key} IN ({marks})");
   match sql(query, ids).await {
      Ok(found) => {
         found
            .rows
            .iter()
            .filter_map(|row| {
               let [Cell::Text(key), Cell::Text(row)] = row.as_slice() else {
                  return None;
               };
               let id = key.rsplit(':').next()?.parse().ok()?;
               Some((id, Value::parse(row)?))
            })
            .collect()
      },
      Err(err) => {
         write(Level::Warn, &format!("reading Discord's cache: {err}"));
         HashMap::new()
      },
   }
}

async fn channels(ids: impl Iterator<Item = u64>) -> HashMap<u64, Value> {
   read(
      "channels",
      "json_extract(CAST(v AS TEXT), '$.id')",
      ids.map(|id| id.to_string()).collect(),
   )
   .await
}

async fn keyed(table: &str, ids: impl Iterator<Item = u64>) -> HashMap<u64, Value> {
   read(table, "k", ids.map(|id| format!("{id:020}")).collect()).await
}

fn people(channel: &Value) -> Vec<u64> {
   match channel.get("recipient_ids").map(|ids| ids.items()) {
      Some(ids) if !ids.is_empty() => ids.iter().filter_map(Value::unsigned).collect(),
      _ => {
         channel
            .get("recipients")
            .map(|people| people.items())
            .unwrap_or_default()
            .iter()
            .filter_map(|person| unsigned(person, "id"))
            .collect()
      },
   }
}

/// The drafts with their channels' names, the newest first.
pub async fn name(drafts: BTreeMap<u64, Draft>) -> Vec<Entry> {
   let found = channels(drafts.keys().copied()).await;
   let parents = channels(found.values().filter_map(|row| unsigned(row, "parent_id"))).await;
   let guilds = keyed(
      "guilds",
      found.values().filter_map(|row| unsigned(row, "guild_id")),
   )
   .await;
   let users = keyed("users", found.values().flat_map(people)).await;

   let mut entries = drafts
      .into_iter()
      .map(|(id, draft)| {
         let (guild, name, location) = found.get(&id).map_or_else(
            || {
               (
                  None,
                  format!("Unknown channel ({id})"),
                  "Channel unavailable".to_owned(),
               )
            },
            |channel| place(channel, &parents, &guilds, &users),
         );
         Entry {
            channel: id,
            guild,
            name,
            location,
            content: draft.text,
            at: draft.at,
            known: found.contains_key(&id),
         }
      })
      .collect::<Vec<_>>();
   entries.sort_by(|a, b| {
      b.at
         .cmp(&a.at)
         .then_with(|| a.channel.to_string().cmp(&b.channel.to_string()))
   });
   entries
}

fn place(
   channel: &Value,
   parents: &HashMap<u64, Value>,
   guilds: &HashMap<u64, Value>,
   users: &HashMap<u64, Value>,
) -> (Option<u64>, String, String) {
   let own = text(channel, "name");
   let kind = unsigned(channel, "type");
   if matches!(kind, Some(DM | GROUP_DM)) {
      let recipients = people(channel)
         .into_iter()
         .map(|id| {
            users
               .get(&id)
               .and_then(|user| text(user, "global_name").or_else(|| text(user, "username")))
               .unwrap_or_else(|| id.to_string())
         })
         .collect::<Vec<_>>()
         .join(", ");
      let name = own
         .or_else(|| Some(recipients).filter(|names| !names.is_empty()))
         .unwrap_or_else(|| "Direct message".to_owned());
      let location = if kind == Some(GROUP_DM) {
         "Group message"
      } else {
         "Direct message"
      };
      return (None, name, location.to_owned());
   }
   let guild = unsigned(channel, "guild_id");
   let mut location = guild
      .and_then(|id| guilds.get(&id)?.get("properties"))
      .and_then(|properties| text(&properties, "name"))
      .unwrap_or_else(|| "Server".to_owned());
   if let Some(parent) = unsigned(channel, "parent_id")
      .and_then(|id| parents.get(&id))
      .and_then(|parent| text(parent, "name"))
   {
      location.push_str(" / ");
      location.push_str(&parent);
   }
   (guild, format!("#{}", own.unwrap_or_default()), location)
}
