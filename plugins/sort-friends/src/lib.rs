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
      title = "Show dates",
      description = "Show when each friend request was sent",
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
   description: "Sorts pending friend requests newest first, optionally with the date each was sent (Desktop)",
   version: "0.1.0",
   author: "Cindercord",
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
