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

struct BlockKrisp;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [],
   description: "Prevent Krisp from loading",
   version: "1.0.0",
   author: "D3SOX",
   restart: true,
   min_sunbird: "2026.12.24.1700",
)]
impl Plugin for BlockKrisp {
   async fn init() -> Result<(), String> {
      match take(Tweak::BlockKrisp.name()) {
         Ok(held) => HELD.set(Some(held)),
         Err(err) => {
            write(
               Level::Warn,
               &format!("Krisp can't be blocked here: {}", err.name()),
            )
         },
      }
      Ok(())
   }
}
