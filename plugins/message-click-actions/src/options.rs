//! What the settings make of a click.

use sunbird::plugin::{
   settings::define,
   ui::keys_held,
};

use crate::{
   Held,
   Modifier,
   Options,
   sunbird,
};

const EXTRA: &str = "additionalReactEmojis";
const MAX_EXTRA: usize = 8;

/// The keys down at a click.
#[derive(Clone, Copy, Default)]
pub struct Keys {
   backspace: bool,
   delete:    bool,
   pub shift: bool,
   ctrl:      bool,
   alt:       bool,
}

impl Keys {
   /// Which are down now, `delete` being told apart since the host does not
   /// read that one.
   pub fn now(delete: bool) -> Self {
      keys_held().map_or(
         Self {
            delete,
            ..Self::default()
         },
         |held| {
            Self {
               backspace: held.backspace,
               delete,
               shift: held.shift,
               ctrl: held.ctrl,
               alt: held.alt,
            }
         },
      )
   }

   /// Whether the click has `modifier`, where none means no key at all.
   pub const fn press(self, modifier: Held) -> bool {
      match modifier {
         Held::None => !(self.backspace || self.delete || self.shift || self.ctrl || self.alt),
         Held::Backspace => self.backspace,
         Held::Delete => self.delete,
         Held::Shift => self.shift,
         Held::Ctrl => self.ctrl,
         Held::Alt => self.alt,
      }
   }
}

impl From<Modifier> for Held {
   fn from(modifier: Modifier) -> Self {
      match modifier {
         Modifier::None => Self::None,
         Modifier::Shift => Self::Shift,
         Modifier::Ctrl => Self::Ctrl,
         Modifier::Alt => Self::Alt,
      }
   }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
   Delete,
   CopyLink,
   CopyId,
   CopyContent,
   CopyUserId,
   Edit,
   Reply,
   Quote,
   React,
   Pin,
   OpenThread,
   OpenTab,
}

impl Action {
   fn named(name: &str) -> Option<Self> {
      Some(match name {
         "DELETE" => Self::Delete,
         "COPY_LINK" => Self::CopyLink,
         "COPY_ID" => Self::CopyId,
         "COPY_CONTENT" => Self::CopyContent,
         "COPY_USER_ID" => Self::CopyUserId,
         "EDIT" => Self::Edit,
         "REPLY" => Self::Reply,
         "QUOTE" => Self::Quote,
         "REACT" => Self::React,
         "PIN" => Self::Pin,
         "OPEN_THREAD" => Self::OpenThread,
         "OPEN_TAB" => Self::OpenTab,
         _ => return None,
      })
   }
}

/// An action and the key it needs.
#[derive(Clone, Copy)]
pub struct Bound {
   pub action: Option<Action>,
   pub needs:  Held,
}

impl Options {
   /// Puts the page up. The field for more emojis shows while they are added.
   pub fn show(&self) {
      let mut specs = Self::specs().to_vec();
      specs.retain(|spec| self.add_additional_reacts || spec.key != EXTRA);
      define(&specs);
   }

   pub const fn needs_delete_key(&self) -> bool {
      matches!(self.single_click_modifier, Held::Delete)
         || matches!(self.single_click_others_modifier, Held::Delete)
   }

   pub fn single(&self, own: bool) -> Bound {
      let (action, needs) = if own {
         (self.single_click_action, self.single_click_modifier)
      } else {
         (
            self.single_click_others_action,
            self.single_click_others_modifier,
         )
      };
      Bound {
         action: Action::named(action.as_str()),
         needs,
      }
   }

   pub fn double(&self, own: bool) -> Bound {
      let action = if own {
         self.double_click_action.as_str()
      } else {
         self.double_click_others_action.as_str()
      };
      Bound {
         action: Action::named(action),
         needs:  self.double_click_modifier.into(),
      }
   }

   pub fn triple(&self) -> Bound {
      Bound {
         action: Action::named(self.triple_click_action.as_str()),
         needs:  self.triple_click_modifier.into(),
      }
   }

   /// Whether the double click may act with `keys` down. Without a modifier
   /// set it takes any.
   pub fn doubles(&self, own: bool, keys: Keys) -> bool {
      let bound = self.double(own);
      bound.action.is_some() && (bound.needs == Held::None || keys.press(bound.needs))
   }

   /// Whether the double click waits for a third one.
   pub fn defers(&self, own: bool, keys: Keys) -> bool {
      let triple = self.triple();
      self.defer_double_click_for_triple
         && self.doubles(own, keys)
         && triple.action.is_some()
         && keys.press(triple.needs)
         && triple.needs == self.double(own).needs
   }

   /// The emojis to react with, the first one toggled.
   pub fn emojis(&self) -> Vec<String> {
      let mut emojis = normalize(&self.react_emoji).into_iter().collect::<Vec<_>>();
      if self.add_additional_reacts {
         let more = self
            .additional_react_emojis
            .split(['\n', ','])
            .filter_map(normalize)
            .take(MAX_EXTRA);
         emojis.extend(more);
      }
      let mut seen = std::collections::HashSet::new();
      emojis.retain(|emoji| seen.insert(emoji.clone()));
      emojis
   }
}

/// An emoji as Discord's reactions name it: `name:id` for a custom one, written
/// that way, as `:name:id` or as `<a:name:id>`.
fn normalize(emoji: &str) -> Option<String> {
   let emoji = emoji.trim();
   if emoji.is_empty() {
      return None;
   }
   let custom = || {
      let inner = emoji
         .strip_prefix('<')
         .map_or(emoji, |inner| inner.strip_prefix("a:").unwrap_or(inner));
      let inner = inner.strip_prefix(':').unwrap_or(inner);
      let (name, id) = inner.strip_suffix('>').unwrap_or(inner).rsplit_once(':')?;
      // Discord tells apart emojis of one name with `~1`.
      let name = name
         .split_once('~')
         .filter(|(_, count)| count.bytes().all(|byte| byte.is_ascii_digit()))
         .map_or(name, |(name, _)| name);
      let named = !name.is_empty()
         && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'));
      let numbered = !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit());
      (named && numbered).then(|| format!("{name}:{id}"))
   };
   Some(custom().unwrap_or_else(|| emoji.to_owned()))
}
