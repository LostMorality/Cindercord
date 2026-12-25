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

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "about",
      title = "",
      description = "This plugin will cause discord to use more resources than normal"
   )]
   _about: (),
}

struct NeverPausePreviews;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [],
   description: "Prevents in-call/PiP previews (screenshare, streams, etc) from pausing even if the client loses focus",
   version: "1.0.0",
   author: "vappstar",
   min_sunbird: "2026.12.24.1700",
)]
impl Plugin for NeverPausePreviews {
   async fn init() -> Result<(), String> {
      match take(Tweak::NeverPausePreviews.name()) {
         Ok(held) => HELD.set(Some(held)),
         Err(err) => {
            write(
               Level::Warn,
               &format!("Previews still pause here: {}", err.name()),
            )
         },
      }
      Ok(())
   }
}
