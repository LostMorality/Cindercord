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

struct NoQuestsOnStartup;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [],
   description: "Stops Discord from opening the Quests page every time it starts. Discord opens where it normally would (Desktop)",
   version: "0.1.0",
   author: "Cindercord",
)]
impl Plugin for NoQuestsOnStartup {
   async fn init() -> Result<(), String> {
      for tweak in [
         Tweak::NoQuestsOnStartup,
      ] {
         match take(tweak.name()) {
            Ok(held) => HELD.with_borrow_mut(|holds| holds.push(held)),
            Err(err) => {
               write(
                  Level::Warn,
                  &format!("Discord may still open Quests on start here: {}", err.name()),
               )
            },
         }
      }
      Ok(())
   }
}
