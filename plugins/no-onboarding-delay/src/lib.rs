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

struct NoOnboardingDelay;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [],
   description: "Skips the 3 second wait on a server onboarding's welcome screen (Desktop)",
   version: "0.1.0",
   author: "Cindercord",
)]
impl Plugin for NoOnboardingDelay {
   async fn init() -> Result<(), String> {
      match take(Tweak::NoOnboardingDelay.name()) {
         Ok(held) => HELD.set(Some(held)),
         Err(err) => {
            write(
               Level::Warn,
               &format!("The onboarding welcome waits as usual here: {}", err.name()),
            )
         },
      }
      Ok(())
   }
}
