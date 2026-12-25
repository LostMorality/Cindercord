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

struct DontRoundMyTimestamps;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [],
   description: "Always rounds relative timestamps down, so 7.6y becomes 7y instead of 8y",
   version: "0.1.1",
   author: "Cindercord",
)]
impl Plugin for DontRoundMyTimestamps {
   async fn init() -> Result<(), String> {
      match take(Tweak::FloorRelativeTime.name()) {
         Ok(held) => HELD.set(Some(held)),
         Err(err) => {
            write(
               Level::Warn,
               &format!("Relative times stay rounded here: {}", err.name()),
            )
         },
      }
      Ok(())
   }
}
