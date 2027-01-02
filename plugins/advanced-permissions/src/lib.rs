//! Port of Equicord's AdvancedPermissions by bastih18.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/advancedPermissions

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

/// The switch only counts while the card folds.
const FIELDS: &str = r#"{"fields":{"collapsedByDefault":{"off_while":{"key":"simplifiedCard","is":["hide","show"]}}}}"#;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Choice)]
enum Card {
   #[choice(value = "hide", label = "Hide it")]
   Hide,
   #[choice(value = "collapse", label = "Make it collapsible")]
   Collapse,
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
   #[setting(
      key = "collapsedByDefault",
      title = "Collapsed By Default",
      description = "Start the simplified permissions collapsed.",
      default = false
   )]
   collapsed:       bool,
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

fn sync_card(options: &Options) {
   let held = match options.simplified_card {
      Card::Hide => {
         hold(
            Tweak::HideSimplifiedPermissions,
            "The simplified permissions card still shows here",
         )
      },
      Card::Collapse => {
         let tweak = if options.collapsed {
            Tweak::CollapseSimplifiedPermissionsClosed
         } else {
            Tweak::CollapseSimplifiedPermissions
         };
         hold(tweak, "The simplified permissions card does not fold here")
      },
      Card::Show => None,
   };
   HELD.with_borrow_mut(|holds| holds.card = held);
}

struct AdvancedPermissions;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [surfaces],
   description: "Show advanced permissions card by default.",
   version: "0.2.0",
   min_sunbird: "2027.01.02.0130",
   author: "bastih18",
)]
impl Plugin for AdvancedPermissions {
   async fn init() -> Result<(), String> {
      let advanced = hold(
         Tweak::AdvancedPermissions,
         "Channel permissions still open on the simplified view here",
      );
      HELD.with_borrow_mut(|holds| holds.advanced = advanced);
      sync_card(&Options::load());
      if let Err(err) = call(
         Surface::SettingsPages.name(),
         SettingsPagesOp::StyleFields.name(),
         FIELDS,
      ) {
         write(
            Level::Info,
            &format!("the settings stay ungreyed: {}", err.name()),
         );
      }
      Ok(())
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      sync_card(&options);
   }
}
