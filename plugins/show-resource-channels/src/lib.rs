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

struct ShowResourceChannels;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [],
   description: "shows the channels hidden behind the server resources in the channel list",
   version: "1.0.0",
   author: "VillainsRule",
   min_sunbird: "2026.12.24.1700",
)]
impl Plugin for ShowResourceChannels {
   async fn init() -> Result<(), String> {
      match take(Tweak::ShowResourceChannels.name()) {
         Ok(held) => HELD.set(Some(held)),
         Err(err) => {
            write(
               Level::Warn,
               &format!("Resource channels stay hidden here: {}", err.name()),
            )
         },
      }
      Ok(())
   }
}
