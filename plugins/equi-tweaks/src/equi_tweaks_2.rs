//! The EquiTweaks options that are native patches, group 2: each one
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
      (options.remove_channel_suggestions, Tweak::RemoveChannelSuggestions),
      (options.no_adopt_tag_prompt, Tweak::NoAdoptTagPrompt),
      (options.restore_file_download_button, Tweak::RestoreFileDownloadButton),
      (options.force_role_icon, Tweak::ForceRoleIcon),
      (options.account_standing_button, Tweak::AccountStandingButton),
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
