//! The class names of Discord's web client, read as the elements they stand
//! for, so that a theme written for the web also gives the panels its colors.
//!
//! A web class is a word and a hash that changes with Discord's builds
//! (`sidebar_5e434`), so themes also write `[class*="sidebar_"]`. Only words
//! that name one surface of the window are read: `container_` or `title_`
//! name hundreds of elements.

use std::borrow::Cow;

use crate::{
   css::{
      Scope,
      classify_compound,
   },
   elements::{
      parts::{
         CURRENT,
         ELEMENTS,
         HOVERED,
         Part,
         SETTINGS,
         SETTINGS_FILL,
         SETTINGS_ROW,
         Side,
         WHOLE,
         around,
         kind_of_button,
         pill_tab,
         of_the_web,
      },
      props::{
         Edges,
         Len,
         Prop,
         Shadow,
      },
   },
   read::{
      bare,
      list,
      split_once,
   },
};

/// The message box, where its border is drawn, and the box in it that Discord
/// fills again.
const MESSAGE_BOX: &str = "#composer-area > div:not([id]):not(:nth-child(3))";
const MESSAGE_BOX_FRAME: &str = "#composer-area ColorLayer::box";
const MESSAGE_BOX_FILL: &str =
   "#composer-area > div:not([id]):not(:nth-child(3)) > div:nth-child(2)";

/// The line and the corner around the channel list, which Discord draws on a
/// box of its own around `#sidebar-nav`.
const SIDEBAR: &str = "#sidebar-nav > #channels";
const SIDEBAR_FRAME: &str = "#sidebar-frame::box";

/// The bar above the chat, whose classes only name it together.
const HEADER: Named = outer("title", CHAT_HEADER);
const CHAT_HEADER: &str = "#channel-header";
/// What is painted over the pixels right below it.
const BELOW_HEADER: &str = "#chat-pane, #member-list-aside";
const HEADER_WORDS: [&str; 3] = ["title", "themed", "container"];
const MEMBER_LIST: &str = "#member-list-aside";
/// The line beside the member list, which is its border on the web.
const MEMBER_LINE: &str = "#app-body > div > div > div:not([id]):nth-child(1)";

/// A class word and the element it stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Named {
   pub(super) word:   &'static str,
   pub(super) select: &'static str,
   /// Whether the web draws it inside another word of the same element.
   inner:             bool,
   /// What it is under the pointer and while chosen, where those are elements
   /// of their own here. It is then an icon, whose background is its color.
   states:            Option<[&'static str; 2]>,
}

const fn outer(word: &'static str, select: &'static str) -> Named {
   Named {
      word,
      select,
      inner: false,
      states: None,
   }
}

const fn inner(word: &'static str, select: &'static str) -> Named {
   Named {
      word,
      select,
      inner: true,
      states: None,
   }
}

const fn icon(word: &'static str, select: &'static str, states: [&'static str; 2]) -> Named {
   Named {
      word,
      select,
      inner: false,
      states: Some(states),
   }
}

pub(super) const SURFACES: [Named; 15] = [
   outer("sidebar", "#sidebar-nav"),
   outer("sidebarList", SIDEBAR),
   outer("privateChannels", "#dm-list-box"),
   outer("guilds", "#rail-nav > #rail"),
   outer("chat", "#chat-pane"),
   inner("chatContent", "#chat-pane"),
   outer("channelTextArea", MESSAGE_BOX),
   outer("membersWrap", MEMBER_LIST),
   inner("members", MEMBER_LIST),
   outer("member", "#member"),
   outer("newMessagesBar", "#new-messages-bar-controls::box"),
   outer("nowPlayingColumn", "#friends-active-now"),
   outer("peopleColumn", "#friends-tab-panel"),
   outer("numberBadge", "#server-button-badge"),
   icon("circleIconButton", "#server-button-tile*::icon", [
      "#server-button-tile-hover::icon",
      "#server-button-tile-selected::icon",
   ]),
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
   /// `:hover`, or nothing.
   pub(super) hover:  &'static str,
   inner:             bool,
   icon:              bool,
   /// What it is, if it is no surface but a part drawn on one.
   pub(super) part:   Option<&'static Part>,
}

impl Surface {
   /// Reads `text` if its last part is a web class of [`SURFACES`] and the
   /// parts in front hold it: other surfaces, or what holds the whole window
   /// (`.visual-refresh`, `#app-mount`). A surface is one element, so the
   /// parts in front only say in which mode the rule applies. The last part
   /// may end in `:hover`.
   pub(super) fn read(text: &str) -> Option<Self> {
      Self::named(text).or_else(|| Self::part(text))
   }

   /// Reads `text` if it ends in one of the [`Part`]s, or what is drawn before
   /// or after one.
   fn part(text: &str) -> Option<Self> {
      // A profile in its own colors has a fill of them over all of this here.
      let text = text.replace(":not(.custom-user-profile-theme)", "");
      let mut compounds = parts(&text);
      let (last, side) = side_of(compounds.pop()?);
      let mut when = When::Always;
      let mut front = Vec::new();
      let last = last.strip_suffix(HOVERED).map_or(last, |last| {
         front.push(HOVERED);
         last
      });
      for compound in compounds {
         match classify_compound(compound, 0) {
            Some(Scope::Both) => {},
            Some(scope) => when = When::of(scope, compound),
            None => {
               let mut rest = compound;
               if let Some(hovered) = rest.strip_suffix(HOVERED) {
                  rest = hovered;
                  front.push(HOVERED);
               }
               while !rest.is_empty() {
                  let (word, _, after) = known(rest)?;
                  if !around(word) && !SURFACES.iter().any(|named| named.word == word) {
                     return None;
                  }
                  front.push(word);
                  rest = after;
               }
            },
         }
      }
      let (word, hash) = match last {
         "svg" => (last, ""),
         "::-webkit-scrollbar-thumb" => ("scrollbar-thumb", ""),
         _ if let Some((word, states)) = pill(last, &front) => {
            front.extend(states);
            (word, "")
         },
         _ => {
            let (mut word, hash, mut rest) = known(last)?;
            if word == "item" && (front.contains(&"sectionList") || hash.starts_with(SETTINGS_ROW)) {
               word = "settingsItem";
               match rest {
                  r#"[aria-current="page"]"# => {
                     front.push(CURRENT);
                     rest = "";
                  },
                  r#":not([aria-current="page"])"# => rest = "",
                  _ if class(rest).is_some_and(|(name, after)| {
                     after.is_empty() && name.starts_with("active_")
                  }) =>
                  {
                     front.push(CURRENT);
                     rest = "";
                  },
                  _ => {},
               }
            }
            if !rest.is_empty() && !excludes_another(rest) {
               let (state, rest) = class(rest)?;
               match state.split_once('_').map_or(state, |(word, _)| word) {
                  _ if !rest.is_empty() => return None,
                  "selected" => front.push("selected"),
                  "colorDanger" if word == "menuitem" => word = "colorDanger",
                  "reactionMe" if word == "reaction" => word = "reactionMe",
                  "interactiveSelected" if word == "interactive" => word = "interactiveSelected",
                  kind if word == "button" && kind_of_button(kind) => word = kind,
                  "navScroller" if word == "modal" => {
                     front.push("modal");
                     word = "navScroller";
                  },
                  "mention" if word == "wrapper" => word = "mention",
                  "inline" if word == "code" => front.push("inline"),
                  _ => return None,
               }
            }
            // What a member holds is lit with it here.
            if matches!(word, "layout" | "childContainer")
               && front.contains(&HOVERED)
               && front.iter().any(|word| word.starts_with("member"))
            {
               word = "member";
            }
            (word, hash)
         },
      };
      let part = Part::find(word, hash, side, &front)?;
      Some(Self {
         select: part.select,
         when,
         hover: "",
         inner: false,
         icon: false,
         part: Some(part),
      })
   }

   fn named(text: &str) -> Option<Self> {
      let mut words = parts(text);
      let last = words.pop()?;
      let (named, hover) = match (state(last), last.strip_suffix(":hover")) {
         (Some(named), _) => (named, ""),
         (None, Some(last)) => {
            (
               surface(last).filter(|named| named.states.is_none())?,
               ":hover",
            )
         },
         (None, None) => (surface(last)?, ""),
      };
      let Named {
         select,
         inner,
         states,
         ..
      } = named;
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
         hover,
         inner,
         icon: states.is_some(),
         part: None,
      })
   }

   /// What of the look a web rule brings `prop` is here. Its layout is made
   /// for the web's boxes, and would break the ones here. An inner box that is
   /// see-through shows the outer one, which is the same element here.
   pub(super) fn takes(self, prop: Prop) -> Option<Prop> {
      if let Some(part) = self.part {
         return part.takes(prop);
      }
      let prop = of_the_web(prop);
      match prop {
         Prop::Background(color) if self.icon => Some(Prop::TextColor(color)),
         _ if self.icon => None,
         Prop::Background(color) if self.inner && color.a == 0 => None,
         Prop::Background(_) if self.select == SIDEBAR_FRAME => None,
         Prop::BorderColor(_) => Some(prop),
         _ if self.select == MESSAGE_BOX_FRAME => None,
         Prop::Background(_) | Prop::Edge(Edges::BorderWidth | Edges::Radius, ..) => Some(prop),
         _ => None,
      }
   }

   /// Whether `name` is a property of the look, and so worth a word when its
   /// value can't be read.
   pub(super) fn styles(self, name: &str, value: &str) -> bool {
      if let Some(part) = self.part {
         return part.styles(name) && !Part::keeps(name, value);
      }
      let name = name.to_ascii_lowercase();
      name.starts_with("background") || name.starts_with("border")
   }

   /// The element of its own its border is drawn on, or what is written in it.
   pub(super) fn frame(self) -> Option<Self> {
      if let Some(part) = self
         .part
         .and_then(|part| part.text().or_else(|| part.shadowed()))
      {
         return Some(Self {
            select: part.select,
            part: Some(part),
            ..self
         });
      }
      let select = match self.select {
         SIDEBAR => SIDEBAR_FRAME,
         MESSAGE_BOX => MESSAGE_BOX_FRAME,
         _ => return None,
      };
      self.hover.is_empty().then_some(Self { select, ..self })
   }

   /// The rules, each with what it holds, for what `prop` says of the lines
   /// around this surface that are not on the element itself here: a shadow
   /// that is a line along one side, the border of the member list, and what a
   /// heading keeps free of its lines.
   pub(super) fn lines(self, prop: &Prop) -> Vec<(String, String)> {
      if let Some(part) = self.part {
         return part.beside(prop);
      }
      if !self.hover.is_empty()
         || !matches!(self.select, MEMBER_LIST | CHAT_HEADER)
      {
         return Vec::new();
      }
      match prop {
         Prop::Shadow(shadows) => {
            shadows
               .iter()
               .flat_map(|shadow| line(self.select, shadow))
               .collect()
         },
         Prop::Edge(Edges::BorderWidth, 3, Len::Px(wide) | Len::Dpx(wide))
            if self.select == MEMBER_LIST && *wide <= 0.0 =>
         {
            vec![(MEMBER_LINE.to_owned(), "background: transparent".to_owned())]
         },
         _ => Vec::new(),
      }
   }

   /// The rule for what else a background takes to be seen: a box inside that
   /// hides it, or one that isn't painted while it has none.
   pub(super) fn cover(self) -> Option<(&'static str, &'static str)> {
      if self.is_settings() {
         return Some((SETTINGS_FILL, "background: rgba(0, 0, 0, 0.01)"));
      }
      (self.select == MESSAGE_BOX).then_some((MESSAGE_BOX_FILL, "background: transparent"))
   }

   /// Whether this is the window of the settings.
   pub(super) fn is_settings(self) -> bool {
      self.part == Some(&SETTINGS)
   }
}

/// A shadow without blur, moved along one side only, as the line it is seen as.
#[expect(clippy::float_cmp, reason = "a length is written as zero or it is not")]
fn line(select: &str, shadow: &Shadow) -> Vec<(String, String)> {
   if [shadow.blur, shadow.spread] != [0.0; 2] {
      return Vec::new();
   }
   let (moved, [start, end], across, extent) = match (shadow.x, shadow.y) {
      (0.0, y) if y != 0.0 => (y, ["top", "bottom"], "left: 0; right: 0", "height"),
      (x, 0.0) if x != 0.0 => (x, ["left", "right"], "top: 0; bottom: 0", "width"),
      _ => return Vec::new(),
   };
   // Inside, it is seen where the shadow moved from, and outside where to.
   let (side, layer) = if (moved > 0.0) == shadow.inset {
      (start, "before")
   } else {
      (end, "after")
   };
   let wide = moved.abs();
   let below = select == CHAT_HEADER && side == "bottom" && !shadow.inset;
   // Its border lies between it and the line.
   let border = if below { 1.0 } else { 0.0 };
   let out = if shadow.inset { 0.0 } else { -wide - border };
   let color = shadow.color.to_hex();
   let mut rules = vec![(
      format!("{select}::{layer}"),
      format!(
         "content: \"\"; position: absolute; {across}; {side}: {out}dpx; {extent}: {wide}dpx; \
          background: {color}"
      ),
   )];
   if below {
      rules.push((BELOW_HEADER.to_owned(), format!("margin-top: {wide}dpx")));
   }
   rules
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

/// `text` with what tells the settings from other dialogs, that they hold the
/// list of pages, as a class of the window itself.
pub(super) fn settings(text: &str) -> Cow<'_, str> {
   const HOLDS: &str = ":has(";
   let found = text.split_once(HOLDS).and_then(|(front, rest)| {
      let (held, after) = split_once(rest, b')')?;
      let held = [":is(", ":where("]
         .into_iter()
         .find_map(|word| held.strip_prefix(word)?.strip_suffix(')'))
         .unwrap_or(held);
      list(held)
         .all(|held| {
            class(held).is_some_and(|(name, rest)| {
               rest.is_empty() && name.trim_start().starts_with("navScroller_")
            })
         })
         .then(|| format!("{front}.navScroller_{after}"))
   });
   found.map_or(Cow::Borrowed(text), Cow::Owned)
}

/// The selectors `text` stands for, each `:is(…)` and `:where(…)` in it once
/// with every one of its items: none if there is no such thing to read, or too
/// much of it.
pub(super) fn spread(text: &str) -> Vec<String> {
   const MOST: usize = 64;
   let mut done = Vec::new();
   let mut left = vec![text.to_owned()];
   while let Some(text) = left.pop() {
      let start = [":is(", ":where("]
         .into_iter()
         .filter_map(|word| text.find(word).map(|at| (at, at + word.len())))
         .min();
      let Some((at, open)) = start else {
         done.push(text);
         continue;
      };
      let front = &text[..at];
      let Some((items, after)) = split_once(&text[open..], b')') else {
         return Vec::new();
      };
      // In another parenthesis it may mean the opposite.
      if front.matches('(').count() != front.matches(')').count() {
         return Vec::new();
      }
      let alone = front.is_empty() || front.ends_with([' ', '>', '\n', '\t']);
      let items = list(items).filter(|item| alone || !item.contains([' ', '>']));
      left.extend(items.map(|item| [front, item, after].concat()));
      if done.len() + left.len() > MOST {
         return Vec::new();
      }
   }
   done.reverse();
   done
}

/// The word and the hash of what a compound starts with, a class or a role,
/// and what follows it.
fn known(compound: &str) -> Option<(&str, &str, &str)> {
   const ROLES: [(&str, &str); 4] = [
      ("[role=\"menu\"]", "menu"),
      ("[role=\"dialog\"]", "dialog"),
      ("[role=\"menuitem\"]", "menuitem"),
      ("[role^=\"menuitem\"]", "menuitem"),
   ];
   let role = |&(role, word): &(&str, &'static str)| Some((word, "", compound.strip_prefix(role)?));
   if let Some(found) = ROLES.iter().find_map(role) {
      return Some(found);
   }
   let end = compound.find(['.', '[', ':']).unwrap_or(compound.len());
   if let Some(element) = ELEMENTS
      .iter()
      .find(|&&element| element == &compound[..end])
   {
      return Some((element, "", &compound[end..]));
   }
   let (name, rest) = class(compound)?;
   if WHOLE.contains(&name) {
      return Some((name, "", rest));
   }
   let (word, hash) = name.split_once('_')?;
   Some((word, hash, rest))
}

/// Whether `text` is the open tab of a row of them with a line under it.
pub(super) fn is_open_tab(text: &str) -> bool {
   let [row, tab] = parts(text)[..] else {
      return false;
   };
   let tab = words_of(tab).unwrap_or_default();
   words_of(row).is_some_and(|row| row == ["top"]) && tab.contains(&"item") && tab.contains(&"selected")
}

/// `compound` without the pseudo-element it ends in, and which that is.
fn side_of(compound: &str) -> (&str, Side) {
   const SIDES: [(&str, Side); 4] = [
      ("::before", Side::Before),
      (":before", Side::Before),
      ("::after", Side::After),
      (":after", Side::After),
   ];
   SIDES
      .iter()
      .find_map(|&(end, side)| Some((compound.strip_suffix(end)?, side)))
      .unwrap_or((compound, Side::Itself))
}

/// The pill tab `compound` names, and its states. A theme repeats a class to
/// outdo Discord's own rules, and leaves out the tabs that are disabled.
fn pill(compound: &str, front: &[&str]) -> Option<(&'static str, Vec<&'static str>)> {
   const STATES: [(&str, &str); 3] = [
      ("[aria-selected=true]", "selected"),
      ("[aria-selected=\"true\"]", "selected"),
      (HOVERED, HOVERED),
   ];
   let mut rest = compound;
   let mut words = Vec::new();
   let mut states = Vec::new();
   while !rest.is_empty() {
      let said = STATES
         .iter()
         .find_map(|&(text, state)| Some((state, rest.strip_prefix(text)?)));
      if let Some((now, after)) = said {
         states.push(now);
         rest = after;
      } else if let Some(after) = rest.strip_prefix(":not(.disabled_") {
         rest = split_once(after, b')')?.1;
      } else {
         let (name, after) = class(rest)?;
         match name.split_once('_')?.0 {
            "selected" => states.push("selected"),
            word => words.push(word),
         }
         rest = after;
      }
   }
   Some((pill_tab(&words, front)?, states))
}

/// Whether `rest` of a compound only leaves out another element a theme knows
/// by a word its own holds: `:not([class*="tooltipPointer"])`.
fn excludes_another(rest: &str) -> bool {
   rest
      .strip_prefix(":not(")
      .and_then(|rest| rest.strip_suffix(')'))
      .and_then(known)
      .is_some_and(|(word, _, rest)| rest.is_empty() && around(word))
}

/// The words of a compound of classes alone.
fn words_of(compound: &str) -> Option<Vec<&str>> {
   let mut rest = compound;
   let mut words = Vec::new();
   while !rest.is_empty() {
      let (class, after) = class(rest)?;
      words.push(class.split_once('_')?.0);
      rest = after;
   }
   Some(words)
}

/// The surface all the classes of `compound` name.
fn surface(compound: &str) -> Option<Named> {
   if let Some(words) = words_of(compound)
      && ["title", "themed"].iter().all(|word| words.contains(word))
      && words.iter().all(|word| HEADER_WORDS.contains(word))
   {
      return Some(HEADER);
   }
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

/// The icon `compound` names under the pointer (`.name:hover`, which may leave
/// out what is disabled) or while chosen (`.name.selected_a`).
fn state(compound: &str) -> Option<Named> {
   let (_, rest) = class(compound)?;
   let named = surface(&compound[..compound.len() - rest.len()])?;
   let [hovered, selected] = named.states?;
   let select = if let Some(rest) = rest.strip_prefix(":hover") {
      let enabled = rest
         .strip_prefix(":not(.disabled_")
         .and_then(|rest| rest.strip_suffix(')'));
      if !rest.is_empty() && enabled.is_none_or(|hash| hash.contains([':', '.', ','])) {
         return None;
      }
      hovered
   } else {
      let (name, rest) = class(rest)?;
      if name.split_once('_')?.0 != "selected" || !rest.is_empty() {
         return None;
      }
      selected
   };
   Some(Named { select, ..named })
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
   fn an_open_tab_under_the_pointer_is_no_hovered_one() {
      let open = ".topPill_6zZYhF .item_6zZYhF.selected_6zZYhF:hover:not(.disabled_6zZYhF)";
      assert_eq!(select(open), None);
      assert_eq!(select(".side_6zZYhF .item_6zZYhF.selected_6zZYhF"), None);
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
      assert_eq!(
         select(".sidebar_5e434 .panels_5e434"),
         Some("#user-panels-host::before")
      );
      assert_eq!(select(".sidebar_a>.sidebarList_b"), Some("#sidebar-nav > #channels"));
   }

   #[test]
   fn a_server_glows_while_open_or_under_the_pointer() {
      let hovered = "[class*=\"listItem_\"]:hover [class*=\"blobContainer_\"]";
      let open = "[class*=\"listItem_\"] [class*=\"blobContainer_\"][class*=\"selected_\"]";
      assert_eq!(select(hovered), Some("#guild-tile-hover::box"));
      assert_eq!(select(open), Some("#guild-tile-selected::box"));
      for text in [
         ".listItem_a .blobContainer_b",
         ".blobContainer_a.hidden_b",
         ".listItem_a:hover .item__o8_Xq",
         ".containerDefault_a:hover .modeSelected_b .link_c",
      ] {
         assert_eq!(select(text), None, "{text}");
      }
   }

   #[test]
   fn a_row_and_a_button_are_read_in_each_state() {
      for (text, want) in [
         (".interactive_zln_tS", "#dm-list-box #list-row-*::box"),
         (".interactive_zln_tS::before", "#dm-list-box #list-row-*::box"),
         (".interactive_zln_tS:hover", "#dm-list-box #list-row-hover::box"),
         (
            ".interactive_a.interactiveSelected_a::before",
            "#dm-list-box #list-row-selected::box",
         ),
         (
            "[class*=\"interactiveSelected_\"]",
            "#dm-list-box #list-row-selected::box",
         ),
         (
            ".wrapper_TNyK-N:hover .link_TNyK-N",
            "#channel-list-box #list-row-hover::box",
         ),
         (
            ".wrapper_TNyK-N.modeSelected_TNyK-N .link_TNyK-N::before",
            "#channel-list-box #list-row-selected::box",
         ),
         (
            ".topPill_6zZYhF .themed_6zZYhF.item_6zZYhF.selected_6zZYhF",
            "#pill-tab-selected::box",
         ),
         (
            ".topPill_6zZYhF .themed_6zZYhF.item_6zZYhF:hover:not(.disabled_6zZYhF)",
            "#pill-tab-hover::box",
         ),
         (".topPill_6zZYhF .item_6zZYhF", "#pill-tab-*::box"),
         (
            ".tabBar_zrUwGA .addFriend_zrUwGA.addFriend_zrUwGA",
            "#pill-tab-add*::box",
         ),
         (
            ".tabBar_zrUwGA .addFriend_zrUwGA:hover",
            "#pill-tab-add-hover::box",
         ),
         (
            ".tabBar_zrUwGA .addFriend_zrUwGA[aria-selected=true]",
            "#pill-tab-add-open::box",
         ),
         (".outer_ERB-Vv", "#friends-active-now-list #active > ::box"),
         (
            ".secondary_F7qvhY",
            "Button #button-secondary*::box, #dm-header #button-secondary*::box, #sunbird-action-* > ::box",
         ),
         (
            ".button_F7qvhY.secondary_F7qvhY:hover",
            "Button #button-secondary-hover::box, #dm-header #button-secondary-hover::box",
         ),
         (
            ".critical-primary_F7qvhY",
            "Button #button-critical-primary*::box",
         ),
         (
            "[class*=\"privateChannelsHeaderContainer_\"] [class*=\"headerText_\"]",
            "#dm-header Text::text",
         ),
      ] {
         assert_eq!(select(text), Some(want), "{text}");
      }
      for text in [
         ".interactive_a",
         ".interactive_a:hover",
         ".interactive_zln_tS.interactiveSelected_zln_tS:hover",
         ".interactive_zln_tS.interactiveSelected_zln_tS .name_yOdhm",
         ".secondary_a",
         ".headerText_a",
         ".privateChannelsHeaderContainer_a:hover",
      ] {
         assert_eq!(select(text), None, "{text}");
      }
   }

   #[test]
   fn an_icon_is_an_element_of_its_own_in_each_state() {
      for (text, state) in [
         (".circleIconButton_a", "*"),
         (".circleIconButton_a:hover", "-hover"),
         (".circleIconButton_a:hover:not(.disabled_a)", "-hover"),
         (".circleIconButton_a.selected_a", "-selected"),
      ] {
         let found = Surface::read(text).expect(text);
         assert_eq!(
            found.select,
            format!("#server-button-tile{state}::icon"),
            "{text}"
         );
         assert_eq!(found.hover, "", "{text}");
      }
      for text in [
         ".circleIconButton_a:hover::before",
         ".circleIconButton_a:hover:not(.b)",
         ".circleIconButton_a.selected_a.b",
         ".circleIconButton_a.open_a",
         ".sidebar_a.selected_a",
      ] {
         assert_eq!(select(text), None, "{text}");
      }
      assert_eq!(
         Surface::read(".sidebar_a:hover").map(|surface| surface.hover),
         Some(":hover")
      );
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
   fn what_lies_over_the_window_is_read_by_role_and_class() {
      for (text, want) in [
         (
            "[role=\"menu\"]",
            "#overlay-trap-* > #el > #el > ::box, #overlay-trap-* > #el > #mh* > ::box",
         ),
         (
            "[role=\"dialog\"]:not([class*=\"positionContainer_\"])",
            "#mana-modal-content > #el > ::box",
         ),
         (
            "[class*=\"positionContainer_\"] > [class*=\"contentWrapper_\"]",
            "#emoji-picker > ::box",
         ),
         (
            "[class*=\"tooltip_\"]:not([class*=\"tooltipPointer\"])",
            "#mana-tooltip-of* > ::box",
         ),
         ("[class*=\"tooltipPointer\"]", "#mana-tooltip-of*::icon"),
         (
            "[role=\"menu\"] [role^=\"menuitem\"]:hover",
            "#menu-item::box, #menu-item-danger::box",
         ),
         (
            "[role^=\"menuitem\"][class*=\"colorDanger_\"]:hover",
            "#menu-item-danger::box",
         ),
         (
            "::-webkit-scrollbar-thumb",
            "#rail-scrollbar::box, #chat-scrollbar::box, #menu-scrollbar::box",
         ),
         (
            ".vc-channeltabs-tab",
            "#channel-tab, #channel-tab-hover, #channel-tab-selected",
         ),
         (".vc-channeltabs-tab:hover", "#channel-tab-hover"),
         (".vc-channeltabs-tab-selected", "#channel-tab-selected"),
      ] {
         assert_eq!(select(text), Some(want), "{text}");
      }
      for text in [
         "[role=\"menu\"] [role^=\"menuitem\"]",
         "[class*=\"contentWrapper_\"]",
         "[role=\"menu\"]:hover",
         "[role^=\"menuitem\"][class*=\"focused_\"]",
         ".tooltip_a:not(.selected_b)",
      ] {
         assert_eq!(select(text), None, "{text}");
      }
   }

   #[test]
   fn a_list_inside_a_selector_is_spread_out() {
      assert_eq!(spread(".a :is(.b, .c .d):where(:hover, .e)"), [
         ".a .b:hover",
         ".a .b.e",
         ".a .c .d:hover",
         ".a .c .d.e",
      ]);
      assert_eq!(spread(".a:is(.b .c, .d)"), [".a.d"]);
      assert_eq!(spread(".a:not(:is(.b, .c))").len(), 0);
      assert_eq!(spread(".a:is(.b").len(), 0);
      assert_eq!(spread(&":is(.a, .b)".repeat(9)).len(), 0);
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
