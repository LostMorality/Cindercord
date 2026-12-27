//! Port of Equicord's SortFriends by Megumin and gii.
//! https://github.com/Equicord/Equicord/tree/main/src/plugins/sortFriendRequests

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

#[derive(sunbird_sdk::Settings)]
#[expect(dead_code, reason = "the host reads this switch itself")]
struct Options {
   #[setting(
      key = "showDates",
      title = "Show Dates",
      description = "Show dates on friend requests",
      default = false,
      tweak = FriendRequestDates
   )]
   show_dates: bool,
}

thread_local! {
   static HELD: RefCell<Option<Held>> = const { RefCell::new(None) };
}

struct SortFriends;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [],
   description: "Sorts friend requests by date of receipt",
   version: "0.1.3",
   author: "Megumin, gii",
)]
impl Plugin for SortFriends {
   async fn init() -> Result<(), String> {
      match take(Tweak::SortFriendRequests.name()) {
         Ok(held) => HELD.set(Some(held)),
         Err(err) => {
            write(
               Level::Warn,
               &format!("Friend requests keep Discord's order here: {}", err.name()),
            )
         },
      }
      Ok(())
   }
}
