//! The account's own messages, as told since the plugin started and before
//! that as Discord's cache has them.

use std::{
   cell::RefCell,
   collections::{
      BTreeMap,
      HashMap,
      HashSet,
   },
};

use crate::sunbird::plugin::{
   entities::Message,
   gateway::Payload,
   host::current_user,
   json::Value,
   stores::{
      Cell,
      find_message,
      sql,
   },
};

/// The types Discord lets their author edit: a plain message and a reply.
const EDITABLE: [u64; 2] = [0, 19];
const KEPT: usize = 32;
const DELETED_KEPT: usize = 512;

#[derive(Clone)]
pub struct Own {
   pub id:      u64,
   pub content: String,
   pub files:   bool,
}

#[derive(Default)]
struct Told {
   by_channel: HashMap<u64, BTreeMap<u64, Own>>,
   deleted:    HashSet<u64>,
}

thread_local! {
   static TOLD: RefCell<Told> = RefCell::default();
}

fn read(message: &Value) -> Option<Own> {
   let filled = |key: &str| {
      message
         .get(key)
         .is_some_and(|list| !list.items().is_empty())
   };
   let kind = message.get("type").and_then(|kind| kind.unsigned());
   if message.get("author")?.get("id")?.unsigned() != current_user()
      || kind.is_some_and(|kind| !EDITABLE.contains(&kind))
      || filled("message_snapshots")
   {
      return None;
   }
   Some(Own {
      id:      message.get("id")?.unsigned()?,
      content: message.get("content")?.text()?,
      files:   filled("attachments"),
   })
}

pub fn told(payload: &Payload) {
   let Some(own) = payload
      .message()
      .as_ref()
      .map(Message::json)
      .and_then(|message| read(&message))
   else {
      return;
   };
   let Some(channel) = payload.channel() else {
      return;
   };
   keep(channel, own);
}

/// Takes in `own` as it reads now.
pub fn keep(channel: u64, own: Own) {
   TOLD.with_borrow_mut(|told| {
      let kept = told.by_channel.entry(channel).or_default();
      kept.insert(own.id, own);
      while kept.len() > KEPT {
         kept.pop_first();
      }
   });
}

/// Drops what was told, all of it from the account before.
pub fn clear() {
   TOLD.with_borrow_mut(|told| told.by_channel.clear());
}

pub fn deleted(payload: &Payload) {
   let json = payload.json();
   let gone: Vec<u64> = json
      .get("ids")
      .map(|ids| ids.items().iter().filter_map(Value::unsigned).collect())
      .or_else(|| Some(vec![json.get("id")?.unsigned()?]))
      .unwrap_or_default();
   if let Some(channel) = payload.channel() {
      forget(channel, &gone);
   }
}

/// Takes in that the messages `gone` of `channel` are deleted.
pub fn forget(channel: u64, gone: &[u64]) {
   TOLD.with_borrow_mut(|told| {
      if told.deleted.len() >= DELETED_KEPT {
         told.deleted.clear();
      }
      if let Some(kept) = told.by_channel.get_mut(&channel) {
         kept.retain(|id, _| !gone.contains(id));
      }
      told.deleted.extend(gone);
   });
}

/// Message `id` of the account in `channel`.
pub async fn message(channel: u64, id: u64) -> Option<Own> {
   let kept = TOLD.with_borrow(|told| told.by_channel.get(&channel)?.get(&id).cloned());
   match kept {
      Some(own) => Some(own),
      None => read(&find_message(id).await?.json()),
   }
}

/// The account's last message in `channel` that it can edit.
pub async fn last(channel: u64) -> Option<Own> {
   let stored = stored(channel).await;
   TOLD.with_borrow(|told| {
      let kept = told
         .by_channel
         .get(&channel)
         .and_then(|kept| Some(kept.last_key_value()?.1.clone()));
      stored
         .into_iter()
         .find(|own| !told.deleted.contains(&own.id))
         .filter(|own| kept.as_ref().is_none_or(|kept| kept.id < own.id))
         .or(kept)
   })
}

/// The account's last messages in `channel` as the cache has them, newest
/// first.
async fn stored(channel: u64) -> Vec<Own> {
   let user = current_user().unwrap_or_default().to_string();
   let rows = sql(
      "SELECT CAST(v AS TEXT) FROM messages WHERE k > ? AND k < ? AND json_extract(CAST(v AS \
       TEXT), '$.author.id') = ? ORDER BY k DESC LIMIT 20"
         .to_owned(),
      vec![format!("{channel:020}:"), format!("{channel:020};"), user],
   )
   .await;
   rows
      .iter()
      .flat_map(|rows| &rows.rows)
      .filter_map(|row| {
         match row.first()? {
            Cell::Text(text) => read(&Value::parse(text)?),
            _ => None,
         }
      })
      .collect()
}
