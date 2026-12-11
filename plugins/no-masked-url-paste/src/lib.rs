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

struct NoMaskedUrlPaste;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [],
   description: "Pasting a link over selected text pastes the link instead of a masked link (Desktop)",
   version: "0.1.0",
   author: "Cindercord",
)]
impl Plugin for NoMaskedUrlPaste {
   async fn init() -> Result<(), String> {
      for tweak in [
         Tweak::NoMaskedUrlPaste,
      ] {
         match take(tweak.name()) {
            Ok(held) => HELD.with_borrow_mut(|holds| holds.push(held)),
            Err(err) => {
               write(
                  Level::Warn,
                  &format!("Pasting a link over text still masks it here: {}", err.name()),
               )
            },
         }
      }
      Ok(())
   }
}
