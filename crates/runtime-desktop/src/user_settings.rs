//! Discord's own user settings update,
//! [`phoenix_sigs::locate::settings::user_settings_set`], used to turn the
//! account's switches on and off, and set its status and other texts, locally
//! instead of sending a raw settings-proto request.

use std::{
   ffi::c_void,
   sync::OnceLock,
};

use phoenix_runtime::{
   AccountStatus,
   discord::DiscordError,
};
use phoenix_sigs::locate::settings::SETTING_TEXT;

/// `status.show_current_game`'s dotted key in Discord's settings handler.
pub const GAME_ACTIVITY: &str = "status.show_current_game";

/// The account's status, and what it can be.
const STATUS: &str = "status.status";
const STATUSES: [&str; 4] = ["online", "idle", "dnd", "invisible"];

/// The account theme's dotted key.
const THEME: &str = "appearance.theme";

/// The themes that key takes, by the number `ManaTheme` holds each under.
const THEMES: [&str; 4] = ["dark", "light", "darker", "midnight"];

/// The tagged value Discord's settings handler takes for a bool setting.
const BOOL_TAG: u64 = 0x8000_0000_0000_0001;

/// The handler's return buffer, a `Result` Discord writes in its first word.
/// Its error enum uses discriminants 0..=0x20, so `Ok(())` is the niche value
/// `0xFFFFFFFF`.
const RESULT_SIZE: usize = 0x80;

/// A bool setting value as Discord's `ops/settings.rs` handler reads it.
#[repr(C)]
struct BoolValue {
   tag:   u64,
   value: u64,
}

/// A text setting value, a `String` after the tag. The handler takes it by
/// reference and parses it.
#[repr(C)]
struct TextValue {
   tag:      u64,
   /// 0, so that nothing could ever free text of ours.
   capacity: usize,
   text:     *const u8,
   len:      usize,
}

/// The located setter, callable x86-style through an arm64 `sret` thunk.
static SETTER: OnceLock<usize> = OnceLock::new();
/// Set once the setter is known to take the status as a [`TextValue`].
static TAKES_STATUS: OnceLock<()> = OnceLock::new();
/// Set once the setter is known to take the theme as a [`TextValue`].
static TAKES_THEME: OnceLock<()> = OnceLock::new();

type SetFn = unsafe extern "C" fn(
   out: *mut u8,
   client: *const c_void,
   key: *const u8,
   key_len: usize,
   value: *const c_void,
) -> *mut u8;

pub fn install(ix: &crate::located::LazyIndex<'_>) {
   match crate::located::USER_SETTINGS_SET.get(ix) {
      Ok(func) => {
         match crate::sret_wrap(func) {
            Ok(call) => {
               let _ = SETTER.set(call);
            },
            Err(err) => log::warn!("user settings set: {err}"),
         }
      },
      Err(err) => log::warn!("user settings set: {err}"),
   }
}

/// Checks that the setter takes the account's status, apart from [`install`]
/// so a miss leaves the switches on.
pub fn install_status(ix: &crate::located::LazyIndex<'_>) {
   match crate::located::USER_SETTINGS_STATUS.get(ix) {
      Ok(_) => {
         let _ = TAKES_STATUS.set(());
      },
      Err(err) => log::warn!("account status: {err}"),
   }
}

/// Checks that the setter takes the account's theme, apart from the others as
/// [`install_status`] is.
pub fn install_theme(ix: &crate::located::LazyIndex<'_>) {
   match crate::located::USER_SETTINGS_THEME.get(ix) {
      Ok(_) => {
         let _ = TAKES_THEME.set(());
      },
      Err(err) => log::warn!("account theme: {err}"),
   }
}

/// The name of the theme `ManaTheme` holds under `base`.
pub fn theme_name(base: u8) -> Option<&'static str> {
   THEMES.get(usize::from(base)).copied()
}

/// Sets the theme of the account in front, as picking it in Discord's
/// Appearance page does. A name Discord doesn't have is refused.
pub fn set_theme(name: &str) -> Result<(), DiscordError> {
   let text = THEMES
      .into_iter()
      .find(|&theme| theme == name)
      .ok_or_else(|| {
         DiscordError::SettingRefused {
            setting: THEME.to_owned(),
         }
      })?;
   set_text(THEME, text)
}

/// Sets the status of the account in front, as picking it in Discord does.
pub fn set_status(status: AccountStatus) -> Result<(), DiscordError> {
   set_text(STATUS, status.name())
}

/// Turns switch `key` on or off for the account in front through Discord's
/// own settings update, which validates the setting, updates local state and
/// schedules Discord's settings save. A key that names no switch is refused.
pub fn set_switch(key: &str, on: bool) -> Result<(), DiscordError> {
   let value = BoolValue {
      tag:   BOOL_TAG,
      value: u64::from(on),
   };
   // SAFETY: a value as the handler reads a bool setting's.
   unsafe { set(key, (&raw const value).cast()) }
}

/// Sets text setting `key`, as [`set_switch`] does a switch. Discord takes any
/// text for the status, so one it has no name for is refused here. A key the
/// locators check is refused where the setter takes another layout for it.
pub fn set_text(key: &str, text: &str) -> Result<(), DiscordError> {
   if key == STATUS && !STATUSES.contains(&text) {
      return Err(DiscordError::SettingRefused {
         setting: key.to_owned(),
      });
   }
   let (takes, what) = match key {
      STATUS => (TAKES_STATUS.get(), "Discord's account status setter"),
      THEME => (TAKES_THEME.get(), "Discord's account theme setter"),
      _ => (Some(&()), ""),
   };
   takes.ok_or(DiscordError::NotInBuild { what })?;
   let value = TextValue {
      tag:      SETTING_TEXT,
      capacity: 0,
      text:     text.as_ptr(),
      len:      text.len(),
   };
   // SAFETY: a value as the handler reads a text setting's.
   unsafe { set(key, (&raw const value).cast()) }
}

/// # Safety
///
/// `value` is a tagged value as Discord's settings handler reads one, that
/// outlives the call.
unsafe fn set(key: &str, value: *const c_void) -> Result<(), DiscordError> {
   let setter = *SETTER.get().ok_or(DiscordError::NotInBuild {
      what: "Discord's user settings setter",
   })?;
   let client = crate::clients::for_front().ok_or(DiscordError::NoSession)?;
   let handle = client;
   let mut out = [0u8; RESULT_SIZE];
   // SAFETY: `setter` is the located `ops/settings.rs` handler, wrapped as
   // x86-style sret on arm64; `handle` is one of the client `Arc`s kept alive
   // by `clients`, passed as the one-word `&Client` handle Discord's callers
   // use; `key` outlives the call and the caller vouches for `value`.
   let _ = unsafe {
      std::mem::transmute::<usize, SetFn>(setter)(
         out.as_mut_ptr(),
         (&raw const handle).cast(),
         key.as_ptr(),
         key.len(),
         value,
      )
   };
   let status = u32::from_ne_bytes([out[0], out[1], out[2], out[3]]);
   if status == u32::MAX {
      Ok(())
   } else {
      Err(DiscordError::SettingRefused {
         setting: key.to_owned(),
      })
   }
}

#[cfg(test)]
mod tests {
   use std::mem::offset_of;

   use super::*;

   #[test]
   fn names_the_theme_mana_holds() {
      assert_eq!(theme_name(0), Some("dark"));
      assert_eq!(theme_name(2), Some("darker"));
      assert_eq!(theme_name(4), None);
      assert!(matches!(
         set_theme("ash"),
         Err(DiscordError::SettingRefused { .. })
      ));
   }

   /// Where `user_settings_status` checks that the handler reads the text.
   #[test]
   fn a_text_value_is_a_tag_and_a_string() {
      assert_eq!(offset_of!(TextValue, tag), 0);
      assert_eq!(offset_of!(TextValue, capacity), 0x8);
      assert_eq!(offset_of!(TextValue, text), 0x10);
      assert_eq!(offset_of!(TextValue, len), 0x18);
   }
}
