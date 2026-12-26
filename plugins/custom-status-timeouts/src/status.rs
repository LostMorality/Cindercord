//! The account's status setting, as the client has it now.

use std::cell::RefCell;

use sunbird_sdk::{
   USER_SETTINGS,
   UserSettings,
};

use crate::{
   sunbird::plugin::{
      discord_write::{
         AccountStatus,
         set_account_status,
      },
      json::Value,
      stores::{
         Cell,
         sql,
      },
   },
   told::Told,
};

/// `settings.type` of the settings that hold the status.
const PRELOADED: u64 = 1;
/// What a status never picked shows as, and what one goes back to.
pub const ONLINE: &str = "online";

thread_local! {
   static TOLD: RefCell<Told> = const { RefCell::new(Told::new()) };
}

/// The status now.
pub async fn current() -> Result<String, String> {
   if let Some(told) = TOLD.with_borrow(Told::now) {
      return Ok(told);
   }
   let rows = sql(USER_SETTINGS.to_owned(), Vec::new()).await?.rows;
   if let Some(told) = TOLD.with_borrow(Told::now) {
      return Ok(told);
   }
   match rows.first().and_then(|row| row.first()) {
      Some(Cell::Blob(settings)) => {
         Ok(UserSettings::new(settings)
            .status()
            .unwrap_or(ONLINE)
            .to_owned())
      },
      _ => Err("the settings can't be read".to_owned()),
   }
}

/// The status a `USER_SETTINGS_PROTO_UPDATE` holds, none when it is about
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
      None => ONLINE,
   };
   TOLD.with_borrow_mut(|told| told.hear(Some(status.to_owned())));
   Some(status.to_owned())
}

pub async fn set(status: &str) -> Result<(), String> {
   let wanted = match status {
      "idle" => AccountStatus::Idle,
      "dnd" => AccountStatus::DoNotDisturb,
      "invisible" => AccountStatus::Invisible,
      _ => AccountStatus::Online,
   };
   let tried = TOLD.with_borrow_mut(|told| told.begin(status));
   let set = set_account_status(wanted).await;
   TOLD.with_borrow_mut(|told| told.end(tried, set.is_ok()));
   set
}

/// Forgets the status, which another account has its own of.
pub fn forget() {
   TOLD.with_borrow_mut(|told| told.hear(None));
}
