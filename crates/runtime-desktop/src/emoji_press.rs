//! Tells which emoji a menu was opened on. The menus of a message and of the
//! message box say nothing of what in them was pressed, so while a plugin asks,
//! a clear layer over each emoji and reaction notes the right button on it and
//! lets the press go on to Discord.

use std::{
   ffi::c_void,
   sync::{
      Mutex,
      PoisonError,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
   time::{
      Duration,
      Instant,
   },
};

use crate::{
   gpui::{
      self,
      RawAnyElement,
      RcFnVtbl,
   },
   modal,
};

/// What Discord names an emoji in a message and in the message box, before
/// what tells which it is.
const IN_MESSAGE: &str = "message-emoji:";
const IN_BOX: &str = "composer-emoji";
/// How long after the press its menu may ask, and still be drawn anew.
const FRESH: Duration = Duration::from_secs(60);

static WANTED: AtomicBool = AtomicBool::new(false);
static NOTED: Mutex<Option<Noted>> = Mutex::new(None);
/// The menu that asked last and what it was told, as its rows are kept by the
/// menu alone.
static TOLD: Mutex<Option<(u64, Option<Emoji>)>> = Mutex::new(None);

/// An emoji as its box names it. Neither an `id` nor a `text` is one that
/// can't be read from the name.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
struct Emoji {
   /// A custom emoji's.
   #[serde(skip_serializing_if = "Option::is_none")]
   id:   Option<String>,
   /// Any other, as it is written.
   #[serde(skip_serializing_if = "Option::is_none")]
   text: Option<String>,
   #[serde(skip_serializing_if = "Option::is_none")]
   name: Option<String>,
}

/// Where an emoji is drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Place {
   /// In one of these messages, or on one: the ids around it.
   Message(Vec<u64>),
   Box,
}

struct Layer {
   emoji: Emoji,
   place: Place,
}

struct Noted {
   emoji: Emoji,
   place: Place,
   at:    (f32, f32),
   since: Instant,
}

static VTBL: RcFnVtbl = RcFnVtbl {
   drop_in_place: drop_layer as *const c_void,
   ..RcFnVtbl::zst(press as *const c_void)
};

fn noted() -> std::sync::MutexGuard<'static, Option<Noted>> {
   NOTED.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn ready() -> bool {
   crate::elements::supported() && gpui::layout().is_some() && modal::can_listen()
}

/// Whether a plugin asks. The hook that lays the layers out goes in, and out,
/// at the next flush.
pub fn want(on: bool) {
   if WANTED.swap(on, Ordering::AcqRel) != on {
      crate::mana_theme::request_apply();
      crate::accessories::invalidate_discord_windows();
   }
}

pub fn wanted() -> bool {
   WANTED.load(Ordering::Acquire)
}

/// The emoji `text` names, the rest of the name of a box.
fn read(text: &str) -> Emoji {
   let parts = || text.split([':', '-']).filter(|part| !part.is_empty());
   let id = parts().find(|part| {
      (15..=20).contains(&part.len()) && part.parse::<u64>().is_ok()
   });
   let written = id
      .is_none()
      .then(|| parts().find(|part| !part.is_ascii()))
      .flatten();
   let named = |part: &&str| {
      part.len() > 1
         && part.bytes().any(|b| b.is_ascii_alphabetic())
         && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
   };
   Emoji {
      id:   id.map(str::to_owned),
      text: written.map(str::to_owned),
      name: parts().find(named).map(str::to_owned),
   }
}

/// The emoji of the box `name`, and where it is, given the ids around it.
fn emoji_in(name: &str, ids: impl FnOnce() -> Vec<u64>) -> Option<Layer> {
   if let Some(rest) = name.strip_prefix(IN_MESSAGE) {
      return Some(Layer {
         emoji: read(rest),
         place: Place::Message(ids()),
      });
   }
   if let Some(rest) = name.strip_prefix(IN_BOX) {
      return Some(Layer {
         emoji: read(rest),
         place: Place::Box,
      });
   }
   let (message, key) = crate::reactors::named(name.as_bytes())?;
   let (emoji, _) = key.rsplit_once('-')?;
   let custom = emoji.parse::<u64>().is_ok();
   Some(Layer {
      emoji: Emoji {
         id:   custom.then(|| emoji.to_owned()),
         text: (!custom).then(|| emoji.to_owned()),
         name: None,
      },
      place: Place::Message(vec![message]),
   })
}

/// Whether `name` is that of an emoji's box, told without anything around it.
pub fn names(name: &str) -> bool {
   name.starts_with(IN_MESSAGE)
      || name.starts_with(IN_BOX)
      || crate::reactors::named(name.as_bytes()).is_some()
}

/// The layer that notes a press on the box `name`, when it is an emoji's.
/// `ids` are those of what the box is in.
pub fn layer(name: &str, ids: impl FnOnce() -> Vec<u64>) -> Option<RawAnyElement> {
   let found = emoji_in(name, ids)?;
   let mut layer = gpui::raw_div()?;
   gpui::style_div(&mut layer, |s| {
      s.set(s.at.position, gpui::POSITION_ABSOLUTE);
      s.lengths(&s.at.inset, gpui::gpui_px(0.0));
   });
   let data = Box::into_raw(Box::new(found)).cast::<u8>();
   if !modal::listen_mouse_down(&mut layer, data, &VTBL) {
      // SAFETY: no listener took it.
      unsafe { drop_layer(data) };
      return None;
   }
   gpui::div_any(layer)
}

/// # Safety
/// `data` is from [`layer`], and nothing uses it afterwards.
#[expect(clippy::cast_ptr_alignment, reason = "the data is a boxed `Layer`")]
unsafe extern "C" fn drop_layer(data: *mut u8) {
   // SAFETY: `layer` gave the box away with the listener.
   drop(unsafe { Box::from_raw(data.cast::<Layer>()) });
}

/// Rust ABI like the `Fn::call` slot it fills, see `modal::scrim_press`.
#[expect(clippy::cast_ptr_alignment, reason = "the data is a boxed `Layer`")]
unsafe fn press(
   data: *const u8,
   event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   _app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase != modal::PHASE_CAPTURE || !crate::double_click::right_press(event.cast()) {
         return;
      }
      let at = crate::double_click::press_position(event.cast()).unwrap_or_default();
      let mut noted = noted();
      if modal::hovered(hitbox, window) {
         // SAFETY: the layer this listener owns, which only its drop frees.
         let layer = unsafe { &*data.cast::<Layer>() };
         *noted = Some(Noted {
            emoji: layer.emoji.clone(),
            place: layer.place.clone(),
            at,
            since: Instant::now(),
         });
      } else {
         // Every emoji on screen hears every press, so one beside them all
         // clears what the last one noted.
         noted.take_if(|noted| noted.at != at);
      }
   });
}

/// What the menu with `key` is told of the emoji it opened on: that of
/// `message`, or of the message box without one. `null` for none, and `None`
/// while no plugin asks.
pub fn told(key: u64, message: Option<u64>) -> Option<serde_json::Value> {
   if !wanted() || !ready() {
      return None;
   }
   let emoji = noted()
      .as_ref()
      .filter(|noted| noted.since.elapsed() < FRESH)
      .filter(|noted| {
         match (&noted.place, message) {
            (Place::Message(ids), Some(message)) => ids.contains(&message),
            (Place::Box, None) => true,
            _ => false,
         }
      })
      .map(|noted| noted.emoji.clone());
   let told = serde_json::to_value(&emoji).ok();
   let now = Some((key, emoji));
   let mut last = TOLD.lock().unwrap_or_else(PoisonError::into_inner);
   if *last != now {
      *last = now;
      drop(last);
      crate::menus::forget(key);
   }
   told
}

#[cfg(test)]
mod tests {
   use super::*;

   fn emoji(id: Option<&str>, text: Option<&str>, name: Option<&str>) -> Emoji {
      Emoji {
         id:   id.map(str::to_owned),
         text: text.map(str::to_owned),
         name: name.map(str::to_owned),
      }
   }

   #[test]
   fn reads_an_emoji_however_its_box_names_it() {
      let id = "1470000000000000001";
      assert_eq!(read(id), emoji(Some(id), None, None));
      assert_eq!(read(&format!("blob_cat:{id}")), emoji(Some(id), None, Some("blob_cat")));
      assert_eq!(read(&format!("{id}-3")), emoji(Some(id), None, None));
      assert_eq!(read("\u{1F44D}"), emoji(None, Some("\u{1F44D}"), None));
      assert_eq!(read("thumbsup:\u{1F44D}"), emoji(None, Some("\u{1F44D}"), Some("thumbsup")));
      assert_eq!(read("12"), Emoji::default());
   }

   #[test]
   fn an_emoji_is_in_a_message_on_it_or_in_the_box() {
      let found = |name| emoji_in(name, || vec![7]).map(|layer| (layer.emoji, layer.place));
      let thumb = emoji(None, Some("\u{1F44D}"), None);
      assert_eq!(
         found("message-emoji:\u{1F44D}"),
         Some((thumb.clone(), Place::Message(vec![7])))
      );
      assert_eq!(
         found("reaction-1583000000000000001-\u{1F44D}-n"),
         Some((thumb.clone(), Place::Message(vec![1_583_000_000_000_000_001])))
      );
      assert_eq!(found("composer-emoji-\u{1F44D}"), Some((thumb, Place::Box)));
      assert_eq!(found("message-content-1583000000000000001"), None);
      assert_eq!(found("reaction-add-1583000000000000001"), None);
   }
}
