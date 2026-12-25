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
   description: "Allows you to jump to messages of blocked or ignored users and likely spammers without unblocking them",
   version: "0.1.1",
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
