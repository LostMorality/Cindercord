//! `plugins`: listing and toggling every installed plugin, and showing
//! Cindercord's settings page, for toolbox plugins.

use std::sync::OnceLock;

use crate::wasm::{
   Guest,
   bindings::sunbird::plugin::plugins,
   session::detach,
};

/// What selects Cindercord's settings page, which the platform sets when it
/// has one. True when it could.
static SETTINGS_OPENER: OnceLock<fn() -> bool> = OnceLock::new();

/// Sets what `plugins.open-settings` runs.
pub fn set_settings_opener(open: fn() -> bool) {
   let _ = SETTINGS_OPENER.set(open);
}

impl plugins::Host for Guest {
   fn all(&mut self) -> Vec<plugins::PluginInfo> {
      crate::plugins()
         .into_iter()
         .map(|plugin| {
            plugins::PluginInfo {
               display_name: plugin.header.name.clone().filter(|shown| *shown != plugin.name),
               description:  plugin.header.description.clone(),
               enabled:      plugin.state.is_on(),
               supported:    plugin.state.supported(),
               name:         plugin.name,
            }
         })
         .collect()
   }

   fn set_enabled(&mut self, name: String, enabled: bool) -> Result<(), String> {
      if name == self.plugin.name {
         return if enabled {
            Ok(())
         } else {
            Err("a plugin can't turn itself off".to_owned())
         };
      }
      let found = crate::plugins()
         .into_iter()
         .find(|plugin| plugin.name == name)
         .ok_or_else(|| format!("no plugin {name}"))?;
      if !found.state.supported() {
         return Err(format!("{name} can't run on this platform"));
      }
      if found.state.is_on() == enabled {
         return Ok(());
      }
      log::info!(
         "[{}] turns {name} {}",
         self.plugin.name,
         if enabled { "on" } else { "off" }
      );
      // Starting compiles and stopping waits on the other plugin's store, so
      // neither runs on this guest's thread.
      detach(move || crate::set_enabled(&name, enabled));
      Ok(())
   }

   fn open_settings(&mut self) -> Result<(), String> {
      let open = SETTINGS_OPENER
         .get()
         .ok_or_else(|| "this build has no Cindercord settings page".to_owned())?;
      if open() {
         Ok(())
      } else {
         Err("Discord's settings aren't hooked in this build".to_owned())
      }
   }
}
