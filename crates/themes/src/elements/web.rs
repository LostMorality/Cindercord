//! The class names of Discord's web client, read as the elements they stand
//! for, so that a theme written for the web also gives the panels its colors.
//!
//! A web class is a word and a hash that changes with Discord's builds
//! (`sidebar_5e434`), so themes also write `[class*="sidebar_"]`. Only words
//! that name one surface of the window are read: `container_` or `title_`
//! name hundreds of elements.

use crate::{
   css::{
      Scope,
      classify_compound,
   },
   elements::props::{
      Edges,
      Prop,
   },
   read::bare,
};

/// The message box, and the box in it that Discord fills again.
const MESSAGE_BOX: &str = "#composer-area > div:not([id]):not(:nth-child(3))";
const MESSAGE_BOX_FILL: &str =
   "#composer-area > div:not([id]):not(:nth-child(3)) > div:nth-child(2)";

/// A class word and the element it stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Named {
   pub(super) word:   &'static str,
   pub(super) select: &'static str,
   /// Whether the web draws it inside another word of the same element.
   inner:             bool,
}

const fn outer(word: &'static str, select: &'static str) -> Named {
   Named {
      word,
      select,
      inner: false,
   }
}

const fn inner(word: &'static str, select: &'static str) -> Named {
   Named {
      word,
      select,
      inner: true,
   }
}

pub(super) const SURFACES: [Named; 14] = [
   outer("sidebar", "#sidebar-nav"),
   outer("sidebarList", "#sidebar-nav > #channels"),
   outer("privateChannels", "#dm-list-box"),
   outer("panels", "#user-panels"),
   outer("guilds", "#rail-nav > #rail"),
   outer("chat", "#chat-pane"),
   inner("chatContent", "#chat-pane"),
   outer("channelTextArea", MESSAGE_BOX),
   outer("membersWrap", "#member-list-aside"),
   inner("members", "#member-list-aside"),
   outer("member", "#member"),
   outer("newMessagesBar", "#new-messages-bar-controls::box"),
   outer("nowPlayingColumn", "#friends-active-now"),
   outer("peopleColumn", "#friends-tab-panel"),
];

/// The mode a web selector names. The client has a single dark mode, the web
/// has three.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum When {
   Always,
   Light,
   Dark,
   Darker,
   Midnight,
}

impl When {
   fn of(scope: Scope, word: &str) -> Self {
      match scope {
         Scope::Both => Self::Always,
         Scope::Light => Self::Light,
         Scope::Dark => Self::Dark,
         Scope::DarkVariant if word.to_ascii_lowercase().contains("midnight") => Self::Midnight,
         Scope::DarkVariant => Self::Darker,
      }
   }
}

/// What a web selector styles here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Surface {
   pub(super) select: &'static str,
   pub(super) when:   When,
   inner:             bool,
}

impl Surface {
   /// Reads `text` if its last part is a web class of [`SURFACES`] and the
   /// parts in front hold it: other surfaces, or what holds the whole window
   /// (`.visual-refresh`, `#app-mount`). A surface is one element, so the
   /// parts in front only say in which mode the rule applies.
   pub(super) fn read(text: &str) -> Option<Self> {
      let mut words = parts(text);
      let Named { select, inner, .. } = surface(words.pop()?)?;
      let mut when = When::Always;
      for word in words {
         match classify_compound(word, 0) {
            Some(Scope::Both) => {},
            Some(scope) => when = When::of(scope, word),
            None => {
               surface(word)?;
            },
         }
      }
      Some(Self {
         select,
         when,
         inner,
      })
   }

   /// Whether `prop` is part of the look a web rule brings. Its layout is
   /// made for the web's boxes, and would break the ones here. An inner box
   /// that is see-through shows the outer one, which is the same element here.
   pub(super) const fn takes(self, prop: &Prop) -> bool {
      match prop {
         Prop::Background(color) => !(self.inner && color.a == 0),
         Prop::BorderColor(_) | Prop::Edge(Edges::BorderWidth | Edges::Radius, ..) => true,
         _ => false,
      }
   }

   /// Whether `name` is a property of the look, and so worth a word when its
   /// value can't be read.
   pub(super) fn styles(name: &str) -> bool {
      let name = name.to_ascii_lowercase();
      name.starts_with("background") || name.starts_with("border")
   }

   /// The box inside that hides the background, and has to let it through.
   pub(super) fn cover(self) -> Option<&'static str> {
      (self.select == MESSAGE_BOX).then_some(MESSAGE_BOX_FILL)
   }
}

/// The compound selectors of `select`, without its combinators. `+` and `~`
/// stay, as parts nothing reads.
fn parts(select: &str) -> Vec<&str> {
   let mut parts = Vec::new();
   let mut start = 0;
   let cuts = bare(select).filter(|&(_, byte)| byte.is_ascii_whitespace() || byte == b'>');
   for (at, _) in cuts.chain([(select.len(), b' ')]) {
      let part = &select[start..at];
      start = at + 1;
      if !part.is_empty() {
         parts.push(part);
      }
   }
   parts
}

/// The surface all the classes of `compound` name.
fn surface(compound: &str) -> Option<Named> {
   let mut rest = compound;
   let mut found: Option<Named> = None;
   while !rest.is_empty() {
      let (class, after) = class(rest)?;
      let (word, _) = class.split_once('_')?;
      let named = *SURFACES.iter().find(|named| named.word == word)?;
      if found.is_some_and(|known| known != named) {
         return None;
      }
      found = Some(named);
      rest = after;
   }
   found
}

/// The class a compound starts with, `.name`, `[class^="name"]` or
/// `[class*="name"]`, and what follows it.
fn class(text: &str) -> Option<(&str, &str)> {
   if let Some(name) = text.strip_prefix('.') {
      let end = name
         .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
         .unwrap_or(name.len());
      return Some(name.split_at(end));
   }
   let inside = text.strip_prefix("[class")?;
   let inside = inside.strip_prefix("^=").or_else(|| inside.strip_prefix("*="))?;
   let (value, after) = inside.split_once(']')?;
   let value = ['"', '\'']
      .into_iter()
      .find_map(|quote| value.strip_prefix(quote)?.strip_suffix(quote))
      .unwrap_or(value);
   Some((value, after))
}

#[cfg(test)]
mod tests {
   use super::*;

   fn select(text: &str) -> Option<&'static str> {
      Surface::read(text).map(|surface| surface.select)
   }

   #[test]
   fn a_class_of_one_surface_is_read_however_it_is_written() {
      for text in [
         ".sidebar_5e434",
         ".sidebar__5e434",
         "[class^=\"sidebar_\"]",
         "[class*='sidebar_']",
         "[class*=sidebar_]",
         ".sidebar_5e434[class*=\"sidebar_\"]",
         ".visual-refresh .sidebar_5e434",
         "#app-mount > .sidebar_5e434",
      ] {
         assert_eq!(select(text), Some("#sidebar-nav"), "{text}");
      }
      assert_eq!(select(".sidebar_5e434 .panels_5e434"), Some("#user-panels"));
      assert_eq!(select(".sidebar_a>.sidebarList_b"), Some("#sidebar-nav > #channels"));
   }

   #[test]
   fn what_may_be_another_element_is_not_read() {
      for text in [
         "",
         ".container_5e434",
         ".sidebar",
         "[class*=\"sidebar\"]",
         "[class$=\"sidebar_\"]",
         "[class*=\"sidebar_\"",
         ".sidebar_5e434.hidden_5e434",
         ".sidebar_a.panels_b",
         ".sidebar_a .link_b",
         ".modal_a .sidebar_b",
         ".sidebar_a + .chat_b",
         ".sidebar_a::before",
         ".sidebar_a:not(.b)",
         "div.sidebar_a",
         "#sidebar-nav",
      ] {
         assert_eq!(select(text), None, "{text}");
      }
   }

   #[test]
   fn a_theme_class_in_front_decides_the_mode() {
      let when = |text| Surface::read(text).map(|surface| surface.when);
      assert_eq!(when(".theme-light .chat_a"), Some(When::Light));
      assert_eq!(when(".theme-dark .sidebar_b .panels_a"), Some(When::Dark));
      assert_eq!(when(".theme-darker .chat_a"), Some(When::Darker));
      assert_eq!(when(".theme-midnight .chat_a"), Some(When::Midnight));
      assert_eq!(when(".chat_a"), Some(When::Always));
   }
}
