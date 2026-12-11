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

struct NoDefaultHangStatus;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [],
   description: "Joining voice no longer sets the automatic default hang status. One you pick yourself stays (Desktop)",
   version: "0.2.0",
   author: "Cindercord",
)]
impl Plugin for NoDefaultHangStatus {
   async fn init() -> Result<(), String> {
      match take(Tweak::NoDefaultHangStatus.name()) {
         Ok(held) => HELD.set(Some(held)),
         Err(err) => {
            write(
               Level::Info,
               &format!(
                  "Nothing to turn off, this build sets no default hang status: {}",
                  err.name()
               ),
            )
         },
      }
      Ok(())
   }
}
