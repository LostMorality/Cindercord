//! Port of Equicord's AdvancedPermissions by bastih18.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/advancedPermissions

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

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Card {
   #[choice(value = "hide", label = "Hide it")]
   Hide,
   #[choice(value = "show", label = "Leave it visible")]
   Show,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "simplifiedCard",
      title = "Simplified Card",
      description = "What to do with Discord's simplified permissions card",
      default = Card::Hide
   )]
   simplified_card: Card,
}

#[derive(Default)]
struct Holds {
   advanced: Option<Held>,
   card:     Option<Held>,
}

thread_local! {
   static HELD: RefCell<Holds> = RefCell::new(Holds::default());
}

/// Takes `tweak`, logging why when it is missing.
fn hold(tweak: Tweak, what: &str) -> Option<Held> {
   take(tweak.name())
      .inspect_err(|err| write(Level::Warn, &format!("{what}: {}", err.name())))
      .ok()
}

fn sync_card(card: Card) {
   let held = match card {
      Card::Hide => {
         hold(
            Tweak::HideSimplifiedPermissions,
            "The simplified permissions card still shows here",
         )
      },
      Card::Show => None,
   };
   HELD.with_borrow_mut(|holds| holds.card = held);
}

struct AdvancedPermissions;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [],
   description: "Show advanced permissions card by default.",
   version: "0.1.3",
   author: "bastih18",
)]
impl Plugin for AdvancedPermissions {
   async fn init() -> Result<(), String> {
      let advanced = hold(
         Tweak::AdvancedPermissions,
         "Channel permissions still open on the simplified view here",
      );
      HELD.with_borrow_mut(|holds| holds.advanced = advanced);
      sync_card(Options::load().simplified_card);
      Ok(())
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      sync_card(options.simplified_card);
   }
}
