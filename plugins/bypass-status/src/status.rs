//! The status the account in front has picked.

use std::cell::{
   Cell as Flag,
   RefCell,
};

use sunbird_sdk::{
   USER_SETTINGS,
   UserSettings,
};

use crate::sunbird::plugin::{
   host::now,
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

/// Discord writes a changed setting to its cache in a few seconds, well within
/// this time.
const CACHE_LAG_MS: u64 = 15_000;
/// `settings.type` of the settings that hold the status.
const PRELOADED: u64 = 1;
/// What a status never picked shows as.
const UNSET: &str = "online";

thread_local! {
   static STATUS: RefCell<String> = const { RefCell::new(String::new()) };
   /// When the status was last told, which the cache may not have yet.
   static TOLD: Flag<u64> = const { Flag::new(0) };
   /// Counts the accounts forgotten, whose reads may still be going.
   static FORGOTTEN: Flag<u32> = const { Flag::new(0) };
}

/// The status now, empty when it can't be read.
pub async fn current() -> String {
   let (told, forgotten) = (TOLD.get(), FORGOTTEN.get());
   if now().saturating_sub(told) >= CACHE_LAG_MS {
      match sql(USER_SETTINGS.to_owned(), Vec::new()).await {
         Ok(rows) => {
            if (TOLD.get(), FORGOTTEN.get()) == (told, forgotten)
               && let Some(Cell::Blob(proto)) = rows.rows.first().and_then(|row| row.first())
            {
               let status = UserSettings::new(proto).status().unwrap_or(UNSET);
               STATUS.set(status.to_owned());
            }
         },
         Err(err) => write(Level::Warn, &format!("reading the status: {err}")),
      }
   }
   STATUS.with_borrow(Clone::clone)
}

/// Takes in a `USER_SETTINGS_PROTO_UPDATE`.
pub fn update(event: &Value) -> Option<()> {
   let settings = event.get("settings")?;
   if settings.get("type")?.unsigned() != Some(PRELOADED) {
      return None;
   }
   let proto = UserSettings::decode(&settings.get("proto")?.text()?)?;
   let partial = event.get("partial").and_then(|partial| partial.boolean()) == Some(true);
   let status = match UserSettings::new(&proto).status() {
      Some(status) => status,
      None if partial => return None,
      None => UNSET,
   };
   STATUS.set(status.to_owned());
   TOLD.set(now());
   Some(())
}

/// Forgets the status, which another account has its own of.
pub fn forget() {
   STATUS.take();
   TOLD.set(0);
   FORGOTTEN.set(FORGOTTEN.get().wrapping_add(1));
}
