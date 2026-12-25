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

struct ColorSighted;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [],
   description: "Removes the colorblind-friendly icons from statuses, just like 2015-2017 Discord",
   version: "1.0.0",
   author: "lewisakura",
   min_sunbird: "2026.12.24.1700",
)]
impl Plugin for ColorSighted {
   async fn init() -> Result<(), String> {
      match take(Tweak::PlainStatusIcons.name()) {
         Ok(held) => HELD.set(Some(held)),
         Err(err) => {
            write(
               Level::Warn,
               &format!("The status icons stay here: {}", err.name()),
            )
         },
      }
      Ok(())
   }
}
