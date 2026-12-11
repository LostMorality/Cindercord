//! Equicord's BetterSettings: Settings opens without its crossfade and its
//! 300 ms open and close delay, through the host's `no-settings-animation`
//! tweak.
//!
//! Discord's native client has no lazy-loaded settings tabs, so `eagerLoad`
//! has nothing to remove, and its settings cog menu is not hooked in this
//! build, so `organizeMenu` is left out until the `menus` surface reaches it.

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
struct Options {
   #[setting(
      key = "disableFade",
      title = "Disable fade",
      description = "Disable the crossfade animation",
      default = true
   )]
   disable_fade: bool,
}

thread_local! {
   static FADE: RefCell<Option<Held>> = const { RefCell::new(None) };
}

/// Holds the tweak while `disable` is on, logging why when it is missing.
fn sync_fade(disable: bool) {
   let held = if disable {
      take(Tweak::NoSettingsAnimation.name())
         .inspect_err(|err| {
            write(
               Level::Warn,
               &format!("Settings still fades in here: {}", err.name()),
            );
         })
         .ok()
   } else {
      None
   };
   FADE.with_borrow_mut(|fade| {
      // Let go of the old hold before the new one is counted.
      *fade = None;
      *fade = held;
   });
}

struct BetterSettings;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [],
   description: "Enhances your settings-menu-opening experience (Desktop)",
   version: "1.0.0",
   author: "Cindercord",
)]
impl Plugin for BetterSettings {
   async fn init() -> Result<(), String> {
      sync_fade(Options::load().disable_fade);
      Ok(())
   }

   async fn setting_changed(_key: OptionsKey, options: Options) {
      sync_fade(options.disable_fade);
   }
}
