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
   description: "Stops voice channels without the Use Voice Activity permission from forcing push to talk. Others may still not hear you (Desktop)",
   version: "0.1.0",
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
