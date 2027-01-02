//! What the Plugins page sorts and filters by, as Equicord's does: which mod
//! a plugin comes from, its tags, the user's favorites, and which are new.

use std::{
   collections::{
      BTreeMap,
      BTreeSet,
      HashMap,
   },
   io::ErrorKind,
   path::{
      Path,
      PathBuf,
   },
   sync::{
      Arc,
      LazyLock,
      Mutex,
      MutexGuard,
      PoisonError,
   },
   time::{
      Duration,
      Instant,
      SystemTime,
      UNIX_EPOCH,
   },
};

use serde::{
   Deserialize,
   Serialize,
};

use crate::{
   PluginInfo,
   equicord,
   plugin_list::matches_query,
};

/// Every tag Equicord gives its plugins, in its order.
pub const TAGS: [&str; 21] = [
   "Accessibility",
   "Activity",
   "Appearance",
   "Chat",
   "Commands",
   "Console",
   "Customisation",
   "Developers",
   "Emotes",
   "Friends",
   "Fun",
   "Media",
   "Notifications",
   "Organisation",
   "Privacy",
   "Reactions",
   "Roles",
   "Servers",
   "Shortcuts",
   "Utility",
   "Voice",
];

/// The tags of plugins Equicord does not have, or left without any.
const OWN_TAGS: [(&str, &[&str]); 67] = [
   ("active-account-badge", &["Appearance", "Notifications"]),
   ("all-discord-ringtones", &["Customisation", "Fun", "Voice"]),
   ("always-super", &["Reactions"]),
   ("audio-spectrum", &["Appearance", "Voice"]),
   ("autocorrect", &["Accessibility", "Chat", "Utility"]),
   ("badge-tier-viewer", &["Friends", "Utility"]),
   ("bulk-expression-cloner", &["Emotes", "Servers", "Utility"]),
   ("canary", &["Developers"]),
   ("collapse-channels", &[
      "Appearance",
      "Organisation",
      "Shortcuts",
   ]),
   ("cordmuffin-updater", &["Utility"]),
   ("ctrl-enter-send", &["Chat", "Shortcuts"]),
   ("cursor-screenshare", &["Utility", "Voice"]),
   ("custom-rpc-share", &["Activity", "Utility"]),
   ("desktop-themes", &["Appearance", "Customisation"]),
   ("direct-file-download", &["Media", "Utility"]),
   ("double-click-voice-channel", &["Utility", "Voice"]),
   ("emoji-spam", &["Emotes", "Fun", "Reactions"]),
   ("example", &["Developers"]),
   ("fake-deafen", &["Fun", "Voice"]),
   ("fix-embeds", &["Chat", "Media"]),
   ("font-changer", &[
      "Accessibility",
      "Appearance",
      "Customisation",
   ]),
   ("game-idler", &["Activity", "Fun"]),
   ("gif-links", &["Chat", "Media"]),
   ("gif-names", &["Chat", "Media", "Organisation"]),
   ("gif-shuffle", &["Fun", "Media"]),
   ("greet-sticker-picker-plus", &["Chat", "Emotes", "Fun"]),
   ("hide-client-badges", &["Appearance", "Privacy"]),
   ("hide-composer-buttons", &["Appearance", "Chat"]),
   ("hide-group-dms", &["Organisation", "Utility"]),
   ("horizontal-server-list", &["Appearance", "Servers"]),
   ("magnet-links", &["Chat", "Utility"]),
   ("message-tags", &["Chat", "Commands", "Shortcuts"]),
   ("middle-click-autoscroll", &["Accessibility", "Utility"]),
   ("muffinshelf", &["Customisation", "Utility"]),
   ("native-titlebar", &["Appearance"]),
   ("no-accidental-calls", &["Appearance", "Voice"]),
   ("no-ads", &["Appearance"]),
   ("no-animations", &["Accessibility", "Appearance"]),
   ("no-default-hang-status", &["Activity", "Privacy", "Voice"]),
   ("no-haptics", &["Accessibility"]),
   ("no-quests-on-startup", &["Utility"]),
   ("no-telemetry", &["Privacy"]),
   ("platform-spoofer", &["Activity", "Fun", "Privacy"]),
   ("plugin-presets", &["Organisation", "Utility"]),
   ("profile-images", &["Media", "Utility"]),
   ("quest-runner", &["Activity", "Utility"]),
   ("quick-delete", &["Chat", "Utility"]),
   ("read-all", &["Notifications", "Servers"]),
   ("reply-commands", &["Chat", "Commands"]),
   ("scroll-speed-fix", &["Accessibility", "Utility"]),
   ("self-forward", &["Chat"]),
   ("send-and-forget", &["Chat", "Utility"]),
   ("server-time-limit", &["Servers", "Utility"]),
   ("session-notifier", &["Notifications", "Privacy"]),
   ("shortcut-screenshare", &["Shortcuts", "Voice"]),
   ("solid-toggle", &["Appearance"]),
   ("soundboard-cloner", &["Servers", "Utility", "Voice"]),
   ("spoiler-mode", &["Chat", "Privacy"]),
   ("spotify-tweaks", &["Activity", "Media"]),
   ("show-image-links", &["Chat", "Media"]),
   ("stream-codec-selector", &["Utility", "Voice"]),
   ("taptap", &["Chat", "Shortcuts"]),
   ("translate-it-all", &["Chat", "Utility"]),
   ("voice-indicator", &["Friends", "Voice"]),
   ("voice-message-button", &["Chat", "Media"]),
   ("yandex-translate", &["Chat", "Utility"]),
   ("youtube-description", &["Chat", "Media"]),
];

/// Bundled under another name than Equicord's.
const RENAMED: [(&str, &str); 3] = [
   ("base-decoder", "DecodeBase64"),
   ("unread-badge-count", "UnreadCountBadge"),
   ("voice-chat-utils", "VoiceChatUtilities"),
];

/// How long a plugin counts as new, Equicord's two days.
const NEW_FOR: u64 = 60 * 60 * 24 * 2;
/// How long after a failed read or write of the file the next one waits.
const RETRY: Duration = Duration::from_secs(30);
const FILE: &str = "plugin-shelf.json";

/// Which mod a plugin was made in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Made {
   Equicord,
   Vencord,
   /// Neither, as the user's own plugins are in Equicord.
   Elsewhere,
}

/// What Equicord's own page shows of a plugin beside what the plugin says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
   pub made: Made,
   /// What Equicord calls it.
   pub name: Option<String>,
   /// Its folder in Equicord's source, for one Equicord has.
   pub path: Option<String>,
   pub tags: Vec<String>,
}

/// Where a plugin's buttons go that the user can hide.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Buttons {
   Chat,
   Message,
}

/// Which plugins the page lists, Equicord's own choices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Show {
   All,
   Favorites,
   Enabled,
   Disabled,
   Equicord,
   Vencord,
   New,
   UserPlugins,
   ApiPlugins,
}

impl Show {
   pub const ALL: [Self; 9] = [
      Self::All,
      Self::Favorites,
      Self::Enabled,
      Self::Disabled,
      Self::Equicord,
      Self::Vencord,
      Self::New,
      Self::UserPlugins,
      Self::ApiPlugins,
   ];

   #[must_use]
   pub const fn label(self) -> &'static str {
      match self {
         Self::All => "Show All",
         Self::Favorites => "Show Favorites",
         Self::Enabled => "Show Enabled",
         Self::Disabled => "Show Disabled",
         Self::Equicord => "Show Equicord",
         Self::Vencord => "Show Vencord",
         Self::New => "Show New",
         Self::UserPlugins => "Show UserPlugins",
         Self::ApiPlugins => "Show API Plugins",
      }
   }
}

/// What Equicord says of a plugin.
struct Facts {
   made:    Made,
   name:    Option<String>,
   path:    Option<String>,
   tags:    Vec<String>,
   terms:   Vec<String>,
   /// The capitals of Equicord's name, so `bf` finds `BetterFolders`.
   acronym: String,
}

/// A row of Equicord's list that names a plugin.
pub(crate) struct Listed {
   pub name:  String,
   pub path:  String,
   pub tags:  Vec<String>,
   pub terms: Vec<String>,
}

static LISTED: LazyLock<Vec<Listed>> = LazyLock::new(|| {
   equicord::list::parse_list(equicord::SNAPSHOT.as_bytes())
      .unwrap_or_else(|| {
         // Built in and read by the tests, so another try would end the same.
         log::warn!("plugin shelf: the built-in Equicord list does not parse");
         Vec::new()
      })
      .into_iter()
      .map(equicord::list::RawPlugin::listed)
      .collect()
});

fn made_at(path: &str) -> Made {
   if path.starts_with("src/equicordplugins/") {
      Made::Equicord
   } else if path.starts_with("src/plugins/") {
      Made::Vencord
   } else {
      Made::Elsewhere
   }
}

/// Looks `name` up, by the file it was built from when `source` names one.
fn look_up(name: &str, source: Option<&str>) -> Facts {
   let path = source
      .and_then(|source| source.strip_prefix("equicord:"))
      .map(|source| source.rsplit_once('@').map_or(source, |(path, _)| path));
   let theirs = RENAMED
      .iter()
      .find(|(ours, _)| *ours == name)
      .map_or(name, |&(_, theirs)| theirs);
   let listed = LISTED.iter().find(|row| {
      path.map_or_else(
         || equicord::list::same_name(&row.name, theirs),
         |path| row.path == path,
      )
   });
   let made = path
      .or_else(|| listed.map(|row| row.path.as_str()))
      .map_or(Made::Elsewhere, made_at);
   let mut tags = listed.map_or_else(Vec::new, |row| row.tags.clone());
   if tags.is_empty()
      && let Some((_, own)) = OWN_TAGS.iter().find(|(ours, _)| *ours == name)
   {
      tags = own.iter().map(|&tag| tag.to_owned()).collect();
   }
   Facts {
      made,
      name: listed.map(|row| row.name.clone()),
      path: path
         .map(str::to_owned)
         .or_else(|| listed.map(|row| row.path.clone())),
      tags,
      terms: listed.map_or_else(Vec::new, |row| {
         row.terms.iter().map(|term| term.to_lowercase()).collect()
      }),
      acronym: listed.map_or_else(String::new, |row| {
         row.name
            .chars()
            .filter(char::is_ascii_uppercase)
            .map(|c| c.to_ascii_lowercase())
            .collect()
      }),
   }
}

/// [`look_up`] for each of `all`, remembered while it stays installed, since
/// a page asks each time it draws.
fn facts(all: &[PluginInfo]) -> Vec<Arc<Facts>> {
   /// By plugin, with the source it was looked up by.
   type Known = HashMap<String, (Option<String>, Arc<Facts>)>;
   static KNOWN: LazyLock<Mutex<Known>> = LazyLock::new(Mutex::default);
   let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
   let mut before = std::mem::take(&mut *known);
   let facts = all
      .iter()
      .map(|plugin| {
         let source = &plugin.header.source;
         let facts = before
            .remove(&plugin.name)
            .filter(|(held, _)| held == source)
            .map_or_else(
               || Arc::new(look_up(&plugin.name, source.as_deref())),
               |(_, facts)| facts,
            );
         known.insert(plugin.name.clone(), (source.clone(), Arc::clone(&facts)));
         facts
      })
      .collect();
   drop(known);
   facts
}

/// What `plugin-shelf.json` holds.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Shelf {
   favorites:       BTreeSet<String>,
   /// The plugins whose buttons on the chat bar are hidden.
   hidden_chat:     BTreeSet<String>,
   /// The plugins whose buttons over a message are hidden.
   hidden_messages: BTreeSet<String>,
   /// When each plugin was first listed, in seconds.
   seen:            BTreeMap<String, u64>,
}

struct Kept {
   /// None until the file was read, which leaves one that can't be as it is.
   file:   Option<PathBuf>,
   shelf:  Shelf,
   /// Whether the shelf holds more than the file.
   dirty:  bool,
   /// When reading or writing last failed, to not try on every draw.
   failed: Option<Instant>,
}

fn read(file: &Path) -> Option<Shelf> {
   match std::fs::read(file) {
      Ok(bytes) => {
         serde_json::from_slice(&bytes)
            .inspect_err(|err| log::warn!("plugin shelf: {FILE}: {err}"))
            .ok()
      },
      Err(err) if err.kind() == ErrorKind::NotFound => Some(Shelf::default()),
      Err(err) => {
         log::warn!("plugin shelf: {FILE}: {err}");
         None
      },
   }
}

fn kept() -> MutexGuard<'static, Kept> {
   static KEPT: Mutex<Kept> = Mutex::new(Kept {
      file:   None,
      shelf:  Shelf {
         favorites:       BTreeSet::new(),
         hidden_chat:     BTreeSet::new(),
         hidden_messages: BTreeSet::new(),
         seen:            BTreeMap::new(),
      },
      dirty:  false,
      failed: None,
   });
   let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
   if kept.file.is_none()
      && !kept.waiting()
      && let Some(state) = crate::state()
   {
      kept.load(state.home.join(FILE));
   }
   kept
}

impl Kept {
   fn waiting(&self) -> bool {
      self.failed.is_some_and(|at| at.elapsed() < RETRY)
   }

   fn load(&mut self, file: PathBuf) {
      if let Some(shelf) = read(&file) {
         self.shelf = shelf;
         self.file = Some(file);
         self.failed = None;
      } else {
         self.failed = Some(Instant::now());
      }
   }

   fn save(&mut self) -> bool {
      let Some(file) = &self.file else {
         return false;
      };
      let saved = serde_json::to_vec_pretty(&self.shelf)
         .map_err(std::io::Error::other)
         .and_then(|bytes| crate::atomic_file::write_if_changed(file, &bytes));
      match saved {
         Ok(()) => {
            self.dirty = false;
            self.failed = None;
            true
         },
         Err(err) => {
            log::warn!("plugin shelf: {FILE}: {err}");
            self.failed = Some(Instant::now());
            false
         },
      }
   }
}

impl Shelf {
   const fn hidden(&mut self, buttons: Buttons) -> &mut BTreeSet<String> {
      match buttons {
         Buttons::Chat => &mut self.hidden_chat,
         Buttons::Message => &mut self.hidden_messages,
      }
   }

   /// Notes the plugins of `names` not listed before `now`. Whether that
   /// changed anything. One gone is kept: `names` is short while plugins still
   /// load, and those would count as new right after.
   fn note(&mut self, names: &[&str], now: u64) -> bool {
      let mut changed = false;
      for name in names {
         if !self.seen.contains_key(*name) {
            self.seen.insert((*name).to_owned(), now);
            changed = true;
         }
      }
      changed
   }

   /// The plugins of `names` that came in the last two days, none when that
   /// is all of them, as on the first start.
   fn recent(&self, names: &[&str], now: u64) -> BTreeSet<String> {
      let new = names
         .iter()
         .filter(|name| {
            self
               .seen
               .get(**name)
               .is_some_and(|seen| seen.saturating_add(NEW_FOR) > now)
         })
         .map(|name| (*name).to_owned())
         .collect::<BTreeSet<_>>();
      if new.len() == names.len() {
         BTreeSet::new()
      } else {
         new
      }
   }
}

/// Whether `name` is one of the user's favorites.
#[must_use]
pub fn is_favorite(name: &str) -> bool {
   kept().shelf.favorites.contains(name)
}

/// Makes `name` a favorite, or stops it being one. False when that can't be
/// saved, and then nothing changes.
#[must_use]
pub fn toggle_favorite(name: &str) -> bool {
   let mut kept = kept();
   let flip = |shelf: &mut Shelf| {
      if !shelf.favorites.remove(name) {
         shelf.favorites.insert(name.to_owned());
      }
   };
   flip(&mut kept.shelf);
   let saved = kept.save();
   if !saved {
      flip(&mut kept.shelf);
   }
   saved
}

/// Whether the user hid the `buttons` of plugin `name`.
#[must_use]
pub fn is_hidden(buttons: Buttons, name: &str) -> bool {
   kept().shelf.hidden(buttons).contains(name)
}

/// Shows or hides the `buttons` of plugin `name`. False when that can't be
/// saved, and then nothing changes.
#[must_use]
pub fn set_hidden(buttons: Buttons, name: &str, hidden: bool) -> bool {
   let mut kept = kept();
   let flip = |shelf: &mut Shelf, hidden: bool| {
      if hidden {
         shelf.hidden(buttons).insert(name.to_owned())
      } else {
         shelf.hidden(buttons).remove(name)
      }
   };
   if !flip(&mut kept.shelf, hidden) {
      return true;
   }
   let saved = kept.save();
   if !saved {
      flip(&mut kept.shelf, !hidden);
   }
   saved
}

/// Where each of `all` comes from and its tags, in the same order.
#[must_use]
pub fn origins(all: &[PluginInfo]) -> Vec<Origin> {
   facts(all)
      .iter()
      .map(|facts| {
         Origin {
            made: facts.made,
            name: facts.name.clone(),
            path: facts.path.clone(),
            tags: facts.tags.clone(),
         }
      })
      .collect()
}

/// [`origins`] of one plugin.
#[must_use]
pub fn origin(plugin: &PluginInfo) -> Origin {
   let facts = look_up(&plugin.name, plugin.header.source.as_deref());
   Origin {
      made: facts.made,
      name: facts.name,
      path: facts.path,
      tags: facts.tags,
   }
}

/// The installed plugins as a page shows them.
pub struct Listing<'a> {
   /// What passed, favorites first.
   pub plugins: Vec<&'a PluginInfo>,
   pub new:     BTreeSet<String>,
}

/// The plugins of `all` that `show`, every one of `tags` and `query` keep.
#[must_use]
pub fn list<'a>(all: &'a [PluginInfo], show: Show, tags: &[&str], query: &str) -> Listing<'a> {
   let now = SystemTime::now()
      .duration_since(UNIX_EPOCH)
      .map_or(0, |since| since.as_secs());
   let names = all
      .iter()
      .map(|plugin| plugin.name.as_str())
      .collect::<Vec<_>>();
   let mut kept = kept();
   if !names.is_empty() && kept.file.is_some() {
      kept.dirty |= kept.shelf.note(&names, now);
      if kept.dirty && !kept.waiting() {
         kept.save();
      }
   }
   let new = kept.shelf.recent(&names, now);
   let favorites = kept.shelf.favorites.clone();
   drop(kept);
   let mut plugins = all
      .iter()
      .zip(facts(all))
      .filter(|(plugin, facts)| {
         let api = crate::is_api_plugin(&plugin.name);
         let shown = match show {
            Show::All => !api,
            Show::Favorites => favorites.contains(&plugin.name),
            Show::Enabled => plugin.state.is_on() && !api,
            Show::Disabled => !plugin.state.is_on() && !api,
            Show::Equicord => facts.made == Made::Equicord && !api,
            Show::Vencord => facts.made == Made::Vencord && !api,
            Show::New => new.contains(&plugin.name) && !api,
            Show::UserPlugins => facts.made == Made::Elsewhere && !api,
            Show::ApiPlugins => api,
         };
         shown
            && tags
               .iter()
               .all(|tag| facts.tags.iter().any(|held| held == tag))
            && (matches_query(&plugin.name, plugin.header.description.as_deref(), query)
               || matches_query(&crate::debug::shown_name(&plugin.name), None, query)
               || facts.finds(query))
      })
      .map(|(plugin, _)| plugin)
      .collect::<Vec<_>>();
   plugins.sort_by_key(|plugin| !favorites.contains(&plugin.name));
   Listing { plugins, new }
}

impl Facts {
   /// Whether Equicord's search terms or its name's capitals hold `query`.
   fn finds(&self, query: &str) -> bool {
      let query = query.trim().to_lowercase();
      !query.is_empty()
         && (self.acronym.contains(&query) || self.terms.iter().any(|term| term.contains(&query)))
   }
}

#[cfg(test)]
mod tests {
   use super::{
      Buttons,
      Kept,
      LISTED,
      Made,
      NEW_FOR,
      OWN_TAGS,
      Shelf,
      TAGS,
      look_up,
      read,
   };

   #[test]
   fn plugins_are_known_by_name_and_by_source() {
      let bundled = look_up("better-folders", None);
      assert_eq!(bundled.made, Made::Vencord);
      assert!(bundled.finds("BF"));
      assert!(!bundled.finds(""));
      assert_eq!(look_up("base-decoder", None).made, Made::Equicord);
      let row = LISTED
         .iter()
         .find(|row| row.path.starts_with("src/equicordplugins/") && !row.tags.is_empty())
         .unwrap();
      let built = look_up("eq-anything", Some(&format!("equicord:{}@v1", row.path)));
      assert_eq!(built.made, Made::Equicord);
      assert_eq!(built.tags, row.tags);
      let own = look_up("soundboard-cloner", None);
      assert_eq!(own.made, Made::Elsewhere);
      assert_eq!(own.tags, ["Servers", "Utility", "Voice"]);
   }

   #[test]
   fn every_tag_is_one_the_page_offers() {
      for row in LISTED.iter() {
         for tag in &row.tags {
            assert!(TAGS.contains(&tag.as_str()), "{} has {tag}", row.name);
         }
      }
      for (name, tags) in OWN_TAGS {
         assert!(!tags.is_empty(), "{name}");
         assert!(tags.iter().all(|tag| TAGS.contains(tag)), "{name}");
      }
   }

   #[test]
   fn every_bundled_plugin_has_a_tag() {
      let plugins = concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugins");
      let mut missing = Vec::new();
      for entry in std::fs::read_dir(plugins).unwrap() {
         let entry = entry.unwrap();
         let name = entry.file_name().to_string_lossy().into_owned();
         if entry.file_type().unwrap().is_dir()
            && entry.path().join("Cargo.toml").try_exists().unwrap()
            && look_up(&name, None).tags.is_empty()
         {
            missing.push(name);
         }
      }
      assert!(missing.is_empty(), "no tags: {missing:?}");
   }

   #[test]
   fn a_plugin_is_new_for_two_days_unless_all_are() {
      let mut shelf = Shelf::default();
      assert!(shelf.note(&["a", "b"], 100));
      assert!(!shelf.note(&["a", "b"], 200));
      assert!(shelf.recent(&["a", "b"], 200).is_empty());
      let later = 100 + NEW_FOR;
      assert!(shelf.note(&["a", "b", "c"], later));
      assert!(shelf.recent(&["a", "b", "c"], later).iter().eq(["c"]));
      assert!(shelf.recent(&["a", "b", "c"], later + NEW_FOR).is_empty());
      assert!(!shelf.note(&["a"], later));
      assert!(!shelf.note(&["a", "b"], later));
      assert!(shelf.recent(&["a", "b", "c"], later).iter().eq(["c"]));
   }

   #[test]
   fn a_repaired_file_loads_and_an_unsaved_shelf_stays_dirty() {
      let dir = std::env::temp_dir().join(format!("cindercord-shelf2-{}", std::process::id()));
      std::fs::create_dir_all(&dir).unwrap();
      let file = dir.join("shelf.json");
      std::fs::write(&file, "nonsense").unwrap();
      let mut kept = Kept {
         file:   None,
         shelf:  Shelf::default(),
         dirty:  true,
         failed: None,
      };
      kept.load(file.clone());
      assert!(kept.waiting() && !kept.save());
      std::fs::write(&file, "{\"favorites\":[\"a\"]}").unwrap();
      kept.load(file);
      assert!(!kept.waiting() && kept.shelf.favorites.contains("a"));
      kept.file = Some(dir.clone());
      assert!(!kept.save());
      assert!(kept.dirty && kept.waiting());
      kept.file = Some(dir.join("shelf.json"));
      assert!(kept.save());
      assert!(!kept.dirty && !kept.waiting());
      std::fs::remove_dir_all(&dir).unwrap();
   }

   #[test]
   fn hidden_buttons_are_kept_apart() {
      let mut shelf = Shelf::default();
      shelf.hidden(Buttons::Chat).insert("a".to_owned());
      assert!(!shelf.hidden(Buttons::Message).contains("a"));
      let kept = serde_json::to_string(&shelf).unwrap();
      let mut read: Shelf = serde_json::from_str(&kept).unwrap();
      assert!(read.hidden(Buttons::Chat).contains("a"));
   }

   #[test]
   fn a_broken_file_is_left_alone() {
      let dir = std::env::temp_dir().join(format!("cindercord-shelf-{}", std::process::id()));
      std::fs::create_dir_all(&dir).unwrap();
      let file = dir.join("shelf.json");
      assert!(read(&file).is_some_and(|shelf| shelf.favorites.is_empty()));
      std::fs::write(&file, "{\"favorites\":[\"a\"]}").unwrap();
      assert!(read(&file).is_some_and(|shelf| shelf.favorites.contains("a")));
      std::fs::write(&file, "nonsense").unwrap();
      assert!(read(&file).is_none());
      std::fs::remove_dir_all(&dir).unwrap();
   }
}
