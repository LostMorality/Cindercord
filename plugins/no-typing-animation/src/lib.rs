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

struct NoTypingAnimation;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [],
   description: "Disables the CPU-intensive typing dots animation",
   version: "1.0.1",
   author: "AutumnVN",
   min_sunbird: "2026.12.27.0302",
)]
impl Plugin for NoTypingAnimation {
   async fn init() -> Result<(), String> {
      match take(Tweak::NoAnimationTypingDots.name()) {
         Ok(held) => HELD.set(Some(held)),
         Err(err) => {
            write(
               Level::Warn,
               &format!("The typing dots keep moving here: {}", err.name()),
            )
         },
      }
      Ok(())
   }
}
