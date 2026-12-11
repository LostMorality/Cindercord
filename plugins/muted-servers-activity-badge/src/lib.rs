use std::cell::RefCell;

use sunbird::plugin::{
   log::{
      Level,
      write,
   },
   tweaks::{
      Held,
      take,
   },
};
use sunbird_sdk::Tweak;

thread_local! {
   static HELD: RefCell<Vec<Held>> = const { RefCell::new(Vec::new()) };
}

struct MutedServersActivityBadge;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [],
   description: "Keeps the servers activity badge visible even when server is muted (Desktop)",
   version: "0.1.0",
   author: "Cindercord",
)]
impl Plugin for MutedServersActivityBadge {
   async fn init() -> Result<(), String> {
      for tweak in [
         Tweak::MutedServersActivityBadge,
      ] {
         match take(tweak.name()) {
            Ok(held) => HELD.with_borrow_mut(|holds| holds.push(held)),
            Err(err) => {
               write(
                  Level::Warn,
                  &format!("Muted servers still hide their activity badge here: {}", err.name()),
               )
            },
         }
      }
      Ok(())
   }
}
