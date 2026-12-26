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

// Like Vencord's AlwaysExpandRoles. A profile popout draws its roles collapsed under a
// "View All Roles" toggle. One tweak opens the list and keeps the toggle, the other draws
// every role with no toggle.

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "hideArrow",
      title = "Hide Arrow",
      description = "Hide Arrow",
      default = false
   )]
   hide_arrow: bool,
}

thread_local! {
   static HELD: RefCell<Option<Held>> = const { RefCell::new(None) };
}

/// Takes the tweak for `hide_arrow`, or the other one where this build lacks it.
fn expand(hide_arrow: bool) {
   HELD.take();
   let (wanted, other) = if hide_arrow {
      (Tweak::ExpandProfileRoles, Tweak::OpenProfileRoles)
   } else {
      (Tweak::OpenProfileRoles, Tweak::ExpandProfileRoles)
   };
   match take(wanted.name()).or_else(|_| take(other.name())) {
      Ok(held) => HELD.set(Some(held)),
      Err(err) => {
         write(
            Level::Warn,
            &format!(
               "profile popouts cannot expand their roles on this build of Phoenix: {}",
               err.name()
            ),
         )
      },
   }
}

struct AlwaysExpandRoles;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [],
   description: "Always expands the role list in profile popouts",
   version: "1.1.0",
   author: "surgedevs, michei69",
)]
impl Plugin for AlwaysExpandRoles {
   async fn init() -> Result<(), String> {
      expand(Options::load().hide_arrow);
      Ok(())
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      expand(options.hide_arrow);
   }
}
