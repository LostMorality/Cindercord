use std::cell::RefCell;

use sunbird::plugin::{
   log::{
      Level,
      write,
   },
   surfaces::call,
   tweaks::{
      Held,
      take,
   },
};
use sunbird_sdk::{
   SettingsPagesOp,
   Surface,
   Tweak,
};

/// Looks of the settings the page has no word for. Older clients leave them out.
const FIELDS: &str = r##"{"fields":{"about":{"warning":true}}}"##;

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
   grants: [surfaces],
   description: "Prevents in-call/PiP previews (screenshare, streams, etc) from pausing even if the client loses focus",
   version: "1.0.1",
   author: "vappstar",
   min_sunbird: "2026.12.24.1700",
)]
impl Plugin for NeverPausePreviews {
   async fn init() -> Result<(), String> {
      let _ = call(
         Surface::SettingsPages.name(),
         SettingsPagesOp::StyleFields.name(),
         FIELDS,
      );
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
