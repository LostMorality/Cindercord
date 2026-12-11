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

struct NoUnblockToJump;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [],
   description: "Jumps to messages from blocked or ignored users without asking you to unblock them (Desktop)",
   version: "0.1.0",
   author: "Cindercord",
)]
impl Plugin for NoUnblockToJump {
   async fn init() -> Result<(), String> {
      match take(Tweak::NoUnblockToJump.name()) {
         Ok(held) => HELD.set(Some(held)),
         Err(err) => {
            write(
               Level::Warn,
               &format!(
                  "Jumps to blocked users' messages still ask here: {}",
                  err.name()
               ),
            )
         },
      }
      Ok(())
   }
}
