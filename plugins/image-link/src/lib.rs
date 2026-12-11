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

struct ImageLink;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [],
   description: "Keeps a message's link showing when it is only an image or GIF embed (Desktop)",
   version: "0.1.0",
   author: "Cindercord",
)]
impl Plugin for ImageLink {
   async fn init() -> Result<(), String> {
      match take(Tweak::KeepImageLinks.name()) {
         Ok(held) => HELD.set(Some(held)),
         Err(err) => {
            write(
               Level::Warn,
               &format!("Image links stay hidden here: {}", err.name()),
            )
         },
      }
      Ok(())
   }
}
