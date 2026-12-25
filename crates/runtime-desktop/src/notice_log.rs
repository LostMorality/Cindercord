//! The notifications shown in Discord, kept for the Toolbox's Notification
//! Log as Equicord keeps its own: the newest [`LIMIT`], across restarts.

use std::{
   sync::{
      Mutex,
      MutexGuard,
      PoisonError,
   },
   time::{
      SystemTime,
      UNIX_EPOCH,
   },
};

use serde::{
   Deserialize,
   Serialize,
};
use serde_json::{
   Value,
   json,
};

use crate::{
   notices::Notice,
   plugin_store,
};

const FILE: &str = "notification-log.json";
/// Equicord's default.
const LIMIT: usize = 50;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Kept {
   id:    u64,
   /// Milliseconds since 1970.
   at:    u64,
   title: String,
   body:  String,
   #[serde(default)]
   icon:  Option<String>,
}

/// The newest first, once read from disk.
static LOG: Mutex<Option<Vec<Kept>>> = Mutex::new(None);

fn log() -> MutexGuard<'static, Option<Vec<Kept>>> {
   LOG.lock().unwrap_or_else(PoisonError::into_inner)
}

fn read() -> Vec<Kept> {
   plugin_store::store_file(FILE)
      .ok()
      .and_then(|path| plugin_store::read_json(&path))
      .unwrap_or_default()
}

/// How many notices `file` holds, or `None` when it can't be read as a log.
#[cfg(test)]
pub fn notices_in(file: &Value) -> Option<usize> {
   serde_json::from_value::<Vec<Kept>>(file.clone())
      .ok()
      .map(|kept| kept.len())
}

/// Changes the log and saves it, off the caller's thread.
fn change(with: impl FnOnce(&mut Vec<Kept>) + Send + 'static) {
   plugin_store::submit(Box::new(move || {
      let mut log = log();
      let kept = log.get_or_insert_with(read);
      with(kept);
      let saved =
         plugin_store::store_file(FILE).and_then(|path| plugin_store::write_json(&path, kept));
      drop(log);
      if saved.is_err() {
         log::warn!("the notification log can't be saved");
      }
   }));
}

fn add(log: &mut Vec<Kept>, mut new: Kept) {
   // Two in one millisecond still have IDs of their own.
   let newest = log.iter().map(|kept| kept.id).max().unwrap_or(0);
   new.id = new.at.max(newest + 1);
   log.insert(0, new);
   log.truncate(LIMIT);
}

/// Keeps `notice`. One without a body is a toast, which Equicord doesn't keep.
pub fn keep(notice: &Notice) {
   let Some(body) = notice.body.clone() else {
      return;
   };
   let at = SystemTime::now()
      .duration_since(UNIX_EPOCH)
      .map_or(0, |since| {
         u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
      });
   let new = Kept {
      id: at,
      at,
      title: notice.title.clone(),
      body,
      icon: notice.picture.as_ref().map(|picture| picture.url.clone()),
   };
   change(move |log| add(log, new));
}

/// The log as the `notice-log` operation answers it. IDs are text, since a
/// script's numbers can't hold all of them.
#[expect(
   clippy::significant_drop_tightening,
   reason = "the log is read while it is held"
)]
pub fn list() -> Value {
   let mut log = log();
   let kept = log.get_or_insert_with(read);
   Value::Array(
      kept
         .iter()
         .map(|kept| {
            json!({
               "id": kept.id.to_string(),
               "at": kept.at.to_string(),
               "title": kept.title,
               "body": kept.body,
               "icon": kept.icon,
            })
         })
         .collect(),
   )
}

/// Drops the one with `id`, or all of them. [`list`] leaves them out at once,
/// before the file is written.
pub fn clear(id: Option<u64>) {
   let mut log = log();
   let kept = log.get_or_insert_with(read);
   match id {
      Some(id) => kept.retain(|kept| kept.id != id),
      None => kept.clear(),
   }
   drop(log);
   change(|_| {});
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn keeps_the_newest_with_ids_of_their_own() {
      let one = Kept {
         id:    0,
         at:    7,
         title: "a".to_owned(),
         body:  "b".to_owned(),
         icon:  None,
      };
      let mut log = Vec::new();
      for _ in 0..LIMIT + 3 {
         add(&mut log, one.clone());
      }
      assert_eq!(log.len(), LIMIT);
      assert_eq!(log[0].id, log[1].id + 1);
   }
}
