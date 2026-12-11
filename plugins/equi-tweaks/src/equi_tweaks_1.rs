//! The EquiTweaks options that are native patches, group 1: each one
//! switched on holds its tweak while the plugin runs.

use std::cell::RefCell;

use crate::sunbird::plugin::{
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

use crate::Options;

thread_local! {
   static HELD: RefCell<Vec<Held>> = const { RefCell::new(Vec::new()) };
}

/// Takes the tweak of every option in this group that `options` turns on.
pub fn hold(options: &Options) {
   for (on, tweak) in [
      (options.no_modal_animation, Tweak::NoModalAnimation),
      (options.no_mirrored_camera, Tweak::NoMirroredCamera),
      (options.remove_activity_section, Tweak::RemoveActivitySection),
      (options.show_all_badges, Tweak::ShowAllBadges),
      (options.hide_muted_voice_indicator, Tweak::HideMutedVoiceIndicator),
   ] {
      if !on {
         continue;
      }
      match take(tweak.name()) {
         Ok(held) => HELD.with_borrow_mut(|holds| holds.push(held)),
         Err(err) => {
            write(
               Level::Warn,
               &format!("{} is not available here: {}", tweak.name(), err.name()),
            )
         },
      }
   }
}
