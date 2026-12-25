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
   static HELD: RefCell<Option<Held>> = const { RefCell::new(None) };
}

struct NoPushToTalk;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [],
   description: "Bypasses the push-to-talk requirement for voice activity in channels that enforce it.",
   version: "0.1.1",
   author: "Cindercord",
)]
impl Plugin for NoPushToTalk {
   async fn init() -> Result<(), String> {
      match take(Tweak::NoPushToTalk.name()) {
         Ok(held) => HELD.set(Some(held)),
         Err(err) => {
            write(
               Level::Warn,
               &format!("Push to talk stays forced here: {}", err.name()),
            )
         },
      }
      Ok(())
   }
}
