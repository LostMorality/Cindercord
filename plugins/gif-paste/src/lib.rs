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

struct GifPaste;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [],
   description: "Makes picking a gif in the gif picker insert a link into the chatbox instead of instantly sending it",
   version: "0.1.1",
   author: "Sunbird",
)]
impl Plugin for GifPaste {
   async fn init() -> Result<(), String> {
      match take(Tweak::GifPaste.name()) {
         Ok(held) => HELD.set(Some(held)),
         Err(err) => {
            write(
               Level::Warn,
               &format!("GIFs still send here: {}", err.name()),
            )
         },
      }
      Ok(())
   }
}
