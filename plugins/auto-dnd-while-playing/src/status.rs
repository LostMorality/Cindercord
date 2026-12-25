//! The account's status setting, as the client has it now.

use std::cell::{
   Cell as Flag,
   RefCell,
};

use sunbird_sdk::{
   USER_SETTINGS,
   UserSettings,
};

use crate::sunbird::plugin::{
   discord_write::{
      AccountStatus,
      set_account_status,
   },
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
   /// When the status was last told or set, which the cache may not have yet.
   static TOLD: Flag<u64> = const { Flag::new(0) };
   /// Goes up with every account switch, so reads for the last one are dropped.
   static ACCOUNT: Flag<u64> = const { Flag::new(0) };
}

/// Changes when another account comes to the front.
pub fn account() -> u64 {
   ACCOUNT.get()
}

fn tell(status: &str) {
   STATUS.with_borrow_mut(|held| status.clone_into(held));
   TOLD.set(now());
}

fn held() -> Option<String> {
   Some(STATUS.with_borrow(Clone::clone)).filter(|status| !status.is_empty())
}

/// The status now, `None` when it can't be read.
pub async fn current() -> Option<String> {
   let told = TOLD.get();
   if now().saturating_sub(told) < CACHE_LAG_MS {
      return held();
   }
   let account = account();
   let read = sql(USER_SETTINGS.to_owned(), Vec::new()).await;
   if self::account() != account {
      return None;
   }
   let rows = match read {
      Ok(rows) => rows.rows,
      Err(err) => {
         write(Level::Warn, &format!("reading the status: {err}"));
         return held();
      },
   };
   // Told of a newer one meanwhile.
   if TOLD.get() == told
      && let Some(Cell::Blob(proto)) = rows.first().and_then(|row| row.first())
   {
      let status = UserSettings::new(proto).status().unwrap_or(UNSET);
      STATUS.with_borrow_mut(|held| status.clone_into(held));
   }
   held()
}

/// The status a `USER_SETTINGS_PROTO_UPDATE` holds, `None` when it is about
/// other settings.
pub fn updated(update: &Value) -> Option<String> {
   let settings = update.get("settings")?;
   if settings.get("type")?.unsigned() != Some(PRELOADED) {
      return None;
   }
   let proto = UserSettings::decode(&settings.get("proto")?.text()?)?;
   let partial = update.get("partial").and_then(|partial| partial.boolean()) == Some(true);
   let status = match UserSettings::new(&proto).status() {
      Some(status) => status,
      None if partial => return None,
      None => UNSET,
   };
   tell(status);
   Some(status.to_owned())
}

/// Sets the status, one of the names Discord's settings keep. `false` when
/// Discord did not take it.
pub async fn set(status: &str) -> bool {
   let wanted = match status {
      "online" => AccountStatus::Online,
      "idle" => AccountStatus::Idle,
      "dnd" => AccountStatus::DoNotDisturb,
      "invisible" => AccountStatus::Invisible,
      _ => return true,
   };
   let before = held();
   tell(status);
   let told = TOLD.get();
   let set = set_account_status(wanted).await;
   if let Err(err) = &set {
      // The one before still holds, unless told of another meanwhile.
      if TOLD.get() == told && held().as_deref() == Some(status) {
         STATUS.set(before.unwrap_or_default());
         TOLD.set(0);
      }
      write(Level::Error, &format!("setting the status: {err}"));
   }
   set.is_ok()
}

/// Forgets the status, which another account has its own of.
pub fn forget() {
   STATUS.with_borrow_mut(String::clear);
   TOLD.set(0);
   ACCOUNT.set(ACCOUNT.get() + 1);
}
