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

struct SelfForward;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [],
   description: "Lets you forward a message to the channel it is in (Desktop)",
   version: "0.1.0",
   author: "Cindercord",
)]
impl Plugin for SelfForward {
   async fn init() -> Result<(), String> {
      match take(Tweak::ForwardToSelf.name()) {
         Ok(held) => HELD.set(Some(held)),
         Err(err) => {
            write(
               Level::Warn,
               &format!(
                  "The forward picker leaves the current channel out here: {}",
                  err.name()
               ),
            )
         },
      }
      Ok(())
   }
}
