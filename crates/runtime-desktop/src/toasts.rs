//! Discord's own toasts ([`phoenix_sigs::locate::toast`]), which plugins show
//! through the `notices` surface.

use std::{
   ffi::c_void,
   sync::OnceLock,
};

use phoenix_sigs::locate::toast;

use crate::gpui::SharedString;

/// Which windows show a toast: a zero word names all of them, and the rest is
/// then never read.
type Target = [usize; 3];
/// `fn(&Target, &mut App, &SharedString, kind)`, which takes the text over.
type ToastFn = unsafe extern "C" fn(*const Target, *mut c_void, *const SharedString, u8);

static TOAST: OnceLock<ToastFn> = OnceLock::new();

/// The look of a toast, by its place among Discord's own kinds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub enum Kind {
   #[default]
   Message  = 0,
   Success  = 1,
   Critical = 2,
}

impl Kind {
   /// The theme color of a banner standing in for it, `None` for the accent.
   pub const fn token(self) -> Option<&'static str> {
      match self {
         Self::Message => None,
         Self::Success => Some("toast-success-border"),
         Self::Critical => Some("toast-critical-border"),
      }
   }
}

pub fn install(ix: &crate::located::LazyIndex<'_>) {
   match crate::located::get("toast::show_toast", || toast::show_toast(ix)) {
      Ok(toast) => {
         // SAFETY: the located function, whose ABI `ToastFn` names.
         let toast = unsafe { std::mem::transmute::<usize, ToastFn>(toast) };
         let _ = TOAST.set(toast);
      },
      Err(err) => log::warn!("toasts: {err}, showing banners"),
   }
}

/// Discord's own toasts need its App on the UI thread, which isn't reached here.
#[cfg(not(any(x86_desktop, target_os = "macos")))]
pub const fn show(_text: &str, _kind: Kind) -> bool {
   false
}

/// Queues Discord's own toast, false where this build has none to call or no
/// window to show it in.
#[cfg(any(x86_desktop, target_os = "macos"))]
pub fn show(text: &str, kind: Kind) -> bool {
   let Some(&toast) = TOAST.get() else {
      return false;
   };
   let text = text.to_owned();
   crate::redraw::with_app(Box::new(move |app| {
      let text = SharedString::from_str(&text);
      // No window of its own, so every one shows it.
      let everywhere = [0; 3];
      // SAFETY: Discord's own function with its live App inside an update on
      // the UI thread, as its buttons call it. It copies the text out of
      // `text`, which has no drop of its own, and frees that copy.
      unsafe { toast(&raw const everywhere, app, &raw const text, kind as u8) };
   }))
}

#[cfg(test)]
mod tests {
   use super::Kind;

   #[test]
   fn kinds_read_by_name_and_count_as_discords() {
      let read = |name: &str| serde_json::from_str::<Kind>(name).ok();
      assert_eq!(read(r#""critical""#), Some(Kind::Critical));
      assert_eq!(read(r#""warning""#), None);
      let places = [Kind::Message, Kind::Success, Kind::Critical].map(|kind| kind as u8);
      assert_eq!(places, [0, 1, 2]);
   }
}
