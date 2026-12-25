use std::cell::RefCell;

use sunbird::plugin::tweaks::{
   Held,
   take,
};
use sunbird_sdk::Tweak;

thread_local! {
   static HELD: RefCell<Option<Held>> = const { RefCell::new(None) };
}

struct AlwaysExpandProfiles;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [],
   description: "Always expands profile popouts to the full modal",
   version: "1.0.0",
   author: "thororen",
   min_sunbird: "2026.12.24.1700",
)]
impl Plugin for AlwaysExpandProfiles {
   async fn init() -> Result<(), String> {
      let held = take(Tweak::AlwaysExpandProfiles.name()).map_err(|err| err.name())?;
      HELD.set(Some(held));
      Ok(())
   }
}
