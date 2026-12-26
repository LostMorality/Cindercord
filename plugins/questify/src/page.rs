//! The settings page: the original's cards, labels and options, and what they are set to.

use crate::sunbird::plugin::{
   json::Value,
   settings::{
      self,
      Choice,
      Field,
      FieldKind,
      Kind,
      Multiselect,
      Select,
      Slider,
      SwitchSpec,
      Value as Setting,
   },
   storage,
   surfaces::call,
};

use crate::{
   alert::{
      Alert,
      NO_SOUND,
   },
   quest::{
      Filter,
      Group,
      Status,
      Subsort,
      combination,
   },
};

pub const DISABLE_EVERYTHING: &str = "disableQuestsEverything";
const DISABLE_FEATURES: &str = "disabledQuestFeatures";
pub const BANNER: &str = "disableSponsoredBanner";
pub const FRIENDS_PROMO: &str = "disableFriendsListPromo";
pub const ACCOUNT_PANEL_PROMO: &str = "disableAccountPanelPromo";
pub const PANEL_PROGRESS: &str = "disableAccountPanelQuestProgress";
pub const BADGES: &str = "disableOrbsAndQuestsBadges";
const PREVENT_COMBINATIONS: &str = "preventNotificationCombinations";
const PREVENT_TERMS: &str = "preventNotificationTerms";
const HIDDEN_COMBINATIONS: &str = "hiddenQuestCombinations";
const HIDDEN_TERMS: &str = "hiddenQuestTerms";
const DISPLAY: &str = "questButtonDisplay";
const INDICATOR: &str = "questButtonIndicator";
const BADGE_COLOR: &str = "questButtonBadgeColor";
const GRADIENT: &str = "questTileGradient";
const FETCH_INTERVAL: &str = "questFetchInterval";
const DISABLED: &str = "disabled";
const HIDDEN: &str = "hidden";
/// Where the order of the statuses is saved, first to last.
const ORDER: &str = "questOrder";
/// Settings from before the page had cards.
const OLD_HIDE: &str = "hide";
const OLD_NOTIFY: &str = "notify";
const MOVED: &str = "movedOldSettings";

const TERMS_HELP: &str = "Separate terms with commas. Matching is case-insensitive.\nOptional \
                          strict prefixes narrow a term to one field:\nname: or quest: matches \
                          Quest name.\ngame: or title: matches game title.\npub: or publisher: \
                          matches game publisher.\nTerms without a matching prefix check all \
                          three fields.";

const REWARDS: [(u64, &str); 5] = [
   (4, "Orbs"),
   (2, "In Game Items"),
   (3, "Profile Collectibles"),
   (1, "Reward Codes"),
   (5, "Nitro Codes"),
];

const TASKS: [(&str, &str); 10] = [
   ("WATCH_VIDEO", "Watch Video"),
   ("WATCH_VIDEO_ON_MOBILE", "Watch Video on Mobile"),
   ("ACHIEVEMENT_IN_ACTIVITY", "Achievement in Activity"),
   ("ACHIEVEMENT_IN_GAME", "Achievement in Game"),
   ("PLAY_ACTIVITY", "Play Activity"),
   ("PLAY_ON_DESKTOP", "Play on Desktop"),
   ("PLAY_ON_DESKTOP_V2", "Play on Desktop V2"),
   ("STREAM_ON_DESKTOP", "Stream on Desktop"),
   ("PLAY_ON_PLAYSTATION", "Play on PlayStation"),
   ("PLAY_ON_XBOX", "Play on Xbox"),
];

const NEWEST: (&str, &str) = (Subsort::RecentDesc.value(), "Added (Newest)");
const OLDEST: (&str, &str) = (Subsort::RecentAsc.value(), "Added (Oldest)");

/// What a press on the server list button does.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
   OpenQuests,
   ContextMenu,
   PluginSettings,
   Nothing,
}

const fn order_key(status: Status) -> &'static str {
   match status {
      Status::Unclaimed => "questOrderUnclaimed",
      Status::Claimed => "questOrderClaimed",
      Status::Ignored => "questOrderIgnored",
      Status::Expired => "questOrderExpired",
   }
}

const fn subsort_key(status: Status) -> &'static str {
   match status {
      Status::Unclaimed => "unclaimedSubsort",
      Status::Claimed => "claimedSubsort",
      Status::Ignored => "ignoredSubsort",
      Status::Expired => "expiredSubsort",
   }
}

/// The setting for the color of the tiles with a status, the one for whether they get it, and the
/// original's color.
const fn tile_keys(status: Status) -> (&'static str, &'static str, &'static str) {
   match status {
      Status::Unclaimed => ("questTileUnclaimedColor", "questTileUnclaimedColorEnabled", "#2B5E7F"),
      Status::Claimed => ("questTileClaimedColor", "questTileClaimedColorEnabled", "#5D2B7F"),
      Status::Ignored => ("questTileIgnoredColor", "questTileIgnoredColorEnabled", "#7F2B2C"),
      Status::Expired => ("questTileExpiredColor", "questTileExpiredColorEnabled", "#242429"),
   }
}

/// The shade a colored tile has over its picture.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Gradient {
   Intense,
   Default,
   Black,
   Hide,
}

const fn default_subsort(status: Status) -> Subsort {
   match status {
      Status::Unclaimed => Subsort::ExpiringAsc,
      Status::Claimed => Subsort::ClaimedDesc,
      Status::Ignored => Subsort::RecentDesc,
      Status::Expired => Subsort::ExpiringDesc,
   }
}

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

fn entry(key: &str, title: &str, description: &str, kind: FieldKind) -> Field {
   Field {
      key: key.to_owned(),
      title: title.to_owned(),
      description: (!description.is_empty()).then(|| description.to_owned()),
      kind,
   }
}

fn card(title: &str, description: &str) -> Field {
   entry(&format!("card:{title}"), title, description, FieldKind::Notice(false))
}

fn heading(title: &str) -> Field {
   entry(&format!("heading:{title}"), title, "", FieldKind::Notice(false))
}

fn switch(key: &str, title: &str, description: &str, default: bool) -> Field {
   entry(
      key,
      title,
      description,
      FieldKind::Basic(Kind::Switch(SwitchSpec {
         default,
         holds: None,
      })),
   )
}

fn select(
   key: &str,
   title: &str,
   description: &str,
   options: Vec<Choice>,
   default: &str,
) -> Field {
   entry(
      key,
      title,
      description,
      FieldKind::Basic(Kind::Select(Select {
         options,
         default: default.to_owned(),
      })),
   )
}

fn multiselect(
   key: &str,
   title: &str,
   description: &str,
   options: Vec<Choice>,
   default: &[&str],
) -> Field {
   entry(
      key,
      title,
      description,
      FieldKind::Multiselect(Multiselect {
         options,
         default: default.iter().map(|&value| value.to_owned()).collect(),
      }),
   )
}

/// Discord's sounds, named as the original names them, with the defaults kept when the list
/// can't load.
fn sounds() -> Vec<Choice> {
   let mut names = call("audio", "sounds", "{}")
      .ok()
      .and_then(|answer| Value::parse(&answer))
      .map(|list| list.items().iter().filter_map(Value::text).collect::<Vec<_>>())
      .unwrap_or_default();
   for alert in Alert::ALL {
      let sound = alert.default_sound();
      if sound != NO_SOUND && !names.iter().any(|name| name == sound) {
         names.push(sound.to_owned());
      }
   }
   names.sort_by_cached_key(|name| sound_label(name));
   names.dedup();
   std::iter::once(Choice {
      value: NO_SOUND.to_owned(),
      label: "DISABLED".to_owned(),
   })
   .chain(names.into_iter().map(|name| {
      Choice {
         label: sound_label(&name),
         value: name,
      }
   }))
   .collect()
}

/// `bop_message1` as `BOP MESSAGE 1`.
fn sound_label(name: &str) -> String {
   let mut label = String::with_capacity(name.len() + 2);
   let mut digit = false;
   for ch in name.chars() {
      if ch.is_ascii_digit() && !digit {
         label.push(' ');
      }
      digit = ch.is_ascii_digit();
      label.push(if ch == '_' { ' ' } else { ch.to_ascii_uppercase() });
   }
   label
}

fn combinations() -> Vec<Choice> {
   REWARDS
      .iter()
      .flat_map(|(reward, reward_label)| {
         TASKS.iter().map(move |(task, task_label)| {
            Choice {
               value: combination(*reward, task),
               label: format!("{reward_label} / {task_label}"),
            }
         })
      })
      .collect()
}

fn alert_fields(fields: &mut Vec<Field>, alert: Alert, sounds: &[Choice]) {
   let (notify, sound, notify_help, sound_help) = match alert {
      Alert::Completed => {
         (
            "Show a notification when a Quest is completed:",
            "Play a sound when a Quest is completed:",
            "",
            "",
         )
      },
      Alert::New => {
         (
            "Show a notification when new Quests are detected:",
            "Play a sound when new Quests are detected:",
            "",
            "",
         )
      },
      Alert::Excluded => {
         (
            "Show a notification when new excluded Quests are detected:",
            "Play a sound when new excluded Quests are detected:",
            "Some Quests are excluded from your available Quests list due to region or platform restrictions.\nWhen enabled, Questify will fetch their Quest configs, apply your Quest Relevancy filters, print the resolved excluded Quest data to console, and show a separate notification for matching excluded Quests.",
            "Some Quests are excluded from your available Quests list due to region or platform restrictions.\nWhen a sound is selected, Questify will fetch their Quest configs, apply your Quest Relevancy filters, print the resolved excluded Quest data to console, and play this sound for matching excluded Quests.",
         )
      },
   };
   fields.push(switch(
      alert.notify_key(),
      notify,
      notify_help,
      alert.default_notify(),
   ));
   fields.push(select(
      alert.sound_key(),
      sound,
      sound_help,
      sounds.to_vec(),
      alert.default_sound(),
   ));
   fields.push(entry(
      alert.volume_key(),
      "Volume:",
      "",
      FieldKind::Slider(Slider {
         default: 100.0,
         min:     0.0,
         max:     100.0,
         step:    1.0,
      }),
   ));
   fields.push(entry(
      alert.preview_key(),
      "Preview",
      "",
      FieldKind::Basic(Kind::Button(None)),
   ));
}

fn feature_fields(fields: &mut Vec<Field>) {
   fields.extend([
      card(
         "Quest Features",
         "Modify how Quests behave to enhance or remove functionality.",
      ),
      heading("Disable Features"),
      switch(
         DISABLE_EVERYTHING,
         "Completely disable Quest functionality:",
         "This will disable all plugin enhancements, hide the Quests page and Quest elements across Discord, and empty the Quest data Discord fetches. This will not affect the shop as Orbs are too intrinsically tied to it as a secondary currency.",
         false,
      ),
      multiselect(
         DISABLE_FEATURES,
         "Disable specific features:",
         "Sponsored Banner is a paid-for Quest banner at the top of the Quests page.\nFriends List Promo is a card that displays on the \"Active Now\" section of your Friends List while a user you share a server with is playing a game with an active Quest.\nAccount Panel Promo is a paid-for Quest promotion that appears above your user account panel.\nAccount Panel Progress is the active or completed Quest progress shown above your user account panel.\nQuest & Orbs Badges are badges on user profiles for when someone has completed at least one Quest or bought the Orbs badge respectively.",
         choices(&[
            (BANNER, "Sponsored Banner"),
            (FRIENDS_PROMO, "Friends List Promo"),
            (ACCOUNT_PANEL_PROMO, "Account Panel Promo"),
            (PANEL_PROGRESS, "Account Panel Progress"),
            (BADGES, "Quest & Orbs Badges"),
         ]),
         &[FRIENDS_PROMO, ACCOUNT_PANEL_PROMO],
      ),
      card(
         "Quest Relevancy",
         "Filter which Quests are eligible for various Questify settings. Quests that are queued, auto-completing, completed, or have any user progress are exempt from these filters.",
      ),
      heading("Prevent Notifications"),
      multiselect(
         PREVENT_COMBINATIONS,
         "Quests matching selected reward and task combinations will be ignored by Quest Button visibility, badge count, and new Quest alerts.",
         "",
         combinations(),
         &[],
      ),
      entry(
         PREVENT_TERMS,
         "Quests whose Quest name, game title, or publisher contains any of these terms will be ignored by Quest Button visibility, badge count, and new Quest alerts.",
         TERMS_HELP,
         FieldKind::Basic(Kind::Text(String::new())),
      ),
      heading("Hide Quests"),
      multiselect(
         HIDDEN_COMBINATIONS,
         "Quests matching selected reward and task combinations will be hidden from the Quests page and ignored by all Questify settings, including alerts and auto-completion.",
         "",
         combinations(),
         &[],
      ),
      entry(
         HIDDEN_TERMS,
         "Quests whose Quest name, game title, or publisher contains any of these terms will be hidden from the Quests page and ignored by all Questify settings, including alerts and auto-completion.",
         TERMS_HELP,
         FieldKind::Basic(Kind::Text(String::new())),
      ),
   ]);
}

fn button_fields(fields: &mut Vec<Field>) {
   let actions = choices(&[
      ("open-quests", "Open Quests"),
      ("context-menu", "Context Menu"),
      ("plugin-settings", "Plugin Settings"),
      ("nothing", "Nothing"),
   ]);
   fields.extend([
      card(
         "Quest Button",
         "Show a Quest Button in the server list with an optional indicator for unclaimed and unignored Quests.",
      ),
      heading("Button Behavior"),
      select(
         "questButtonLeftClickAction",
         "Left Click Action:",
         "",
         actions.clone(),
         "open-quests",
      ),
      select(
         "questButtonMiddleClickAction",
         "Middle Click Action:",
         "",
         actions.clone(),
         "plugin-settings",
      ),
      select(
         "questButtonRightClickAction",
         "Right Click Action:",
         "",
         actions,
         "context-menu",
      ),
      select(
         DISPLAY,
         "Button Visibility:",
         "Always shows the Quest Button whenever this feature is enabled.\nUnclaimed only shows it while you have relevant unclaimed Quest rewards.\nNever hides the Quest Button.",
         choices(&[("always", "Always"), ("unclaimed", "Unclaimed"), ("never", "Never")]),
         "always",
      ),
      select(
         INDICATOR,
         "Unclaimed Indicator:",
         "Pill shows Discord's unread-style marker beside the Quest Button.\nBadge shows the number of relevant unclaimed Quest rewards.\nBoth shows the pill and badge together.\nNone hides unclaimed indicators.",
         choices(&[("pill", "Pill"), ("badge", "Badge"), ("both", "Both"), ("none", "None")]),
         "both",
      ),
      entry(
         BADGE_COLOR,
         "Badge Color:",
         "",
         FieldKind::Color("#2B5E7F".to_owned()),
      ),
   ]);
}

fn notification_fields(fields: &mut Vec<Field>) {
   let sounds = sounds();
   fields.push(card(
      "Quest Notifications",
      "Configure Quest completed and new Quest detected notifications and alerts.",
   ));
   fields.push(heading("Quest Completed"));
   alert_fields(fields, Alert::Completed, &sounds);
   fields.push(heading("New Quests Detected"));
   alert_fields(fields, Alert::New, &sounds);
   alert_fields(fields, Alert::Excluded, &sounds);
   fields.push(select(
      FETCH_INTERVAL,
      "Quest Fetch Interval:",
      "Discord only fetches Quests on load and when you visit the Quests page.\nThis interval periodically fetches Quests for you while the client stays open, so Quest Button indicators and new Quest alerts can stay up to date throughout the day.\nThis only runs if enabled and if the Quest Button or Quest Notifications settings are configured in a way which makes fetching periodically meaningful.",
      choices(&[
         (DISABLED, "DISABLED"),
         ("1800", "30 Minutes"),
         ("2700", "45 Minutes"),
         ("3600", "1 Hour"),
         ("10800", "3 Hours"),
         ("21600", "6 Hours"),
         ("43200", "12 Hours"),
      ]),
      "2700",
   ));
}

fn tile_fields(fields: &mut Vec<Field>) {
   fields.extend([
      card(
         "Quest Tiles",
         "Highlight Quests with optional theme colors for visibility.",
      ),
      heading("Tile Behavior"),
      select(
         GRADIENT,
         "Gradient Style:",
         "Intense and Default use the selected tile color in the asset gradient.\nSubtle Black keeps a darker neutral gradient for contrast.\nNo Gradient leaves the asset gradient to Discord.",
         choices(&[
            ("intense", "Intense Restyle Gradient"),
            ("default", "Default Restyle Gradient"),
            ("black", "Subtle Black Gradient"),
            ("hide", "No Gradient"),
         ]),
         "intense",
      ),
      heading("Tile Colors"),
   ]);
   for status in Status::ALL {
      let (color, enabled, default) = tile_keys(status);
      fields.push(switch(enabled, &format!("Color {} Quests:", status.name()), "", true));
      fields.push(entry(
         color,
         &format!("{}:", status.name()),
         "",
         FieldKind::Color(default.to_owned()),
      ));
   }
}

fn order_fields(fields: &mut Vec<Field>) {
   let places = choices(&[
      ("0", "First"),
      ("1", "Second"),
      ("2", "Third"),
      ("3", "Fourth"),
      (HIDDEN, "Hidden"),
   ]);
   fields.push(card(
      "Reorder Quests",
      "Hidden statuses are filtered out with any sort option. The order itself has no effect here yet: Discord sorts the Quests that are left.",
   ));
   fields.push(heading("Status Order"));
   for (status, place) in Status::ALL.into_iter().zip(["0", "1", "2", "3"]) {
      fields.push(select(
         order_key(status),
         &format!("{}:", status.name()),
         "Selecting an occupied position swaps the two statuses. Hidden statuses are removed from the Quest lists.",
         places.clone(),
         place,
      ));
   }
   fields.push(heading("Subsorts"));
   let expiring = [
      NEWEST,
      OLDEST,
      (Subsort::ExpiringAsc.value(), "Expiring (Soonest)"),
      (Subsort::ExpiringDesc.value(), "Expiring (Latest)"),
   ];
   for status in Status::ALL {
      let options = match status {
         Status::Unclaimed | Status::Ignored => expiring,
         Status::Claimed => {
            [
               NEWEST,
               OLDEST,
               (Subsort::ClaimedDesc.value(), "Claimed (Most Recent)"),
               (Subsort::ClaimedAsc.value(), "Claimed (Least Recent)"),
            ]
         },
         Status::Expired => {
            [
               NEWEST,
               OLDEST,
               (Subsort::ExpiringDesc.value(), "Expired (Most Recent)"),
               (Subsort::ExpiringAsc.value(), "Expired (Least Recent)"),
            ]
         },
      };
      let help = match status {
         Status::Unclaimed => "Completed but unclaimed Quests stay below incomplete unclaimed Quests, then this subsort is applied within those groups.",
         Status::Claimed => "Claimed Quests can be sorted by claim time or by when the Quest was added.",
         Status::Ignored => "Ignored Quests still keep their ignored group position, then this subsort controls their order inside that group.",
         Status::Expired => "Expired Quests can be sorted by expiration time or by when the Quest was added.",
      };
      fields.push(select(
         subsort_key(status),
         &format!("{} Subsort:", status.name()),
         help,
         choices(&options),
         default_subsort(status).value(),
      ));
   }
}

pub fn define() {
   let mut fields = Vec::with_capacity(67);
   feature_fields(&mut fields);
   button_fields(&mut fields);
   notification_fields(&mut fields);
   tile_fields(&mut fields);
   order_fields(&mut fields);
   if storage::get(MOVED).is_none() {
      let mut old = fields.clone();
      old.push(select(OLD_HIDE, "Hide", "", choices(&[("none", "None"), ("claimed", "Claimed"), ("all", "All")]), "none"));
      old.push(switch(OLD_NOTIFY, "Notify", "", true));
      settings::define_page(&old);
      move_old();
   }
   settings::define_page(&fields);
}

/// Carries over what the page of older versions was set to, once.
fn move_old() {
   match choice(OLD_HIDE).as_deref() {
      Some("claimed") => {
         settings::set(order_key(Status::Claimed), &Setting::Text(HIDDEN.to_owned()));
      },
      Some("all") => {
         settings::set(DISABLE_EVERYTHING, &Setting::Switch(true));
      },
      _ => {},
   }
   if matches!(settings::get(OLD_NOTIFY), Setting::Switch(false)) {
      for alert in [Alert::Completed, Alert::New] {
         settings::set(alert.notify_key(), &Setting::Switch(false));
      }
   }
   let _ = storage::set(MOVED, "true");
}

fn choice(key: &str) -> Option<String> {
   match settings::get(key) {
      Setting::Text(value) => Some(value),
      _ => None,
   }
}

pub fn everything_disabled() -> bool {
   matches!(settings::get(DISABLE_EVERYTHING), Setting::Switch(true))
}

/// Whether the feature is picked in the list of features to go without.
pub fn feature_disabled(feature: &str) -> bool {
   settings::get_list(DISABLE_FEATURES).is_some_and(|list| list.iter().any(|key| key == feature))
}

/// The color of the tiles with a status as `#rrggbb`, `None` when they keep Discord's.
pub fn tile_color(status: Status) -> Option<String> {
   let (color, enabled, default) = tile_keys(status);
   if matches!(settings::get(enabled), Setting::Switch(false)) {
      return None;
   }
   let color = choice(color)
      .filter(|color| {
         color
            .strip_prefix('#')
            .is_some_and(|hex| hex.len() == 6 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
      })
      .unwrap_or_else(|| default.to_owned());
   Some(color)
}

pub fn gradient() -> Gradient {
   match choice(GRADIENT).as_deref() {
      Some("default") => Gradient::Default,
      Some("black") => Gradient::Black,
      Some("hide") => Gradient::Hide,
      _ => Gradient::Intense,
   }
}

/// The quests that never show up anywhere.
pub fn hide_filter() -> Filter {
   filter(HIDDEN_COMBINATIONS, HIDDEN_TERMS)
}

/// The quests that show up without counting or alerting.
pub fn quiet_filter() -> Filter {
   filter(PREVENT_COMBINATIONS, PREVENT_TERMS)
}

fn filter(combinations: &str, terms: &str) -> Filter {
   Filter::new(
      settings::get_list(combinations).unwrap_or_default(),
      &choice(terms).unwrap_or_default(),
   )
}

pub fn action(button: &str) -> Action {
   let (key, default) = match button {
      "left" => ("questButtonLeftClickAction", Action::OpenQuests),
      "middle" => ("questButtonMiddleClickAction", Action::PluginSettings),
      "right" => ("questButtonRightClickAction", Action::ContextMenu),
      _ => return Action::Nothing,
   };
   match choice(key).as_deref() {
      Some("open-quests") => Action::OpenQuests,
      Some("context-menu") => Action::ContextMenu,
      Some("plugin-settings") => Action::PluginSettings,
      Some("nothing") => Action::Nothing,
      _ => default,
   }
}

/// Whether the button shows for this many unclaimed quests.
pub fn button_shows(count: usize) -> bool {
   match choice(DISPLAY).as_deref() {
      Some("never") => false,
      Some("unclaimed") => count > 0,
      _ => true,
   }
}

/// Whether the button gets the pill, and whether it gets the badge.
pub fn indicators() -> (bool, bool) {
   match choice(INDICATOR).as_deref() {
      Some("pill") => (true, false),
      Some("badge") => (false, true),
      Some("none") => (false, false),
      _ => (true, true),
   }
}

/// The badge's colour as `0xRRGGBB` and whether its text is dark on it.
pub fn badge_color() -> (u32, bool) {
   let color = choice(BADGE_COLOR)
      .and_then(|text| u32::from_str_radix(text.strip_prefix('#')?, 16).ok())
      .filter(|&color| color <= 0xFF_FFFF)
      .unwrap_or(0x2B_5E7F);
   let part = |shift: u32| (color >> shift) & 0xFF;
   let luminance = part(16) * 299 + part(8) * 587 + part(0) * 114;
   (color, luminance >= 127_500)
}

/// Seconds between two fetches, `None` when nothing would come of fetching.
pub fn fetch_interval() -> Option<u64> {
   if everything_disabled() {
      return None;
   }
   let seconds = choice(FETCH_INTERVAL).map_or(Some(2700), |value| value.parse::<u64>().ok())?;
   let display = choice(DISPLAY);
   let (pill, badge) = indicators();
   let button = match display.as_deref() {
      Some("never") => false,
      Some("unclaimed") => true,
      _ => pill || badge,
   };
   let alerts = [Alert::New, Alert::Excluded]
      .into_iter()
      .any(|alert| alert.notifies() || alert.sound().is_some());
   (button || alerts).then(|| seconds.clamp(1800, 43_200))
}

/// The statuses first to last.
fn order() -> [Status; 4] {
   let saved = storage::get(ORDER).unwrap_or_default();
   let mut order = saved
      .trim_matches('"')
      .split(',')
      .filter_map(|name| Status::ALL.into_iter().find(|status| status.name() == name))
      .collect::<Vec<_>>();
   order.extend(Status::ALL);
   let mut unique = Vec::with_capacity(4);
   for status in order {
      if !unique.contains(&status) {
         unique.push(status);
      }
   }
   unique.try_into().unwrap_or(Status::ALL)
}

/// Moves a status to the place picked for it: the one already there takes its old place.
pub fn reorder(key: &str) {
   let Some(status) = Status::ALL.into_iter().find(|&status| order_key(status) == key) else {
      return;
   };
   let Some(place) = choice(key).and_then(|value| value.parse::<usize>().ok()) else {
      return;
   };
   let mut order = order();
   let Some(old) = order.iter().position(|&other| other == status) else {
      return;
   };
   if place == old || place >= order.len() {
      return;
   }
   order.swap(place, old);
   let names = order.map(Status::name).join(",");
   let _ = storage::set(ORDER, &format!("\"{names}\""));
   let moved = order[old];
   if choice(order_key(moved)).as_deref() != Some(HIDDEN) {
      settings::set(order_key(moved), &Setting::Text(old.to_string()));
   }
}

pub fn groups() -> [Group; 4] {
   order().map(|status| {
      Group {
         status,
         hidden: choice(order_key(status)).as_deref() == Some(HIDDEN),
         subsort: choice(subsort_key(status))
            .and_then(|value| Subsort::parse(&value))
            .unwrap_or_else(|| default_subsort(status)),
      }
   })
}
