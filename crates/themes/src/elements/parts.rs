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
   within: Some(MODE_SELECTED),
   select: "#channel-list-box #list-row-selected::box",
   base:   &[],
   em:     [16, 16],
};
const MODE_SELECTED: &str = "modeSelected";

/// Any channel, of which only the fill it has in some states is drawn.
const CHANNEL: Part = Part {
   hash: Some("TNyK-N"),
   within: None,
   select: "#channel-list-box #list-row-*::box",
   ..CHOSEN
};

/// A row of the list of direct messages, as Friends and the shop above them
/// are too.
const CHAT: Part = Part {
   word: "interactive",
   hash: Some("zln_tS"),
   within: None,
   select: "#dm-list-box #list-row-*::box",
   ..CHOSEN
};

/// The one that is open.
const CHOSEN_CHAT: Part = Part {
   word: "interactiveSelected",
   hash: None,
   within: None,
   select: "#dm-list-box #list-row-selected::box",
   ..CHOSEN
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

const MODAL_ART: (&str, &str) = (
   "#profile-modal::before",
   "position: absolute; top: 0dpx; left: 0dpx; width: 960dpx; height: 800dpx; max-height: 100%; \
    overflow: hidden; border-radius: 16dpx",
);
const POPOUT_ART: (&str, &str) = (
   "#profile-popout::before",
   "position: absolute; top: 0dpx; left: 0dpx; width: 100%; height: 100%; overflow: hidden; \
    border-radius: 8dpx",
);

/// The picture a theme has behind the profile that fills a window.
const PROFILE_ART: Part = Part {
   word: "user-profile-modal-v2",
   side: Side::Before,
   select: MODAL_ART.0,
   base: &[MODAL_ART],
   ..POPUP
};

/// The same behind the small card of someone.
const POPOUT: Part = Part {
   word: "user-profile-popout",
   select: POPOUT_ART.0,
   base: &[POPOUT_ART],
   ..PROFILE_ART
};

/// What of a profile is over that picture.
const PROFILE_SHADE: Part = Part {
   word: "outer",
   hash: Some("P1YEjQ"),
   side: Side::Itself,
   select: "#profile-modal::before, #profile-popout::before",
   base: &[MODAL_ART, POPOUT_ART],
   ..PROFILE_ART
};

/// The card at the left of that profile.
const PROFILE_CARD: Part = Part {
   word: "outer",
   hash: Some("rmCN9"),
   select: "#profile-modal #profile",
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
static WRITTEN: [(Part, Part); 5] = [
   (TOOLTIP, TOOLTIP_TEXT),
   (MENU_ITEM, MENU_ITEM_TEXT),
   (DANGER, DANGER_TEXT),
   (ADD_FRIEND, ADD_FRIEND_TEXT),
   (ADD_FRIEND_OPEN, ADD_FRIEND_OPEN_TEXT),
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
pub(super) const WHOLE: [&str; 11] = [
   "mention",
   "inline",
   "tooltipPointer",
   "userPopoutOuter",
   "userProfileOuter",
   "user-profile-popout",
   PROFILE_ART.word,
   "user-profile-modal",
   TAB.word,
   "vc-channeltabs-tab-selected",
   "vc-btn-primary",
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

/// The outline of any dialog, the settings too, which has a class of its own
/// on the web.
const OUTLINE: Part = Part {
   word: "root",
   hash: Some("_KoJTP"),
   select: r"#layer-trap-user-settings #\{\}-scrim #\{\} > ::box, #mana-modal-content > #el > ::box",
   ..POPUP
};

/// The heading of a category of settings, on the web a row that holds it and
/// the lines a theme draws beside it.
const SECTION: Part = Part {
   word: "sectionLabel",
   hash: Some(SECTION_HASH),
   select: "#user-settings-sidebar-scroller > Text::text",
   em: [20, 20],
   ..POPUP
};
const SECTION_HASH: &str = "cR4ic2";
const SECTION_BEFORE: &str = "#user-settings-sidebar-scroller > Text::before";
const SECTION_AFTER: &str = "#user-settings-sidebar-scroller > Text::after";

/// The line in front of it. The text is as wide as the list for that, in
/// whatever boxes around it, of which the rows are none.
const SECTION_FRONT: Part = Part {
   side: Side::Before,
   select: SECTION_BEFORE,
   base: &[
      (SECTION_BEFORE, "join: text"),
      (
         "#user-settings-sidebar-scroller > Text > div:not([id]), \
          #user-settings-sidebar-scroller > div:not([id]) > Text > div:not([id]), \
          #user-settings-sidebar-scroller > div:not([id]) > div:not([id]) > Text > div:not([id]), \
          #user-settings-sidebar-scroller > div:not([id]) > div:not([id]) > div:not([id]) > Text > div:not([id]), \
          #user-settings-sidebar-scroller > div:not([id]) > div:not([id]) > div:not([id]) > div:not([id]) > Text > div:not([id])",
         "width: 100%",
      ),
   ],
   ..SECTION
};

const SECTION_BACK: Part = Part {
   side: Side::After,
   select: SECTION_AFTER,
   base: &[(SECTION_AFTER, "join: text")],
   ..SECTION
};

/// The text in it, which has its color over what the row passes on.
const SECTION_LABEL: Part = Part {
   word: "label",
   em: [14, 14],
   ..SECTION
};

/// The heading over the direct messages, on the web a row that holds a button
/// too, and passes its color on.
const CHATS: Part = Part {
   word: "privateChannelsHeaderContainer",
   hash: None,
   select: "#dm-header Text::text",
   em: [14, 14],
   ..SECTION
};
const CHATS_BEFORE: &str = "#dm-header Text::before";
const CHATS_AFTER: &str = "#dm-header Text::after";

const CHATS_TEXT: Part = Part {
   word: "headerText",
   hash: Some("Bce46W"),
   ..CHATS
};

const CHATS_FRONT: Part = Part {
   side: Side::Before,
   select: CHATS_BEFORE,
   base: &[(CHATS_BEFORE, "join: text")],
   ..CHATS_TEXT
};

const CHATS_BACK: Part = Part {
   side: Side::After,
   select: CHATS_AFTER,
   base: &[(CHATS_AFTER, "join: text")],
   ..CHATS_TEXT
};

/// The class of a row in the list of settings pages, which others share.
pub(super) const SETTINGS_ROW: &str = "xyJHva";

/// Discord's buttons but for the ones Cindercord puts on its pages, which are
/// Equicord's.
const BUTTON: Part = Part {
   word: "button",
   hash: Some("F7qvhY"),
   select: "Button > *:not(#sunbird-*)::box, #dm-header #button-*::box, \
            #sunbird-action-* > ::box",
   ..POPUP
};

/// The kinds of them, each told by the fill Discord gives it. One that warns
/// without a fill of its own has that of the secondary ones here.
const PRIMARY: Part = Part {
   word: "primary",
   select: "Button #button-primary*::box",
   ..BUTTON
};
const SECONDARY: Part = Part {
   word: "secondary",
   select: "Button #button-secondary*::box, #dm-header #button-secondary*::box, \
            #sunbird-action-* > ::box",
   ..BUTTON
};
const CRITICAL: Part = Part {
   word: "critical-primary",
   select: "Button #button-critical-primary*::box",
   ..BUTTON
};

/// A tab that is a pill, like those over the list of friends.
const PILL_TAB: Part = Part {
   word: "pillTab",
   select: "#pill-tab-*::box",
   ..POPUP
};

/// The last of those, which Discord fills like a button.
const ADD_FRIEND: Part = Part {
   word: "addFriend",
   select: "#pill-tab-add*::box",
   ..POPUP
};

const ADD_FRIEND_TEXT: Part = Part {
   select: "#pill-tab-add*::text",
   ..ADD_FRIEND
};

const ADD_FRIEND_OPEN: Part = Part {
   within: Some("selected"),
   select: "#pill-tab-add-open::box",
   ..ADD_FRIEND
};

const ADD_FRIEND_OPEN_TEXT: Part = Part {
   select: "#pill-tab-add-open::text",
   ..ADD_FRIEND_OPEN
};

/// The part that the classes of a pill tab name, and the state they say it is
/// in: `.themed_a.item_a.selected_a`, `.addFriend_a[aria-selected=true]`.
pub(super) fn pill_tab(classes: &[&str], front: &[&str]) -> Option<&'static str> {
   const BESIDE: [&str; 4] = ["item", "themed", "brand", "addFriend"];
   if !classes.iter().all(|word| BESIDE.contains(word)) {
      return None;
   }
   if classes.contains(&ADD_FRIEND.word) {
      return Some(ADD_FRIEND.word);
   }
   (classes.contains(&"item") && front.contains(&"topPill")).then_some(PILL_TAB.word)
}

/// Whether `word` is a kind of button, as its class says beside `button_`.
pub(super) fn kind_of_button(word: &str) -> bool {
   [PRIMARY.word, SECONDARY.word, CRITICAL.word].contains(&word)
}

/// The variables that a theme sets anew in the settings, and what they fill.
pub(super) const SETTINGS_VARS: [(&str, &str); 2] = [
   ("--background-base-lower", "#user-settings-sidebar-landmark"),
   (
      "--background-base-low",
      r"#user-settings-content, #layer-trap-user-settings #\{\} > #el > #el > #el > ::box",
   ),
];

static PARTS: [Part; 99] = [
   SETTINGS,
   OUTLINE,
   Part {
      word: "container",
      hash: Some("dvN-MP"),
      ..OUTLINE
   },
   Part {
      word: "settingsItem",
      within: Some(CURRENT),
      select: "ActiveFill::box",
      ..POPUP
   },
   Part {
      word: "settingsItem",
      within: Some(HOVERED),
      select: "#us-* > ::box, #user-settings-sidebar-scroller > #sunbird-* > ::box",
      ..POPUP
   },
   SECTION,
   SECTION_FRONT,
   SECTION_BACK,
   SECTION_LABEL,
   Part {
      hash: None,
      within: Some("modal"),
      ..SECTION
   },
   Part {
      hash: None,
      within: Some("modal"),
      ..SECTION_FRONT
   },
   Part {
      hash: None,
      within: Some("modal"),
      ..SECTION_BACK
   },
   CHATS,
   CHATS_TEXT,
   CHATS_FRONT,
   CHATS_BACK,
   Part {
      hash: None,
      within: Some(CHATS.word),
      ..CHATS_TEXT
   },
   Part {
      hash: None,
      within: Some(CHATS.word),
      ..CHATS_FRONT
   },
   Part {
      hash: None,
      within: Some(CHATS.word),
      ..CHATS_BACK
   },
   BUTTON,
   PRIMARY,
   SECONDARY,
   CRITICAL,
   Part {
      within: Some(HOVERED),
      select: "Button #button-primary-hover::box",
      ..PRIMARY
   },
   Part {
      within: Some(HOVERED),
      select: "Button #button-secondary-hover::box, #dm-header #button-secondary-hover::box",
      ..SECONDARY
   },
   Part {
      within: Some(HOVERED),
      select: "Button #button-critical-primary-hover::box",
      ..CRITICAL
   },
   PILL_TAB,
   Part {
      within: Some("selected"),
      select: "#pill-tab-selected::box",
      ..PILL_TAB
   },
   Part {
      within: Some(HOVERED),
      select: "#pill-tab-hover::box",
      ..PILL_TAB
   },
   ADD_FRIEND,
   ADD_FRIEND_OPEN,
   Part {
      within: Some(HOVERED),
      select: "#pill-tab-add-hover::box",
      ..ADD_FRIEND
   },
   // The cards of what friends are doing, whose line is a box of its own.
   Part {
      word: "outer",
      hash: Some("ERB"),
      select: "#friends-active-now-list #active > ::box",
      ..POPUP
   },
   Part {
      word: "vc-btn-primary",
      hash: None,
      select: "#sunbird-*-primary::box",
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
   CHANNEL,
   Part {
      side: Side::Before,
      ..CHANNEL
   },
   Part {
      within: Some(HOVERED),
      select: "#channel-list-box #list-row-hover::box",
      ..CHANNEL
   },
   CHAT,
   Part {
      side: Side::Before,
      ..CHAT
   },
   Part {
      within: Some(HOVERED),
      select: "#dm-list-box #list-row-hover::box",
      ..CHAT
   },
   CHOSEN_CHAT,
   Part {
      side: Side::Before,
      ..CHOSEN_CHAT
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
   PROFILE_ART,
   Part {
      word: "user-profile-modal",
      ..PROFILE_ART
   },
   POPOUT,
   PROFILE_SHADE,
   PROFILE_CARD,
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
const AROUND: [&str; 21] = [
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
   MODE_SELECTED,
   "content",
   "container",
   "positionContainer",
   "topPill",
   "tabBar",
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
   /// Those and its corners.
   Row,
   /// The color of what is written in it, and how its letters are set.
   Heading,
   /// Its corners alone, as the color of a button is one of the theme's.
   Corners,
   /// The line along one side, a shadow on the web and a border here.
   Line,
   /// The line all around it.
   Outline,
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
            && (!front.contains(&MODE_SELECTED) || part.within == Some(MODE_SELECTED))
            && !front.contains(&CHOSEN_CHAT.word)
      })
   }

   /// What of a box over the window this is, if it is one.
   fn over(&self) -> Option<Over> {
      Some(match self.word {
         _ if self.select.starts_with("#message-") => Over::Message,
         _ if WRITTEN.iter().any(|(_, text)| text == self) => Over::Text,
         "tooltip" => Over::Box,
         _ if *self == PROFILE_CARD => Over::Fill,
         "navScroller" => Over::Window,
         "root" | "container" | "outer" => Over::Outline,
         "sectionLabel" | "label" | "privateChannelsHeaderContainer" | "headerText"
            if self.side == Side::Itself =>
         {
            Over::Heading
         },
         "interactive" | "link" | "pillTab" if self.within.is_none() => Over::Corners,
         "interactive" | "interactiveSelected" if self.side == Side::Itself => Over::Row,
         "link" if self.within == Some(HOVERED) => Over::Row,
         "settingsItem" | "primary" | "secondary" | "critical-primary" | "pillTab" | "addFriend" => {
            Over::Row
         },
         "button" | "vc-btn-primary" => Over::Corners,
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

   /// Whether what it says is only passed on to the text in it, which may have
   /// a class of its own that says otherwise.
   pub(super) fn passes_on(&self) -> bool {
      [SECTION.word, CHATS.word].contains(&self.word) && self.side == Side::Itself
   }

   /// The rules for what `prop` is to the lines beside this: what it leaves
   /// free of them, and the color they inherit from it on the web.
   pub(super) fn beside(&self, prop: &Prop) -> Vec<(String, String)> {
      let [before, after] = match self.word {
         _ if self.side != Side::Itself => return Vec::new(),
         "sectionLabel" | "label" => [SECTION_BEFORE, SECTION_AFTER],
         "privateChannelsHeaderContainer" | "headerText" => [CHATS_BEFORE, CHATS_AFTER],
         _ => return Vec::new(),
      };
      // The lines are around the label, not in it.
      let label = self.word == SECTION_LABEL.word;
      match prop {
         Prop::Edge(Edges::Margin, 1, Len::Px(px) | Len::Dpx(px)) if label => {
            vec![(after.to_owned(), format!("margin-left: {px}dpx"))]
         },
         Prop::Edge(Edges::Margin, 3, Len::Px(px) | Len::Dpx(px)) if label => {
            vec![(before.to_owned(), format!("margin-right: {px}dpx"))]
         },
         Prop::TextColor(color) if !label => {
            let color = format!("color: {}", color.to_hex());
            vec![(before.to_owned(), color.clone()), (after.to_owned(), color)]
         },
         _ => Vec::new(),
      }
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
      if *self == PROFILE_SHADE {
         return matches!(&*name, "background" | "background-color");
      }
      if self.of_a_profile() {
         return matches!(
            &*name,
            "content" | "background" | "background-image" | "background-position" | "filter"
         );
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
            Over::Heading => {
               matches!(
                  &*name,
                  "color" | "letter-spacing" | "text-transform" | "font-weight"
               )
            },
            Over::Corners => name.starts_with("border") && name.ends_with("radius"),
            Over::Outline => name.starts_with("border") && !name.ends_with("radius"),
            Over::Message | Over::Window | Over::Row => {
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
   /// Whether this is the picture behind a profile, or what lies over it.
   fn of_a_profile(&self) -> bool {
      *self == PROFILE_SHADE || self.base == PROFILE_ART.base || self.base == POPOUT.base
   }

   /// What `prop` is on the picture behind a profile: the web's `::before` is
   /// the picture, and the profile's own fill lies over it.
   fn behind_a_profile(&self, prop: Prop) -> Option<Prop> {
      match (self.side, prop) {
         (Side::Itself, Prop::Background(color)) => Some(Prop::BackgroundOver(color)),
         (
            Side::Before,
            prop @ (Prop::Content(_)
            | Prop::Picture(_)
            | Prop::PictureFilter(_)
            | Prop::PicturePosition(_)),
         ) => Some(prop),
         _ => None,
      }
   }

   /// What `prop` of the web is on this.
   pub(super) fn takes(&self, prop: Prop) -> Option<Prop> {
      if self.word == TILE.word {
         return matches!(prop, Prop::Picture(_)).then_some(prop);
      }
      if self.of_a_profile() {
         return self.behind_a_profile(prop);
      }
      if let Some(over) = self.over() {
         return match (over, of_the_web(prop)) {
            (Over::Line, Prop::Shadow(shadows)) => {
               let line = shadows
                  .iter()
                  .find(|shadow| shadow.blur == 0.0 && shadow.spread == 0.0)?;
               Some(Prop::BorderColor(line.color))
            },
            (
               Over::Window | Over::Row,
               prop @ (Prop::Shadow(_) | Prop::Background(_) | Prop::Gradient(_)),
            )
            | (Over::Window | Over::Row | Over::Line, prop @ Prop::BorderColor(_))
            | (Over::Row | Over::Corners, prop @ Prop::Edge(Edges::Radius, ..))
            | (
               Over::Outline,
               prop @ (Prop::BorderColor(_) | Prop::Edge(Edges::BorderWidth, ..)),
            )
            | (
               Over::Heading,
               prop @ (Prop::TextColor(_)
               | Prop::LetterSpacing(_)
               | Prop::Uppercase(_)
               | Prop::FontWeight(_)),
            )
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
      if self.side != Side::Before || ![CHOSEN.word, CHOSEN_CHAT.word].contains(&self.word) {
         return Some(of_the_web(prop));
      }
      // It covers the whole of its box, which is all there is of it here.
      match prop {
         Prop::Background(color) => Some(Prop::BackgroundOver(color)),
         Prop::Gradient(_) | Prop::Edge(Edges::Radius, ..) => Some(of_the_web(prop)),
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
      assert_eq!(find("link", "d8bfb3", Side::Itself, &[]), None);
      let channel = |state: &str| format!("#channel-list-box #list-row-{state}::box");
      for (front, state) in [
         (&["modeSelected"][..], "selected"),
         (&[HOVERED], "hover"),
         (&[], "*"),
      ] {
         let found = find("link", "TNyK-N", Side::Itself, front);
         assert_eq!(found, Some(&*channel(state)));
      }
      assert_eq!(
         find("link", "TNyK-N", Side::Itself, &[HOVERED, "modeSelected"]),
         None
      );
      assert_eq!(find("headerText", "abc", Side::Itself, &[]), None);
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
