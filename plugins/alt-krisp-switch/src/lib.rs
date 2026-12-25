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

struct AltKrispSwitch;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [],
   description: "Makes the Noise Suppression Popout switch between None and Krisp instead of Krisp and Standard",
   version: "0.1.1",
   author: "Cindercord",
)]
impl Plugin for AltKrispSwitch {
   async fn init() -> Result<(), String> {
      match take(Tweak::AltKrisp.name()) {
         Ok(held) => HELD.set(Some(held)),
         Err(err) => {
            write(
               Level::Warn,
               &format!(
                  "The Krisp switch falls back to Standard here: {}",
                  err.name()
               ),
            )
         },
      }
      Ok(())
   }
}
