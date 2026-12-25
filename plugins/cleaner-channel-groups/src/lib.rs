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

struct CleanerChannelGroups;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [],
   description: "Hides all channels in collapsed categories, even if they have unread messages.",
   version: "1.0.0",
   author: "justjxke",
   min_sunbird: "2026.12.24.1700",
)]
impl Plugin for CleanerChannelGroups {
   async fn init() -> Result<(), String> {
      match take(Tweak::HideCollapsedChannels.name()) {
         Ok(held) => HELD.set(Some(held)),
         Err(err) => {
            write(
               Level::Warn,
               &format!(
                  "Collapsed categories still show unread channels here: {}",
                  err.name()
               ),
            )
         },
      }
      Ok(())
   }
}
