//! The Account Standing button in the title bar, for
//! `Tweak::AccountStandingButton`.
//!
//! It is a [`crate::toolbar`] button under an id no plugin hands out, whose
//! click opens User Settings on Discord's own Account Standing page through
//! [`crate::settings::open_page`].

use std::sync::atomic::{
   AtomicBool,
   Ordering,
};

/// The button's id: below the wasm-owned bit and far above the ids the JS
/// engine counts up from 1.
pub const BUTTON: u64 = 1 << 62;
/// The tooltip, Discord's own page title.
const LABEL: &str = "Account Standing";
/// The Mana icon the button draws.
const ICON: &str = "shield";

static SHOWN: AtomicBool = AtomicBool::new(false);

/// Whether this build can draw the button and open the page.
pub fn ready() -> bool {
   crate::toolbar::ready() && crate::settings::account_standing_page().is_some()
}

/// Draws the button while any plugin holds the tweak.
pub fn enable(on: bool) {
   if SHOWN.swap(on, Ordering::AcqRel) == on {
      return;
   }
   if !on {
      crate::toolbar::remove(BUTTON);
      return;
   }
   match crate::context_menu::map_icon(Some(ICON)) {
      Some(icon) if ready() => crate::toolbar::set(crate::toolbar::HeaderButton {
         id: BUTTON,
         place: crate::toolbar::Place::TitleBar,
         icon,
         art: None,
         label: LABEL.to_owned(),
         priority: 0,
      }),
      _ => SHOWN.store(false, Ordering::Release),
   }
}

/// The button's click, on the toolbar's worker thread.
pub fn pressed() {
   if !SHOWN.load(Ordering::Acquire) {
      return;
   }
   let Some(page) = crate::settings::account_standing_page() else {
      return;
   };
   if !crate::settings::open_page(page) {
      log::warn!("account standing: settings did not open");
   }
}

#[cfg(test)]
mod tests {
   use super::BUTTON;

   #[test]
   fn button_id_is_never_a_plugin_id() {
      assert_eq!(BUTTON & phoenix_runtime::wasm::OWNED, 0);
      assert!(BUTTON > u64::from(u32::MAX));
   }
}
