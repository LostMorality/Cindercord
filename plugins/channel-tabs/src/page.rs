//! The settings page, with the original's labels, and what it is set to.

use crate::{
   sunbird::plugin::{
      log::{
         Level,
         write,
      },
      settings::{
         self,
         Choice,
         Field,
         FieldKind,
         Keys,
         Kind,
         Multiselect,
         Select,
         Shortcut,
         Slider,
         SwitchSpec,
         Value as Setting,
      },
      storage,
      ui::MenuTarget,
   },
   tabs::Rules,
};

pub const STARTUP: &str = "onStartup";
pub const SET_PRESET: &str = "setPreset";
pub const STATUS: &str = "showStatusIndicators";
pub const BOOKMARK_BAR: &str = "showBookmarkBar";
pub const BOOKMARK_DOT: &str = "bookmarkNotificationDot";
pub const FALLBACK: &str = "persistUnreadCountFallback";
pub const WIDER: &str = "widerTabsAndBookmarks";
pub const WIDTH: &str = "tabWidthScale";
const HEIGHT: &str = "tabHeightScale";
const EXISTING: &str = "switchToExistingTab";
const CREATE: &str = "createNewTabIfNotExists";
const RAPID: &str = "enableRapidNavigation";
const RAPID_WITHIN: &str = "rapidNavigationThreshold";
pub const POSITION: &str = "tabBarPosition";
pub const NUMBER_KEYS: &str = "enableNumberKeySwitching";
const NUMBER_COUNT: &str = "numberKeySwitchCount";
const CLOSE_KEY: &str = "enableCloseTabShortcut";
const NEW_KEY: &str = "enableNewTabShortcut";
const CYCLE_KEY: &str = "enableTabCycleShortcut";
pub const KEY_CLOSE: &str = "closeTabKeybind";
pub const KEY_NEW: &str = "newTabKeybind";
pub const KEY_NEXT: &str = "cycleTabForwardKeybind";
pub const KEY_BACK: &str = "cycleTabBackwardKeybind";
pub const NUMBERS: &str = "showTabNumbers";
const NUMBER_SIDE: &str = "tabNumberPosition";
pub const EXPAND_SELECTED: &str = "compactAutoExpandSelected";
pub const EXPAND_HOVER: &str = "compactAutoExpandOnHover";
pub const SWITCH: &str = "openInNewTabAutoSwitch";
pub const INDEPENDENT: &str = "bookmarksIndependentFromTabs";
pub const HANDLE: &str = "showResizeHandle";
const COMPACT: &str = "openNewTabsInCompactMode";
pub const FOLLOW: &str = "newTabButtonBehavior";
const ONE: &str = "oneTabPerServer";
const MOST: &str = "maxOpenTabs";
const ANIMATIONS: &str = "animations";

/// The settings whose switch is on until turned off.
const ON: [&str; 14] = [
   STATUS,
   BOOKMARK_BAR,
   BOOKMARK_DOT,
   FALLBACK,
   NUMBER_KEYS,
   CLOSE_KEY,
   NEW_KEY,
   CYCLE_KEY,
   EXPAND_SELECTED,
   EXPAND_HOVER,
   SWITCH,
   INDEPENDENT,
   HANDLE,
   FOLLOW,
];

/// The animations: the original's value and label, and what the bar calls it
/// when it differs.
const MOVES: [(&str, &str, &str); 15] = [
   ("hover", "Tab Hover Effects (lift + scale)", "hover"),
   ("selection", "Selected Tab Lift Animation", "selected-lift"),
   (
      "drag-drop",
      "Tab Drag & Drop (ghost + reorder)",
      "drag-drop",
   ),
   (
      "enter-exit",
      "Tab Enter/Exit Slides (creation + closing)",
      "enter-exit",
   ),
   (
      "icon-pop",
      "Icon Pop on Selection (icon scale-up)",
      "icon-pop",
   ),
   ("close-rotation", "Close Button Rotation", "close-rotation"),
   ("plus-pulse", "Plus Button Pulse", "plus-pulse"),
   ("mention-glow", "Mention Badge Glow", "mention-glow"),
   ("compact-expand", "Compact Mode Expansion", "compact"),
   (
      "selected-border",
      "Selected Tab Accent Border",
      "selected-border",
   ),
   (
      "selected-background",
      "Selected Tab Background Color",
      "selected-background",
   ),
   ("tab-shadows", "Tab Shadow Effects", "tab-shadows"),
   (
      "tab-positioning",
      "Tab Repositioning (smooth position changes)",
      "tab-positioning",
   ),
   ("resize-handle", "Resize Handle Fade", "resize-handle"),
   ("quests-active", "Active Quests Gradient", "quests-active"),
];

fn choices(options: &[(&str, &str)]) -> Vec<Choice> {
   options
      .iter()
      .map(|&(value, label)| {
         Choice {
            value: value.to_owned(),
            label: label.to_owned(),
         }
      })
      .collect()
}

/// A setting's name on the page, which the original makes from its key.
fn titled(key: &str) -> String {
   let mut title = String::new();
   for (at, letter) in key.chars().enumerate() {
      if at == 0 {
         title.extend(letter.to_uppercase());
      } else {
         if letter.is_uppercase() {
            title.push(' ');
         }
         title.push(letter);
      }
   }
   title
}

fn entry(key: &str, description: &str, kind: FieldKind) -> Field {
   Field {
      key: key.to_owned(),
      title: titled(key),
      description: (!description.is_empty()).then(|| description.to_owned()),
      kind,
   }
}

fn notice(key: &str, title: &str, description: &str) -> Field {
   Field {
      title: title.to_owned(),
      ..entry(key, description, FieldKind::Notice(false))
   }
}

fn switch(key: &str, description: &str) -> Field {
   entry(
      key,
      description,
      FieldKind::Basic(Kind::Switch(SwitchSpec {
         default: ON.contains(&key),
         holds:   None,
      })),
   )
}

fn select(key: &str, description: &str, options: &[(&str, &str)]) -> Field {
   entry(
      key,
      description,
      FieldKind::Basic(Kind::Select(Select {
         options: choices(options),
         default: options.first().map_or("", |(value, _)| value).to_owned(),
      })),
   )
}

/// A slider with `marks` over it, from the first to the last of them.
fn slider(key: &str, description: &str, default: f64, marks: &[u8]) -> [Field; 2] {
   let end = |mark: Option<&u8>| mark.map_or(default, |&mark| f64::from(mark));
   let numbers = marks.iter().map(u8::to_string).collect::<Vec<_>>();
   [
      notice(&format!("marks:{key}"), "", &numbers.join(",")),
      entry(
         key,
         description,
         FieldKind::Slider(Slider {
            default,
            min: end(marks.first()),
            max: end(marks.last()),
            step: 1.0,
         }),
      ),
   ]
}

/// The page, in the original's order. `startup` names the tabs of the set that
/// opens on startup.
pub fn define(startup: &str) {
   let mut page = general(startup);
   page.extend(keyboard());
   page.extend(behaviour());
   settings::define_page(&page);
}

fn general(startup: &str) -> Vec<Field> {
   let mut page = vec![
      select(STARTUP, "On startup", &[
         ("nothing", "Do nothing (open on the friends tab)"),
         ("remember", "Remember tabs from last session"),
         ("preset", "Open on a specific set of tabs"),
      ]),
      notice("heading:startup", "Startup tabs", startup),
      notice("row:startup", "", ""),
      Field {
         title: "Set to currently open tabs".to_owned(),
         ..entry(
            SET_PRESET,
            "primary medium",
            FieldKind::Basic(Kind::Button(None)),
         )
      },
      switch(STATUS, "Show status indicators for DM's"),
      switch(BOOKMARK_BAR, ""),
      switch(BOOKMARK_DOT, "Show notification dot for bookmarks"),
      switch(
         FALLBACK,
         "Persist unread badge fallbacks across reloads for tabs and bookmarks",
      ),
      switch(
         WIDER,
         "Extend the length of tabs and bookmarks for larger monitors",
      ),
      entry(
         HEIGHT,
         "Tab height scale (percentage).",
         FieldKind::Basic(Kind::Number(100.0)),
      ),
      switch(
         EXISTING,
         "Switch to tab if it already exists for the channel you're navigating to",
      ),
      switch(
         CREATE,
         "Create a new tab if one doesn't exist for the channel you're navigating to",
      ),
      switch(
         RAPID,
         "Enable rapid navigation behavior - quickly navigating between channels will replace the \
          current tab instead of creating new ones",
      ),
   ];
   page.extend(slider(
      RAPID_WITHIN,
      "Time window (in seconds) for rapid navigation. Within this time, new channels replace the \
       current tab instead of creating new ones.",
      3.0,
      &[1, 2, 3, 5, 10, 20, 30, 40, 50, 60],
   ));
   page.push(select(POSITION, "Where to show the tab bar.", &[
      ("top", "Top"),
      ("bottom", "Bottom"),
   ]));
   page
}

fn keyboard() -> Vec<Field> {
   let mut page = vec![switch(
      NUMBER_KEYS,
      "Enable number keys (1-9) to switch tabs",
   )];
   page.extend(slider(
      NUMBER_COUNT,
      "Number of tabs accessible via number keys (1-9)",
      3.0,
      &[1, 2, 3, 4, 5, 6, 7, 8, 9],
   ));
   page.extend([
      switch(CLOSE_KEY, "Enable close tab keyboard shortcut"),
      switch(NEW_KEY, "Enable new tab keyboard shortcut"),
      switch(CYCLE_KEY, "Enable tab cycling keyboard shortcut"),
      switch(
         NUMBERS,
         "Show numbered badges on tabs to indicate keyboard shortcuts",
      ),
      select(
         NUMBER_SIDE,
         "Where to display the numbered badge on tabs",
         &[
            ("left", "Left side (before icon)"),
            ("right", "Right side (after content)"),
         ],
      ),
   ]);
   page
}

fn behaviour() -> Vec<Field> {
   let mut page = vec![
      Field {
         title: "Animation Controls".to_owned(),
         ..entry(
            ANIMATIONS,
            "Enable or disable specific animations for channel tabs. Each option can be toggled \
             independently.",
            FieldKind::Multiselect(Multiselect {
               options: choices(&MOVES.map(|(value, label, _)| (value, label))),
               default: MOVES
                  .iter()
                  .map(|(value, ..)| (*value).to_owned())
                  .collect(),
            }),
         )
      },
      switch(
         EXPAND_SELECTED,
         "Automatically expand compact tabs when selected to show the full channel name",
      ),
      switch(
         EXPAND_HOVER,
         "Automatically expand compact tabs on hover to show the full channel name",
      ),
      switch(
         SWITCH,
         "Automatically switch to new tabs opened from 'Open in New Tab' context menu",
      ),
      switch(
         INDEPENDENT,
         "Bookmarks navigate independently without affecting the active tabs bar",
      ),
      switch(
         HANDLE,
         "Show resize handle when hovering over tabs to adjust tab width",
      ),
      switch(
         COMPACT,
         "Open all newly created tabs in compact mode by default",
      ),
      switch(
         FOLLOW,
         "New tab (+) button follows tabs instead of staying pinned to the right",
      ),
      switch(
         ONE,
         "Limit to one tab per server, so opening a new channel in that server will use the \
          existing tab.",
      ),
   ];
   page.extend(slider(
      MOST,
      "Maximum number of open tabs (0 = unlimited)",
      0.0,
      &[
         0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20,
      ],
   ));
   page
}

/// Sets the shortcuts that are turned on.
pub fn shortcuts() {
   let all = [
      (
         CLOSE_KEY,
         KEY_CLOSE,
         "Close Tab",
         "Close the currently active tab",
         "w",
         false,
      ),
      (
         NEW_KEY,
         KEY_NEW,
         "New Tab",
         "Open a new tab with the current channel",
         "t",
         false,
      ),
      (
         CYCLE_KEY,
         KEY_NEXT,
         "Cycle Tabs Forward",
         "Switch to the next tab (wraps around to first)",
         "tab",
         false,
      ),
      (
         CYCLE_KEY,
         KEY_BACK,
         "Cycle Tabs Backward",
         "Switch to the previous tab (wraps around to last)",
         "tab",
         true,
      ),
   ];
   let on = all
      .into_iter()
      .filter(|(switch, ..)| is(switch))
      .map(|(_, key, title, about, press, shift)| {
         Shortcut {
            key:         key.to_owned(),
            title:       title.to_owned(),
            description: Some(about.to_owned()),
            default:     Keys {
               key: press.to_owned(),
               ctrl: true,
               shift,
               alt: false,
            },
         }
      })
      .collect::<Vec<_>>();
   settings::define_shortcuts(&on);
}

pub fn is(key: &str) -> bool {
   match settings::get(key) {
      Setting::Switch(on) => on,
      _ => ON.contains(&key),
   }
}

pub fn choice(key: &str) -> Option<String> {
   match settings::get(key) {
      Setting::Text(value) => Some(value),
      _ => None,
   }
}

#[expect(
   clippy::cast_possible_truncation,
   clippy::cast_sign_loss,
   reason = "clamped to a small range first"
)]
fn number(key: &str, default: f64, min: f64, max: f64) -> u32 {
   let value = match settings::get(key) {
      Setting::Number(value) if value.is_finite() => value,
      _ => default,
   };
   value.clamp(min, max).round() as u32
}

/// The tabs' width and height, in percent of the usual.
pub fn size() -> (u32, u32) {
   let dragged = storage::get(WIDTH).and_then(|width| width.trim().parse::<u32>().ok());
   (
      dragged.map_or_else(
         || number(WIDTH, 100.0, 50.0, 200.0),
         |width| width.clamp(50, 200),
      ),
      number(HEIGHT, 100.0, 50.0, 200.0),
   )
}

/// Keeps the width a tab's edge was dragged to. It is no setting of the page,
/// so it is stored beside the tabs.
pub fn set_width(width: u32) {
   if let Err(err) = storage::set(WIDTH, &width.to_string()) {
      write(Level::Warn, &format!("the tab width is not saved: {err:?}"));
   }
}

/// How many tabs the number keys reach, 0 when they do nothing.
pub fn number_keys() -> u32 {
   if is(NUMBER_KEYS) {
      number(NUMBER_COUNT, 3.0, 1.0, 9.0)
   } else {
      0
   }
}

pub fn number_right() -> bool {
   choice(NUMBER_SIDE).as_deref() == Some("right")
}

pub fn at_bottom() -> bool {
   choice(POSITION).as_deref() == Some("bottom")
}

/// The bar's names of the animations that are turned off.
pub fn still() -> Vec<String> {
   let Some(on) = settings::get_list(ANIMATIONS) else {
      return Vec::new();
   };
   MOVES
      .iter()
      .filter(|(value, ..)| !on.iter().any(|on| on == value))
      .map(|(.., name)| (*name).to_owned())
      .collect()
}

pub fn rules() -> Rules {
   Rules {
      one_per_server: is(ONE),
      most:           usize::try_from(number(MOST, 0.0, 0.0, 20.0)).unwrap_or(0),
      compact:        is(COMPACT),
      existing:       is(EXISTING),
      create:         is(CREATE),
      rapid:          is(RAPID),
      rapid_within:   u64::from(number(RAPID_WITHIN, 3.0, 1.0, 60.0)) * 1000,
   }
}

pub const MENUS: [MenuTarget; 2] = [MenuTarget::Channel, MenuTarget::User];
