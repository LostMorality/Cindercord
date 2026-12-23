//! What the web draws inside its panels, read as what stands in its place
//! here: headings, their lines, the title, the chosen channel.
//!
//! These class words name many elements of the web client (`name_`, `item_`),
//! so a part is known by its hash as well, or by a word around it.

use crate::elements::props::{
   Edges,
   Len,
   Prop,
   Shadow,
};

/// What of an element a selector names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Side {
   Itself,
   Before,
   After,
}

/// A part of the web client and the element it stands for.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Part {
   pub(super) word:   &'static str,
   /// What its hash starts with, if the word alone could be another part.
   hash:              Option<&'static str>,
   side:              Side,
   /// A word that one of the parts in front has to hold.
   within:            Option<&'static str>,
   pub(super) select: &'static str,
   /// The layout the web client has for it, which the theme's rules build on.
   pub(super) base:   &'static [(&'static str, &'static str)],
   /// The font sizes in pixels one `em` comes to: for `font-size`, and for
   /// all else while the rule sets none.
   em:                [u8; 2],
}

const LEADING: Part = Part {
   word:   "leading",
   hash:   Some("3zSH5d"),
   side:   Side::Before,
   within: None,
   select: "#title-bar::before",
   base:   &[(
      "#title-bar::before",
      "position: absolute; left: 78dpx; top: 3dpx; height: 32dpx; display: flex; font-size: 20dpx",
   )],
   em:     [20, 16],
};

/// The heading of a category, told by its height from the channels it is
/// among.
const CATEGORY: Part = Part {
   word:   "name",
   hash:   Some("yOdhm"),
   side:   Side::Itself,
   within: None,
   select: "#channel-list-box #el > #el:height(24dpx)",
   base:   &[],
   em:     [14, 14],
};

const MEMBERS: Part = Part {
   word:   "membersGroup",
   hash:   None,
   side:   Side::Itself,
   within: None,
   select: "#member-list #el > #mh*",
   base:   &[],
   em:     [14, 14],
};

const CHOSEN: Part = Part {
   word:   "link",
   hash:   None,
   side:   Side::Itself,
   within: Some("modeSelected"),
   select: "#channel-list-box #el:height(32dpx)::box",
   base:   &[],
   em:     [16, 16],
};

/// The picture in the tiles of Home and Favorites, which here is the tile and
/// its logo in one.
const TILE: Part = Part {
   word:   "svg",
   hash:   None,
   side:   Side::Itself,
   within: Some("childWrapper"),
   select: "#home-face::after, #favorites-face::after",
   base:   &[
      (
         "#home-face::after, #favorites-face::after",
         "content: \"\"; position: absolute; top: 0; left: 0; width: 40dpx; height: 40dpx; \
          border-radius: 12dpx",
      ),
      (
         "#home-face BlobMask::image, #favorites-face BlobMask::image",
         "display: none",
      ),
   ],
   em:     [16, 16],
};

/// The strip behind the user's panel, which runs under the server list too and
/// here has no box of its own.
const PANELS: Part = Part {
   word:   "panels",
   hash:   None,
   side:   Side::Itself,
   within: None,
   select: "#user-panels-host::before",
   base:   &[
      (
         "#user-panels-host::before",
         "content: \"\"; position: absolute; left: -7dpx; right: -9dpx; top: -8dpx; bottom: \
          -7dpx; border-width: 1dpx 0 0 0; border-color: rgba(0, 0, 0, 0)",
      ),
      ("#user-panels-host", "left: 7dpx; bottom: 7dpx"),
      ("#user-panels > #el::box", "border-color: rgba(0, 0, 0, 0)"),
      // The server list ends where the strip begins.
      ("#rail-nav", "padding-bottom: 22dpx"),
   ],
   em:     [16, 16],
};

const SERVERS: Part = Part {
   word:   "wrapper",
   hash:   Some("5dqHTG"),
   side:   Side::Itself,
   within: None,
   select: "#rail-nav",
   base:   &[],
   em:     [16, 16],
};

const ARROWS: Part = Part {
   side: Side::Itself,
   select: "#nav-back",
   base: &[],
   ..LEADING
};

/// The picture of a server, which glows. It has no name here and is no box, so
/// its marker tells whether the server is open or under the pointer.
const SERVER: Part = Part {
   word:   "blobContainer",
   hash:   None,
   side:   Side::Itself,
   within: Some("selected"),
   select: "#guild-tile-selected::box",
   base:   &[],
   em:     [16, 16],
};

/// The inside of the message box, a box of its own on the web that its outer
/// one goes a pixel around.
const WRITING: Part = Part {
   word:   "scrollableContainer",
   hash:   None,
   side:   Side::Itself,
   within: Some("channelTextArea"),
   select: "#composer-scroller::before",
   base:   &[(
      "#composer-scroller::before",
      "content: \"\"; position: absolute; top: 0; left: 0; right: 0; bottom: 0; border-radius: \
       7dpx; border-width: 1dpx; border-color: rgba(0, 0, 0, 0)",
   )],
   em:     [16, 16],
};

const PILL: Part = Part {
   word:   "item",
   hash:   Some("_o8"),
   side:   Side::Itself,
   within: None,
   select: "NativeHalfPill::box",
   base:   &[],
   em:     [20, 20],
};

/// A box over the window: of these only the light and the shade around it are
/// read, as Discord's own colors reach the inside.
const POPUP: Part = Part {
   word:   "menu",
   hash:   None,
   side:   Side::Itself,
   within: None,
   // The list has a name of its own, by its height, where it may scroll.
   select: "#overlay-trap-* > #el > #el > ::box, #overlay-trap-* > #el > #mh* > ::box",
   base:   &[],
   em:     [16, 16],
};

const PROFILE: Part = Part {
   word: "userPopoutOuter",
   select: r"#profile-loading > #\{\}-\{\} > ::box",
   ..POPUP
};

const TOOLTIP: Part = Part {
   word: "tooltip",
   select: "#mana-tooltip-of* > ::box",
   ..POPUP
};

/// What is written in it, which has a color of its own here.
const TOOLTIP_TEXT: Part = Part {
   select: "#mana-tooltip-of*::text",
   ..TOOLTIP
};

/// Its arrow, an icon here and on the web a box with nothing but one border.
const POINTER: Part = Part {
   word: "tooltipPointer",
   select: "#mana-tooltip-of*::icon",
   ..POPUP
};

/// A row of a menu under the pointer, which is a name only the paint gives.
const MENU_ITEM: Part = Part {
   word: "menuitem",
   within: Some(HOVERED),
   select: "#menu-item::box, #menu-item-danger::box",
   ..POPUP
};

/// What is written in it, and its icons.
const MENU_ITEM_TEXT: Part = Part {
   select: "#menu-item::text, #menu-item::icon, #menu-item-danger::text, #menu-item-danger::icon",
   ..MENU_ITEM
};

/// One that deletes or bans.
const DANGER: Part = Part {
   word: "colorDanger",
   select: "#menu-item-danger::box",
   ..MENU_ITEM
};

const DANGER_TEXT: Part = Part {
   select: "#menu-item-danger::text, #menu-item-danger::icon",
   ..DANGER
};

/// The parts whose text is a target of its own here, each with it.
static WRITTEN: [(Part, Part); 3] = [
   (TOOLTIP, TOOLTIP_TEXT),
   (MENU_ITEM, MENU_ITEM_TEXT),
   (DANGER, DANGER_TEXT),
];

const SCROLLBAR: Part = Part {
   word: "scrollbar-thumb",
   select: "#rail-scrollbar::box, #chat-scrollbar::box, #menu-scrollbar::box",
   ..POPUP
};

/// A tab of Equicord's `ChannelTabs`, which our tab bar stands for.
const TAB: Part = Part {
   word: "vc-channeltabs-tab",
   select: "#channel-tab, #channel-tab-hover, #channel-tab-selected",
   ..POPUP
};

/// The quads the tabs paint, which is where their shadows are drawn: what the
/// tabs' own selectors name, and those.
static TAB_BOXES: [(&str, Part); 3] = [
   (TAB.select, Part {
      select: "#channel-tab::box, #channel-tab-hover::box, #channel-tab-selected::box",
      ..POPUP
   }),
   ("#channel-tab-hover", Part {
      select: "#channel-tab-hover::box",
      ..POPUP
   }),
   ("#channel-tab-selected", Part {
      select: "#channel-tab-selected::box",
      ..POPUP
   }),
];

/// The fill under a message that mentions you.
const MENTIONED: Part = Part {
   word: "mentioned",
   select: "#message-mentioned::box, #message-mentioned-hover::box",
   ..POPUP
};

/// The box of a mention: the web's class for all of them.
const MENTIONS: Part = Part {
   word: "wrapper",
   hash: Some("NDaLCQ"),
   select: "#message-mention::box, #message-mention-channel::box",
   ..POPUP
};

/// Code in a message, in a line of it or in a box of its own.
const CODE: Part = Part {
   word: "code",
   select: "#message-code-inline::box, #message-code-block::box",
   ..POPUP
};

/// The elements that are read by their name.
pub(super) const ELEMENTS: [&str; 3] = ["code", "pre", "blockquote"];

/// The classes that are read without a hash, as `[class*="…"]` finds them.
pub(super) const WHOLE: [&str; 8] = [
   "mention",
   "inline",
   "tooltipPointer",
   "userPopoutOuter",
   "userProfileOuter",
   "user-profile-popout",
   TAB.word,
   "vc-channeltabs-tab-selected",
];

/// What stands in front of a part that is under the pointer.
pub(super) const HOVERED: &str = ":hover";

/// The row of the page that is open.
pub(super) const CURRENT: &str = "current";

/// The window of the settings, told from the other dialogs by the list of
/// pages it holds. Every layer in it but the outer two is without a name.
pub(super) const SETTINGS: Part = Part {
   word: "navScroller",
   within: Some("modal"),
   select: r"#layer-trap-user-settings #\{\}-scrim #\{\} > ::box",
   ..POPUP
};

/// What is painted only where it has a fill of its own, which the web's
/// see-through themes leave it without.
pub(super) const SETTINGS_FILL: &str = r"#layer-trap-user-settings #\{\}-scrim #\{\}";
const SETTINGS_HEADER: &str = r"#layer-trap-user-settings #\{\} > #el > #el > #el > ::box";

/// The variables that a theme sets anew in the settings, and what they fill.
pub(super) const SETTINGS_VARS: [(&str, &str); 2] = [
   ("--background-base-lower", "#user-settings-sidebar-landmark"),
   (
      "--background-base-low",
      r"#user-settings-content, #layer-trap-user-settings #\{\} > #el > #el > #el > ::box",
   ),
];

static PARTS: [Part; 56] = [
   SETTINGS,
   Part {
      word: "settingsItem",
      within: Some(CURRENT),
      select: "ActiveFill::box",
      ..POPUP
   },
   Part {
      word: "settingsItem",
      within: Some(HOVERED),
      select: "#us-* > ::box",
      ..POPUP
   },
   Part {
      word: "sectionLabel",
      within: Some("modal"),
      select: "#user-settings-sidebar-scroller > Text::text",
      ..POPUP
   },
   Part {
      word: "contentHeader",
      within: Some("modal"),
      select: SETTINGS_HEADER,
      ..POPUP
   },
   Part {
      word: "nav",
      within: Some("modal"),
      select: "#user-settings-sidebar-landmark > ::box",
      ..POPUP
   },
   Part {
      within: Some(HOVERED),
      select: "#message-mentioned-hover::box",
      ..MENTIONED
   },
   MENTIONED,
   Part {
      side: Side::Before,
      select: "#message-mentioned-bar::box",
      ..MENTIONED
   },
   Part {
      word: "message",
      within: Some(HOVERED),
      select: "#message-hover::box, #message-mentioned-hover::box",
      ..MENTIONED
   },
   MENTIONS,
   Part {
      word: "mention",
      hash: None,
      select: "#message-mention::box",
      ..MENTIONS
   },
   Part {
      within: Some("pre"),
      select: "#message-code-block::box",
      ..CODE
   },
   Part {
      within: Some("inline"),
      select: "#message-code-inline::box",
      ..CODE
   },
   CODE,
   Part {
      word: "blockquoteDivider",
      select: "#message-quote::box",
      ..MENTIONED
   },
   Part {
      word: "reaction",
      select: "#message-reaction::box, #message-reaction-me::box",
      ..MENTIONED
   },
   Part {
      word: "reactionMe",
      select: "#message-reaction-me::box",
      ..MENTIONED
   },
   SERVER,
   Part {
      within: Some(HOVERED),
      select: "#guild-tile-hover::box",
      ..SERVER
   },
   PANELS,
   SERVERS,
   ARROWS,
   TILE,
   LEADING,
   Part {
      side: Side::After,
      select: "#title-bar::after",
      base: &[(
         "#title-bar::after",
         "join: before; font-size: 20dpx; padding-top: 2dpx",
      )],
      ..LEADING
   },
   CATEGORY,
   Part {
      hash: None,
      within: Some("mainContent"),
      ..CATEGORY
   },
   Part {
      side: Side::Before,
      select: "#channel-list-box #el > #el:height(24dpx)::before",
      base: &[
         (
            "#channel-list-box #el > #el:height(24dpx)::before",
            "join: text",
         ),
         (
            "#channel-list-box #el > #el:height(24dpx) > #el > node",
            "width: 100%",
         ),
      ],
      ..CATEGORY
   },
   Part {
      side: Side::After,
      select: "#channel-list-box #el > #el:height(24dpx)::after",
      base: &[(
         "#channel-list-box #el > #el:height(24dpx)::after",
         "join: text",
      )],
      ..CATEGORY
   },
   Part {
      word: "addButtonIcon",
      select: "#channel-list-box #el > #el:height(24dpx) > #el > #el svg",
      ..CATEGORY
   },
   Part {
      word: "icon",
      select: "#channel-list-box #el > #el:height(24dpx) > #el > svg",
      ..CATEGORY
   },
   MEMBERS,
   Part {
      side: Side::Before,
      select: "#member-list #el > #mh*::before",
      base: &[("#member-list #el > #mh*", "align-items: center")],
      ..MEMBERS
   },
   Part {
      side: Side::After,
      select: "#member-list #el > #mh*::after",
      ..MEMBERS
   },
   CHOSEN,
   Part {
      side: Side::Before,
      ..CHOSEN
   },
   PILL,
   WRITING,
   POPUP,
   Part {
      word: "dialog",
      select: "#mana-modal-content > #el > ::box",
      ..POPUP
   },
   Part {
      word: "contentWrapper",
      within: Some("positionContainer"),
      select: "#emoji-picker > ::box",
      ..POPUP
   },
   Part {
      word: "autocomplete",
      select: "#discovery-list > ::box, #autocomplete::box",
      ..POPUP
   },
   PROFILE,
   Part {
      word: "userProfileOuter",
      ..PROFILE
   },
   Part {
      word: "user-profile-popout",
      ..PROFILE
   },
   Part {
      word: "tooltip",
      select: "#mana-tooltip-of* > ::box",
      ..POPUP
   },
   POINTER,
   MENU_ITEM,
   DANGER,
   SCROLLBAR,
   Part {
      word: "member",
      within: Some(HOVERED),
      select: "#member:hover",
      ..POPUP
   },
   TAB,
   Part {
      within: Some(HOVERED),
      select: "#channel-tab-hover",
      ..TAB
   },
   Part {
      word: "vc-channeltabs-tab-selected",
      select: "#channel-tab-selected",
      ..TAB
   },
   Part {
      word:   "guildSeparator",
      hash:   None,
      side:   Side::Itself,
      within: None,
      select: "#rail-separator::box",
      base:   &[],
      em:     [16, 16],
   },
];

/// The words that may stand around a part, and leave it what it is. Any other
/// is a state it may be in, which nothing here tells.
const AROUND: [&str; 19] = [
   "modal",
   "navScroller",
   "sectionList",
   "messageListItem",
   "markup",
   "reactions",
   "blockquoteContainer",
   "pre",
   "blockquote",
   "childWrapper",
   "wrapper",
   "wrapperCommon",
   "mainContent",
   "containerDefault",
   "listItem",
   "modeSelected",
   "content",
   "container",
   "positionContainer",
];

/// What a part that lies over the window takes of a rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Over {
   /// The shadows around it.
   Around,
   /// Those and its fill.
   Box,
   Text,
   Pointer,
   Fill,
   /// All a box in a message has.
   Message,
   /// Its fill, the color of its border, and its shadows.
   Window,
   /// The line along one side, a shadow on the web and a border here.
   Line,
}

pub(super) fn around(word: &str) -> bool {
   AROUND.contains(&word) || PARTS.iter().any(|part| part.word == word)
}

impl Part {
   /// The part a class of `word` and `hash` names, among elements of the
   /// words in `front`.
   pub(super) fn find(word: &str, hash: &str, side: Side, front: &[&str]) -> Option<&'static Self> {
      PARTS.iter().find(|part| {
         part.word == word
            && part.side == side
            && part.hash.is_none_or(|start| hash.starts_with(start))
            && part.within.is_none_or(|word| front.contains(&word))
            && (!front.contains(&CURRENT) || part.within == Some(CURRENT))
            // Only a part that is of a state is read from one.
            && (!front.contains(&HOVERED) || part.within == Some(HOVERED))
            && (!front.contains(&"selected") || part.within == Some("selected"))
      })
   }

   /// What of a box over the window this is, if it is one.
   fn over(&self) -> Option<Over> {
      Some(match self.word {
         _ if self.select.starts_with("#message-") => Over::Message,
         _ if WRITTEN.iter().any(|(_, text)| text == self) => Over::Text,
         "tooltip" => Over::Box,
         "navScroller" | "settingsItem" => Over::Window,
         "sectionLabel" => Over::Text,
         "contentHeader" | "nav" => Over::Line,
         "tooltipPointer" => Over::Pointer,
         "menuitem" | "member" | "colorDanger" | "scrollbar-thumb" => Over::Fill,
         "menu"
         | "dialog"
         | "contentWrapper"
         | "autocomplete"
         | "userPopoutOuter"
         | "userProfileOuter"
         | "user-profile-popout" => Over::Around,
         _ => return None,
      })
   }

   /// The part that has the color of what is written in this one.
   pub(super) fn text(&self) -> Option<&'static Self> {
      WRITTEN
         .iter()
         .find(|(part, _)| part == self)
         .map(|(_, text)| text)
   }

   /// The part that has the shadows of this one, where a container can't.
   pub(super) fn shadowed(&self) -> Option<&'static Self> {
      TAB_BOXES
         .iter()
         .find(|(select, _)| *select == self.select)
         .map(|(_, part)| part)
   }

   /// What `name` is called here: the one border an arrow shows is its color.
   pub(super) fn called<'a>(&self, name: &'a str) -> &'a str {
      if *self == POINTER && name.eq_ignore_ascii_case("border-top-color") {
         return "border-color";
      }
      name
   }

   /// Whether `name` is a property this takes from the web.
   pub(super) fn styles(&self, name: &str) -> bool {
      let name = name.to_ascii_lowercase();
      if self.word == TILE.word {
         return matches!(&*name, "background" | "background-image");
      }
      if let Some(over) = self.over() {
         return match over {
            Over::Around => name == "box-shadow",
            Over::Box => name.starts_with("background") || name == "box-shadow",
            Over::Text => name == "color",
            Over::Pointer => matches!(&*name, "border-color" | "border-top-color"),
            Over::Fill => name.starts_with("background"),
            Over::Line => {
               name == "box-shadow" || (name.starts_with("border") && name.ends_with("color"))
            },
            Over::Message | Over::Window => {
               name.starts_with("background") || name.starts_with("border") || name == "box-shadow"
            },
         };
      }
      if self.word == SERVER.word {
         return matches!(&*name, "filter" | "box-shadow");
      }
      if *self == PANELS {
         return name.starts_with("background")
            || name.starts_with("border")
            || name == "box-shadow";
      }
      if *self == SERVERS {
         return matches!(&*name, "padding" | "padding-top");
      }
      if *self == ARROWS {
         return matches!(&*name, "margin" | "margin-left");
      }
      if *self == WRITING {
         return name.starts_with("background") || name == "box-shadow";
      }
      if self.shadowed().is_some() && name == "box-shadow" {
         return false;
      }
      let look = name.starts_with("background")
         || name.starts_with("border")
         || matches!(
            &*name,
            "color"
               | "opacity"
               | "display"
               | "filter"
               | "font-weight"
               | "letter-spacing"
               | "text-transform"
               | "box-shadow"
               | "text-shadow"
         );
      let drawn = name.starts_with("margin")
         || matches!(
            &*name,
            "content"
               | "width"
               | "height"
               | "flex-grow"
               | "font-family"
               | "font-size"
               | "line-height"
         );
      look
         || match self.side {
            Side::Itself => self.word == "guildSeparator" && matches!(&*name, "width" | "height"),
            Side::Before | Side::After => drawn,
         }
   }

   /// Whether `value` leaves `name` as it already is here.
   pub(super) fn keeps(name: &str, value: &str) -> bool {
      let value = value.trim();
      let value = value.strip_suffix("!important").unwrap_or(value).trim_end();
      match name.to_ascii_lowercase().as_str() {
         "display" => value != "none",
         "content" => matches!(value, "none" | "normal"),
         _ => false,
      }
   }

   /// The pixels an `em` comes to in what holds this, for its `font-size`.
   pub(super) fn parent_em(&self) -> f32 {
      f32::from(self.em[0])
   }

   /// The pixels an `em` comes to in this while a rule sets no `font-size`.
   pub(super) fn own_em(&self) -> f32 {
      f32::from(self.em[1])
   }
}

/// `value` with each length in `em` written in pixels, of which one is `em`.
pub(super) fn without_em(value: &str, em: f32) -> String {
   let word = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+' | '%' | '_');
   let mut out = String::with_capacity(value.len());
   let mut rest = value;
   while !rest.is_empty() {
      let end = rest.find(|c| !word(c)).unwrap_or(rest.len());
      let (token, after) = rest.split_at(end);
      match token
         .strip_suffix("em")
         .and_then(|number| number.parse::<f32>().ok())
      {
         Some(number) if number.is_finite() => {
            out.push_str(&(number * em).to_string());
            out.push_str("px");
         },
         _ => out.push_str(token),
      }
      let end = after.find(word).unwrap_or(after.len());
      out.push_str(&after[..end]);
      rest = &after[end..];
   }
   out
}

impl Part {
   /// What `prop` of the web is on this.
   pub(super) fn takes(&self, prop: Prop) -> Option<Prop> {
      if self.word == TILE.word {
         return matches!(prop, Prop::Picture(_)).then_some(prop);
      }
      if let Some(over) = self.over() {
         return match (over, of_the_web(prop)) {
            (Over::Line, Prop::Shadow(shadows)) => {
               let line = shadows
                  .iter()
                  .find(|shadow| shadow.blur == 0.0 && shadow.spread == 0.0)?;
               Some(Prop::BorderColor(line.color))
            },
            (Over::Window, prop @ (Prop::Shadow(_) | Prop::Background(_) | Prop::Gradient(_)))
            | (Over::Window | Over::Line, prop @ Prop::BorderColor(_))
            | (Over::Around | Over::Box | Over::Message, prop @ Prop::Shadow(_))
            | (Over::Box | Over::Fill | Over::Message, prop @ Prop::Background(_))
            | (
               Over::Message,
               prop @ (Prop::BorderColor(_) | Prop::Edge(Edges::BorderWidth | Edges::Radius, ..)),
            )
            | (Over::Text, prop @ Prop::TextColor(_)) => Some(prop),
            (Over::Pointer, Prop::BorderColor(color)) => Some(Prop::TextColor(color)),
            _ => None,
         };
      }
      if self.word == SERVER.word {
         return match of_the_web(prop) {
            Prop::TextShadow(shadows) | Prop::Shadow(shadows) => Some(Prop::Shadow(shadows)),
            _ => None,
         };
      }
      if *self == SERVERS {
         return matches!(prop, Prop::Edge(Edges::Padding, 0, _)).then(|| of_the_web(prop));
      }
      if *self == ARROWS {
         // The arrows are in the middle of their box, so half of it counts.
         return match of_the_web(prop) {
            Prop::Edge(Edges::Margin, 3, Len::Dpx(px)) => {
               Some(Prop::Edge(Edges::Margin, 3, Len::Dpx(px * 2.0)))
            },
            _ => None,
         };
      }
      // The line is there without a border of the theme's own.
      if *self == PANELS
         && matches!(prop, Prop::Edge(Edges::BorderWidth, _, Len::Px(px)) if px <= 0.0)
      {
         return None;
      }
      if *self == PANELS
         && let Prop::Shadow(shadows) = &prop
      {
         // Its base has a line along the top, where the only part of a hard
         // shadow that shows is.
         let line = shadows.iter().find(|shadow| {
            !shadow.inset && shadow.y < 0.0 && shadow.blur == 0.0 && shadow.spread == 0.0
         })?;
         return Some(Prop::BorderColor(line.color));
      }
      if *self == WRITING {
         return match prop {
            // A line around the inside, which its base has as a border.
            Prop::Shadow(shadows) => {
               let line = shadows
                  .iter()
                  .find(|shadow| shadow.inset && shadow.blur == 0.0 && shadow.spread > 0.0)?;
               Some(Prop::BorderColor(line.color))
            },
            Prop::Background(_) => Some(prop),
            _ => None,
         };
      }
      if (self.word, self.side) != (CHOSEN.word, Side::Before) {
         return Some(of_the_web(prop));
      }
      // It covers the whole of its box, which is all there is of it here.
      match prop {
         Prop::Background(color) => Some(Prop::BackgroundOver(color)),
         _ => None,
      }
   }
}

/// What a length of the web is here: its pixels are the screen's, as `dpx`
/// are, while `px` here follow Discord's zoom.
pub(super) fn of_the_web(prop: Prop) -> Prop {
   let flat = |len| {
      match len {
         Len::Px(px) => Len::Dpx(px),
         len => len,
      }
   };
   let device = |mut shadows: Vec<Shadow>| {
      for shadow in &mut shadows {
         shadow.device = true;
      }
      shadows
   };
   match prop {
      Prop::Shadow(shadows) => Prop::Shadow(device(shadows)),
      Prop::TextShadow(shadows) => Prop::TextShadow(device(shadows)),
      Prop::Edge(edges, at, len) => Prop::Edge(edges, at, flat(len)),
      Prop::Size(sizes, axis, len) => Prop::Size(sizes, axis, flat(len)),
      Prop::LetterSpacing(len) => Prop::LetterSpacing(flat(len)),
      Prop::FontSize(len) => Prop::FontSize(flat(len)),
      Prop::LineHeight(len) => Prop::LineHeight(flat(len)),
      prop => prop,
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn an_em_is_written_in_pixels() {
      assert_eq!(without_em(".5em -1em 2rem 3px", 16.0), "8px -16px 2rem 3px");
      assert_eq!(
         without_em("item calc(1em + 2px)", 10.0),
         "item calc(10px + 2px)"
      );
   }

   #[test]
   fn a_part_is_known_by_its_hash_or_what_holds_it() {
      let find = |word, hash, side, front: &[&str]| {
         Part::find(word, hash, side, front).map(|part| part.select)
      };
      let row = "#channel-list-box #el > #el:height(24dpx)";
      assert_eq!(find("name", "yOdhm_", Side::Itself, &[]), Some(row));
      assert_eq!(find("name", "", Side::Itself, &["mainContent"]), Some(row));
      assert_eq!(find("name", "", Side::Itself, &["link"]), None);
      assert_eq!(
         find("name", "TNyK-N", Side::Itself, &["modeSelected"]),
         None
      );
      assert_eq!(find("link", "TNyK-N", Side::Itself, &[]), None);
      assert_eq!(find("item", "abc", Side::Itself, &[]), None);
      assert_eq!(
         find("wrapper", "5dqHTG", Side::Itself, &[]),
         Some("#rail-nav")
      );
      assert_eq!(find("wrapper", "", Side::Itself, &[]), None);
      assert_eq!(
         find("leading", "3zSH5d", Side::Itself, &[]),
         Some("#nav-back")
      );
   }
}
