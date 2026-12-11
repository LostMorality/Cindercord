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

struct FixCodeblockGap;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [],
   description: "Removes the gap between a code block and the text under it (Desktop)",
   version: "0.1.0",
   author: "Cindercord",
)]
impl Plugin for FixCodeblockGap {
   async fn init() -> Result<(), String> {
      for tweak in [
         Tweak::FixCodeblockGap,
      ] {
         match take(tweak.name()) {
            Ok(held) => HELD.with_borrow_mut(|holds| holds.push(held)),
            Err(err) => {
               write(
                  Level::Warn,
                  &format!("Code blocks keep their gap here: {}", err.name()),
               )
            },
         }
      }
      Ok(())
   }
}
