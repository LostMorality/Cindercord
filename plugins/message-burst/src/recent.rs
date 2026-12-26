//! The newest messages of each channel, as told since the plugin started.

use std::{
   cell::RefCell,
   collections::{
      BTreeMap,
      HashMap,
   },
};

use crate::sunbird::plugin::{
   entities::Message,
   gateway::Payload,
   host::now,
   json::Value,
   stores::{
      Cell,
      sql,
   },
};

const DISCORD_EPOCH_MS: u64 = 1_420_070_400_000;
const GROUP_DM: u64 = 3;
/// The types Discord lets their author edit: a plain message and a reply.
const EDITABLE: [u64; 2] = [0, 19];
const KEPT: usize = 16;
const CHANNELS: usize = 256;

#[derive(Clone)]
pub struct Recent {
   pub id:       u64,
   pub author:   u64,
   pub content:  String,
   pub files:    bool,
   pub editable: bool,
   /// Its text is the name of the group DM it is in.
   pub named:    bool,
   /// Edits of ours on their way, which Discord may tell older text before.
   pub edits:    u32,
}

impl Recent {
   pub fn age_ms(&self) -> u64 {
      now().saturating_sub((self.id >> 22) + DISCORD_EPOCH_MS)
   }
}

thread_local! {
   static RECENT: RefCell<HashMap<u64, BTreeMap<u64, Recent>>> = RefCell::default();
}

fn read(message: &Value) -> Option<Recent> {
   let filled = |key: &str| {
      message
         .get(key)
         .is_some_and(|list| !list.items().is_empty())
   };
   Some(Recent {
      id:       message.get("id")?.unsigned()?,
      author:   message.get("author")?.get("id")?.unsigned()?,
      content:  message.get("content")?.text()?,
      files:    filled("attachments"),
      editable: !filled("message_snapshots")
         && message
            .get("type")
            .and_then(|kind| kind.unsigned())
            .is_none_or(|kind| EDITABLE.contains(&kind)),
      named:    false,
      edits:    0,
   })
}

async fn group_name(channel: u64) -> Option<String> {
   let rows = sql(
      "SELECT CAST(v AS TEXT) FROM channels WHERE k = ?".to_owned(),
      vec![format!("{:020}:{channel:020}", 0)],
   )
   .await
   .ok()?;
   let Cell::Text(row) = rows.rows.first()?.first()? else {
      return None;
   };
   let row = Value::parse(row)?;
   (row.get("type")?.unsigned() == Some(GROUP_DM)).then(|| row.get("name")?.text())?
}

pub async fn told(payload: &Payload, created: bool) {
   let message = payload.message().as_ref().map(Message::json);
   let (Some(message), Some(channel)) = (message.and_then(|json| read(&json)), payload.channel())
   else {
      return;
   };
   let (id, content) = (message.id, message.content.clone());
   RECENT.with_borrow_mut(|recent| {
      if recent.len() >= CHANNELS && !recent.contains_key(&channel) {
         recent.clear();
      }
      let kept = recent.entry(channel).or_default();
      let edited = kept.get(&id).is_some_and(|known| known.edits > 0);
      if !edited && (created || kept.contains_key(&id)) {
         kept.insert(id, message);
      }
      while kept.len() > KEPT {
         kept.pop_first();
      }
   });
   if payload.guild().is_none() && group_name(channel).await == Some(content) {
      change(channel, id, |message| message.named = true);
   }
}

pub fn deleted(payload: &Payload) {
   let json = payload.json();
   let gone: Vec<u64> = json
      .get("ids")
      .map(|ids| ids.items().iter().filter_map(Value::unsigned).collect())
      .or_else(|| Some(vec![json.get("id")?.unsigned()?]))
      .unwrap_or_default();
   RECENT.with_borrow_mut(|recent| {
      if let Some(kept) = payload
         .channel()
         .and_then(|channel| recent.get_mut(&channel))
      {
         kept.retain(|id, _| !gone.contains(id));
      }
   });
}

pub fn last(channel: u64) -> Option<Recent> {
   RECENT.with_borrow(|recent| Some(recent.get(&channel)?.last_key_value()?.1.clone()))
}

pub fn change(channel: u64, id: u64, act: impl FnOnce(&mut Recent)) {
   RECENT.with_borrow_mut(|recent| {
      if let Some(message) = recent.get_mut(&channel).and_then(|kept| kept.get_mut(&id)) {
         act(message);
      }
   });
}
