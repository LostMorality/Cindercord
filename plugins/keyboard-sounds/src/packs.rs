//! The sound packs, and the keys that play them.

use crate::Kind;

const SOUNDS: &str =
   "https://raw.githubusercontent.com/Equicord/Equibored/main/sounds/keyboardSounds";

pub struct Pack {
   folder:     &'static str,
   backspaces: &'static [&'static str],
   enters:     &'static [&'static str],
   arrows:     &'static [&'static str],
   others:     &'static [&'static str],
   /// Whether arrow keys play anything, as those are ignored otherwise.
   has_arrows: bool,
}

pub const OPERA_GX: Pack = Pack {
   folder:     "operagx",
   backspaces: &["backspace.wav"],
   enters:     &[],
   arrows:     &[],
   others:     &["click1.wav", "click2.wav", "click3.wav"],
   has_arrows: false,
};

pub const OSU: Pack = Pack {
   folder:     "osu",
   backspaces: &["key-delete.mp3"],
   enters:     &["key-confirm.mp3"],
   arrows:     &["key-movement.mp3"],
   others:     &[
      "key-press-1.mp3",
      "key-press-2.mp3",
      "key-press-3.mp3",
      "key-press-4.mp3",
   ],
   has_arrows: true,
};

impl Pack {
   const fn files(&self, kind: Kind) -> &'static [&'static str] {
      match kind {
         Kind::Backspace => self.backspaces,
         Kind::Enter => self.enters,
         Kind::Arrow => self.arrows,
         Kind::Other => self.others,
      }
   }

   /// The sounds of `kind`'s own, by address.
   pub fn urls(&self, kind: Kind) -> Vec<String> {
      self
         .files(kind)
         .iter()
         .map(|file| format!("{SOUNDS}/{}/{file}", self.folder))
         .collect()
   }

   /// Whose sounds a key of `kind` plays, if any.
   pub fn sounds_of(&self, kind: Kind) -> Option<Kind> {
      if kind == Kind::Arrow && !self.has_arrows {
         return None;
      }
      Some(if self.files(kind).is_empty() {
         Kind::Other
      } else {
         kind
      })
   }
}

const NAMED: [&str; 15] = [
   "space",
   "tab",
   "escape",
   "delete",
   "insert",
   "home",
   "end",
   "pageup",
   "pagedown",
   "menu",
   "pause",
   "print",
   "clear",
   "back",
   "forward",
];

/// The kind of the key the client calls `name`, `None` for one that never plays
/// anything.
pub fn kind_of(name: &str) -> Option<Kind> {
   const SILENT: [&str; 9] = [
      "shift", "control", "alt", "platform", "cmd", "super", "fn", "function", "capslock",
   ];
   let name = name.to_ascii_lowercase();
   match name.as_str() {
      "backspace" => Some(Kind::Backspace),
      "enter" => Some(Kind::Enter),
      "up" | "right" | "left" | "down" => Some(Kind::Arrow),
      name if SILENT.contains(&name) || name.contains("audio") || name.contains("media") => None,
      _ => Some(Kind::Other),
   }
}

/// Every key that can play a sound, by the name the client has for it. A
/// letter key goes by the character the user's layout types with it.
pub fn keys() -> Vec<(Kind, String)> {
   let mut keys = vec![
      (Kind::Backspace, "backspace".to_owned()),
      (Kind::Enter, "enter".to_owned()),
   ];
   for arrow in ["up", "right", "left", "down"] {
      keys.push((Kind::Arrow, arrow.to_owned()));
   }
   // Latin, Greek, Cyrillic, Hebrew and Arabic.
   let typed = [
      '!'..='~',
      '\u{a1}'..='\u{17f}',
      '\u{386}'..='\u{3ce}',
      '\u{430}'..='\u{45f}',
      '\u{490}'..='\u{491}',
      '\u{5d0}'..='\u{5ea}',
      '\u{621}'..='\u{64a}',
   ];
   let others = NAMED
      .iter()
      .map(|&name| name.to_owned())
      .chain((1..=24).map(|number| format!("f{number}")))
      .chain(
         typed
            .into_iter()
            .flatten()
            .filter(|char| !char.is_uppercase())
            .map(String::from),
      );
   keys.extend(others.map(|key| (Kind::Other, key)));
   keys
}
