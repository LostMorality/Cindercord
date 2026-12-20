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

/// Each tweak with what the log says when it is missing.
const TWEAKS: [(Tweak, &str); 2] = [
   (
      Tweak::BlockedUserTools,
      "The blocked users have no search or profile buttons here",
   ),
   (
      Tweak::SkipBlockedProfilePrompt,
      "Blocked profiles still ask before opening here",
   ),
];

thread_local! {
   static HELD: RefCell<Vec<Held>> = const { RefCell::new(Vec::new()) };
}

struct BetterBlockedUsers;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [],
   description: "Allows you to search in blocked users list, adds profile buttons to it, groups hidden messages and skips the blocked profile prompt",
   version: "1.1.0",
   author: "Cindercord",
)]
impl Plugin for BetterBlockedUsers {
   async fn init() -> Result<(), String> {
      for (tweak, missing) in TWEAKS {
         match take(tweak.name()) {
            Ok(held) => HELD.with_borrow_mut(|all| all.push(held)),
            Err(err) => write(Level::Warn, &format!("{missing}: {}", err.name())),
         }
      }
      Ok(())
   }
}
