//! Brings over what Equicord's plugins keep in the browser's database
//! instead of `settings.json`: the profile sets, bookmarks and word lists in
//! `VencordData` of each Electron Discord on this PC. Only keys a port of
//! ours keeps the same thing under are read, never a login or a sync secret,
//! and only what the port has nothing of yet is filled, once.
//!
//! What was brought over is listed with the settings', so deleting that file
//! offers all of it again. A database is read again only after it changed.

use std::{
   collections::{
      BTreeMap,
      BTreeSet,
   },
   fs,
   io::{
      Error,
      ErrorKind,
   },
   path::{
      Path,
      PathBuf,
   },
   time::{
      SystemTime,
      UNIX_EPOCH,
   },
};

use phoenix_runtime::equicord::list::twin_key;
use serde_json::{
   Map,
   Value,
   json,
};

use super::{
   indexed_db,
   shim_value,
   write,
};

/// The profile folders of the Electron clients, beside Equicord's own.
/// Vesktop and Equibop keep the browser's files in one inside theirs.
const PROFILES: [&str; 6] = [
   "discord",
   "discordptb",
   "discordcanary",
   "discorddevelopment",
   "vesktop/sessionData",
   "equibop/sessionData",
];

const ORIGINS: [&str; 3] = [
   "https_discord.com_0",
   "https_ptb.discord.com_0",
   "https_canary.discord.com_0",
];

const DATABASE: &str = "VencordData";
const STORE: &str = "VencordStore";

const BOOKMARKS: &str = "ChannelTabs_bookmarks";
const TABS: &str = "ChannelTabs_openChannels_v2";
const PRESETS: &str = "PluginPresets_presets";
const AUTOCORRECT: &str = "Autocorrect_data";
const VOICE: &str = "VoiceStats_totals";
const ALIASES: &str = "emoji-aliases";
const HIDDEN: &str = "HideMedia_HiddenIds";
const NOTICES: &str = "notification-log";
const MAIN_PROFILES: &str = "ProfilePresets_v2_Main:";
const SERVER_PROFILES: &str = "ProfilePresets_v2_Server:";

/// The done list's entries for a key brought over, and for a database read.
const BROUGHT: &str = "data/";
const READ: &str = "read/";
/// Grows with the keys above, so databases read before are read for new ones.
const KEYS: u32 = 1;

/// The most notifications the log keeps, and presets the page takes.
const MAX_NOTICES: usize = 50;
const MAX_PRESETS: usize = 200;
const MAX_PRESET_NAME: usize = 80;

/// What `key` holds, for the log, or `None` for a key that is left alone:
/// this is the whole list of what is ever read.
fn holds(key: &str) -> Option<&'static str> {
   match key {
      BOOKMARKS => Some("bookmarks"),
      TABS => Some("open tabs"),
      PRESETS => Some("plugin presets"),
      AUTOCORRECT => Some("Autocorrect entries"),
      VOICE => Some("voice times"),
      ALIASES => Some("emoji aliases"),
      HIDDEN => Some("hidden media"),
      NOTICES => Some("notifications"),
      _ => {
         [MAIN_PROFILES, SERVER_PROFILES]
            .iter()
            .any(|list| key.strip_prefix(list).is_some_and(is_id))
            .then_some("profile sets")
      },
   }
}

fn is_id(text: &str) -> bool {
   (1..=20).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_digit())
}

/// Where a port keeps something.
#[derive(Clone, Debug, PartialEq)]
enum Place {
   /// A key of its storage file.
   Storage(&'static str, String),
   /// A setting of its page.
   Setting(&'static str, &'static str),
   /// A file of the plugin store's own.
   File(&'static str),
}

impl Place {
   fn path(&self, home: &Path) -> PathBuf {
      match self {
         Self::Storage(plugin, _) => home.join("storage").join(format!("{plugin}.json")),
         Self::Setting(..) => home.join("plugins.json"),
         Self::File(name) => home.join("plugin-store").join(name),
      }
   }

   /// The place's file as it is. One that is not JSON is an error, so it is
   /// never replaced.
   fn read(&self, home: &Path) -> std::io::Result<Value> {
      let bytes = match fs::read(self.path(home)) {
         Ok(bytes) => bytes,
         Err(err) if err.kind() == ErrorKind::NotFound => {
            return Ok(match self {
               Self::File(_) => json!([]),
               Self::Storage(..) | Self::Setting(..) => json!({}),
            });
         },
         Err(err) => return Err(err),
      };
      serde_json::from_slice(&bytes).map_err(|err| Error::new(ErrorKind::InvalidData, err))
   }

   fn is_empty(&self, home: &Path) -> std::io::Result<bool> {
      let file = self.read(home)?;
      let held = match self {
         Self::Storage(_, key) => file.get(key),
         Self::Setting(plugin, key) => {
            file
               .get("settings")
               .and_then(|all| all.get(plugin))
               .and_then(|own| own.get(key))
         },
         Self::File(_) => Some(&file),
      };
      Ok(held.is_none_or(is_empty))
   }

   fn write(&self, home: &Path, value: Value) -> std::io::Result<()> {
      let mut file = self.read(home)?;
      match self {
         Self::Storage(_, key) => {
            object(&mut file)?.insert(key.clone(), value);
         },
         Self::Setting(plugin, key) => {
            let settings = object(&mut file)?
               .entry("settings")
               .or_insert_with(|| json!({}));
            let own = object(settings)?
               .entry(*plugin)
               .or_insert_with(|| json!({}));
            object(own)?.insert((*key).to_owned(), value);
         },
         Self::File(_) => file = value,
      }
      let path = self.path(home);
      if let Some(dir) = path.parent() {
         fs::create_dir_all(dir)?;
      }
      write(&path, &serde_json::to_vec(&file).map_err(Error::other)?)
   }
}

fn object(value: &mut Value) -> std::io::Result<&mut Map<String, Value>> {
   value
      .as_object_mut()
      .ok_or_else(|| Error::new(ErrorKind::InvalidData, "a saved value is not an object"))
}

/// Whether nothing is lost by replacing `value`: a list a port saved before
/// anything was in it, say.
fn is_empty(value: &Value) -> bool {
   match value {
      Value::Null | Value::Bool(false) => true,
      Value::Bool(true) => false,
      Value::Number(number) => number.as_f64() == Some(0.0),
      Value::String(text) => text.trim().is_empty(),
      Value::Array(all) => all.is_empty(),
      Value::Object(all) => all.values().all(is_empty),
   }
}

/// One value for one place.
struct Fill {
   place: Place,
   /// Where the port kept the same thing before. It stays if there is any.
   older: Vec<Place>,
   value: Value,
   /// How many entries it holds.
   count: usize,
}

impl Fill {
   const fn new(place: Place, value: Value, count: usize) -> Self {
      Self {
         place,
         older: Vec::new(),
         value,
         count,
      }
   }

   /// Puts the value in its place if that is empty. Whether it did.
   fn store(self, home: &Path) -> std::io::Result<bool> {
      for place in self.older.iter().chain([&self.place]) {
         if !place.is_empty(home)? {
            return Ok(false);
         }
      }
      self.place.write(home, self.value)?;
      Ok(true)
   }
}

fn list(value: &Value) -> &[Value] {
   value.as_array().map_or(&[], Vec::as_slice)
}

fn entries(value: &Value) -> impl Iterator<Item = (&String, &Value)> {
   value.as_object().into_iter().flatten()
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
   value.get(key)?.as_str()
}

/// What `key`'s `value` comes to in the ports' own forms, without anything
/// they could not read. `plugins` are the names of those installed.
fn fills(key: &str, value: &Value, plugins: &[String]) -> Vec<Fill> {
   let all = match key {
      BOOKMARKS => bookmarks(value),
      TABS => tabs(value),
      PRESETS => vec![presets(value, plugins)],
      AUTOCORRECT => autocorrect(value),
      VOICE => vec![voice(value)],
      ALIASES => vec![aliases(value)],
      HIDDEN => vec![hidden(value)],
      NOTICES => vec![notices(value)],
      _ => profiles(key, value).into_iter().collect(),
   };
   all.into_iter().filter(|fill| fill.count > 0).collect()
}

fn profiles(key: &str, value: &Value) -> Option<Fill> {
   let (_, user) = key.split_once(':')?;
   let sets = list(value)
      .iter()
      .filter(|set| text(set, "name").is_some_and(|name| !name.trim().is_empty()))
      .cloned()
      .collect::<Vec<_>>();
   let count = sets.len();
   let mut fill = Fill::new(
      Place::Storage("profile-sets", key.to_owned()),
      Value::Array(sets),
      count,
   );
   if key.starts_with(MAIN_PROFILES) {
      fill.older = vec![Place::Storage("profile-sets", format!("presets:{user}"))];
   }
   Some(fill)
}

fn bookmarks(value: &Value) -> Vec<Fill> {
   let place = |mark: &Value| {
      Some(json!({
         "channelId": text(mark, "channelId")?,
         "guildId": text(mark, "guildId")?,
         "name": text(mark, "name").unwrap_or_default(),
      }))
   };
   entries(value)
      .filter(|(user, _)| is_id(user))
      .map(|(user, marks)| {
         let marks = list(marks)
            .iter()
            .filter_map(|mark| {
               let Some(inside) = mark.get("bookmarks") else {
                  return place(mark);
               };
               Some(json!({
                  "folder": true,
                  "name": text(mark, "name").unwrap_or_default(),
                  "iconColor": text(mark, "iconColor").unwrap_or("#000"),
                  "iconName": text(mark, "iconName"),
                  "inside": list(inside).iter().filter_map(place).collect::<Vec<_>>(),
               }))
            })
            .collect::<Vec<_>>();
         let count = marks.len();
         Fill::new(
            Place::Storage("channel-tabs", format!("bookmarks:{user}")),
            json!({ "list": marks }),
            count,
         )
      })
      .collect()
}

fn tabs(value: &Value) -> Vec<Fill> {
   entries(value)
      .filter(|(user, _)| is_id(user))
      .map(|(user, saved)| {
         let open = saved.get("openTabs").map_or(&[][..], list);
         let picked = saved.get("openTabIndex").and_then(Value::as_u64);
         let (mut tabs, mut index) = (Vec::new(), 0);
         for (tab, at) in open.iter().zip(0u64..) {
            let (Some(channel), Some(guild)) = (text(tab, "channelId"), text(tab, "guildId"))
            else {
               continue;
            };
            if picked == Some(at) {
               index = tabs.len();
            }
            let id = tab.get("id").and_then(Value::as_u64);
            tabs.push(json!({
               "id": id.and_then(|id| u32::try_from(id).ok()).unwrap_or(0),
               "guildId": guild,
               "channelId": channel,
               "compact": tab.get("compact") == Some(&Value::Bool(true)),
               "messageId": text(tab, "messageId"),
            }));
         }
         let count = tabs.len();
         Fill::new(
            Place::Storage("channel-tabs", format!("tabs:{user}")),
            json!({ "openTabs": tabs, "openTabIndex": index }),
            count,
         )
      })
      .collect()
}

/// The name of the plugin here that is Equicord's `name`, or `name` itself,
/// which the presets page then lists as missing.
fn plugin_here(name: &str, plugins: &[String]) -> String {
   let key = twin_key(name);
   let mut same = plugins.iter().filter(|plugin| twin_key(plugin) == key);
   same
      .clone()
      .find(|plugin| !plugin.starts_with("eq-"))
      .or_else(|| same.next())
      .map_or_else(|| name.to_owned(), Clone::clone)
}

/// Whether setting `key` or its `value` may be a login: those stay where
/// they are.
fn is_secret(key: &str, value: &Value) -> bool {
   const NAMES: [&str; 14] = [
      "password",
      "passphrase",
      "passwd",
      "secret",
      "token",
      "apikey",
      "accesskey",
      "privatekey",
      "credential",
      "auth",
      "cookie",
      "session",
      "webhook",
      "bearer",
   ];
   let key = key.to_lowercase().replace(['_', '-'], "");
   let keyed = key.ends_with("key") && !key.contains("hotkey") && !key.contains("shortcut");
   let looks = |text: &str| {
      text.contains("/api/webhooks/")
         || text.split_whitespace().any(|word| {
            word.len() >= 24
               && !word.contains("://")
               && word.bytes().any(|byte| byte.is_ascii_alphabetic())
               && word.bytes().any(|byte| byte.is_ascii_digit())
               && word
                  .bytes()
                  .all(|byte| byte.is_ascii_alphanumeric() || b"_-.+/=:".contains(&byte))
         })
   };
   let words = match value {
      Value::String(text) => looks(text),
      Value::Array(all) => all.iter().filter_map(Value::as_str).any(looks),
      _ => return false,
   };
   words || keyed || NAMES.iter().any(|name| key.contains(name))
}

fn presets(value: &Value, plugins: &[String]) -> Fill {
   let mut names = BTreeSet::new();
   let mut kept = Vec::new();
   for preset in list(value) {
      let name = text(preset, "name")
         .unwrap_or_default()
         .replace(char::is_control, " ")
         .trim()
         .chars()
         .take(MAX_PRESET_NAME)
         .collect::<String>()
         .trim_end()
         .to_owned();
      let Some(enabled) = preset.get("enabled").and_then(Value::as_array) else {
         continue;
      };
      if name.is_empty() || kept.len() == MAX_PRESETS || !names.insert(name.to_ascii_lowercase()) {
         continue;
      }
      let settings = entries(preset.get("settings").unwrap_or(&Value::Null))
         .map(|(plugin, values)| {
            let values = entries(values)
               .filter(|(key, value)| !is_secret(key, value))
               .filter_map(|(key, value)| Some((key.clone(), shim_value(value)?)))
               .collect::<Map<_, _>>();
            (plugin_here(plugin, plugins), Value::Object(values))
         })
         .collect::<Map<_, _>>();
      kept.push(json!({
         "name": name,
         "plugins": enabled
            .iter()
            .filter_map(Value::as_str)
            .map(|plugin| plugin_here(plugin, plugins))
            .collect::<BTreeSet<_>>(),
         "settings": settings,
         "created": preset.get("created").and_then(Value::as_u64).unwrap_or(0) / 1000,
      }));
   }
   let count = kept.len();
   Fill::new(Place::File("presets.json"), Value::Array(kept), count)
}

/// `all`'s words and how often each was counted, without counts that are
/// none.
fn counts(all: Option<&Value>) -> Map<String, Value> {
   entries(all.unwrap_or(&Value::Null))
      .filter_map(|(word, count)| {
         let count = u32::try_from(count.as_u64()?)
            .ok()
            .filter(|count| *count > 0)?;
         Some((word.clone(), Value::from(count)))
      })
      .collect()
}

fn autocorrect(value: &Value) -> Vec<Fill> {
   const PLUGIN: &str = "autocorrect";
   let lines = |key: &str| {
      value
         .get(key)
         .map_or(&[][..], list)
         .iter()
         .filter_map(Value::as_str)
         .filter(|word| !word.trim().is_empty() && !word.contains(char::is_control))
         .collect::<Vec<_>>()
   };
   let (words, blocked) = (lines("words"), lines("blocked"));
   let learned = value.get("learned");
   let learned = ["unigrams", "bigrams"].map(|kind| counts(learned.and_then(|all| all.get(kind))));
   let learned_count = learned.iter().map(Map::len).sum();
   let [unigrams, bigrams] = learned;
   let reverts = value
      .get("reverts")
      .map_or(&[][..], list)
      .iter()
      .filter_map(|revert| {
         let (typed, fixed) = revert.get(0)?.as_str()?.split_once('\0')?;
         let count = u32::try_from(revert.get(1)?.as_u64()?).ok()?;
         (!typed.contains(char::is_control) && !fixed.contains(char::is_control))
            .then(|| format!("{typed}\t{fixed}\t{count}"))
      })
      .collect::<Vec<_>>();
   let fixed = value.get("fixed").and_then(Value::as_u64).unwrap_or(0);
   let storage = |key: &str| Place::Storage(PLUGIN, key.to_owned());
   vec![
      Fill::new(
         Place::Setting(PLUGIN, "dictionary"),
         Value::from(words.join("\n")),
         words.len(),
      ),
      Fill::new(
         Place::Setting(PLUGIN, "neverSuggest"),
         Value::from(blocked.join("\n")),
         blocked.len(),
      ),
      Fill::new(
         storage("learned"),
         json!({ "unigrams": unigrams, "bigrams": bigrams }),
         learned_count,
      ),
      Fill::new(
         storage("reverts"),
         Value::from(reverts.join("\n")),
         reverts.len(),
      ),
      Fill::new(storage("fixed"), Value::from(fixed), usize::from(fixed > 0)),
   ]
}

fn voice(value: &Value) -> Fill {
   let totals = entries(value)
      .filter(|(user, seconds)| is_id(user) && seconds.as_u64().is_some_and(|all| all > 0))
      .map(|(user, seconds)| (user.clone(), seconds.clone()))
      .collect::<Map<_, _>>();
   let count = totals.len();
   Fill::new(
      Place::Storage("voice-stats", VOICE.to_owned()),
      Value::Object(totals),
      count,
   )
}

fn aliases(value: &Value) -> Fill {
   const PLUGIN: &str = "favorite-emoji-first";
   let all = entries(value)
      .filter(|(alias, _)| {
         (2..=32).contains(&alias.len())
            && alias
               .bytes()
               .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'_'))
      })
      .filter_map(|(alias, emoji)| {
         let id = match text(emoji, "kind")? {
            "custom" => Some(text(emoji, "id").filter(|id| is_id(id))?),
            "unicode" => None,
            _ => return None,
         };
         Some(json!({
            "alias": alias,
            "id": id,
            "name": text(emoji, "name").filter(|name| !name.is_empty())?,
            "surrogates": text(emoji, "surrogates"),
            "animated": emoji.get("animated") == Some(&Value::Bool(true)),
         }))
      })
      .collect::<Vec<_>>();
   let count = all.len();
   Fill {
      older: vec![Place::Setting(PLUGIN, "aliases")],
      ..Fill::new(
         Place::Storage(PLUGIN, ALIASES.to_owned()),
         Value::Array(all),
         count,
      )
   }
}

fn hidden(value: &Value) -> Fill {
   const PLUGIN: &str = "hide-media";
   let all = list(value)
      .iter()
      .filter_map(Value::as_str)
      .filter(|id| is_id(id))
      .map(|id| json!({ "id": id, "choice": "hide", "forwarded": [] }))
      .collect::<Vec<_>>();
   let count = all.len();
   Fill {
      older: ["messages", "shown", "hidden"]
         .map(|key| Place::Storage(PLUGIN, key.to_owned()))
         .into(),
      ..Fill::new(
         Place::Storage(PLUGIN, "records".to_owned()),
         Value::Array(all),
         count,
      )
   }
}

/// The log's entries, whose ids here are the times they came at.
fn notices(value: &Value) -> Fill {
   let mut last = u64::MAX;
   let kept = list(value)
      .iter()
      .filter_map(|notice| {
         let at = notice.get("timestamp")?.as_u64()?;
         let (title, body) = (text(notice, "title")?, text(notice, "body")?);
         let icon = text(notice, "icon").filter(|icon| icon.starts_with("https://"));
         // The newest is first, and no two may share an id.
         last = at.min(last.checked_sub(1)?);
         Some(json!({ "id": last, "at": at, "title": title, "body": body, "icon": icon }))
      })
      .take(MAX_NOTICES)
      .collect::<Vec<_>>();
   let count = kept.len();
   Fill::new(
      Place::File("notification-log.json"),
      Value::Array(kept),
      count,
   )
}

/// The database of one Electron client.
struct Source {
   /// Which one, as the done list names it.
   name:  String,
   dir:   PathBuf,
   /// Changes with its files.
   stamp: String,
   used:  SystemTime,
}

impl Source {
   fn mark(&self) -> String {
      format!("{READ}{}@{KEYS}:{}", self.name, self.stamp)
   }
}

/// The databases of the clients in `base`, the one used last first.
fn sources(base: &Path) -> Vec<Source> {
   let mut found = Vec::new();
   for profile in PROFILES {
      for origin in ORIGINS {
         let dir = profile
            .split('/')
            .fold(base.to_owned(), |dir, part| dir.join(part))
            .join("IndexedDB")
            .join(format!("{origin}.indexeddb.leveldb"));
         let Ok(files) = fs::read_dir(&dir) else {
            continue;
         };
         let (mut used, mut size, mut count) = (UNIX_EPOCH, 0u64, 0usize);
         for file in files.flatten() {
            // Its owner writes these on every start, whatever was changed.
            if matches!(file.file_name().to_str(), Some("LOCK" | "LOG" | "LOG.old")) {
               continue;
            }
            let Ok(about) = file.metadata() else {
               continue;
            };
            used = used.max(about.modified().unwrap_or(UNIX_EPOCH));
            size += about.len();
            count += 1;
         }
         let at = used
            .duration_since(UNIX_EPOCH)
            .map_or(0, |at| at.as_millis());
         found.push(Source {
            name: format!("{profile}/{origin}"),
            dir,
            stamp: format!("{at}-{size}-{count}"),
            used,
         });
      }
   }
   found.sort_by_key(|source| std::cmp::Reverse(source.used));
   found
}

/// The names of the plugins installed in `home`.
fn installed(home: &Path) -> Vec<String> {
   let Ok(files) = fs::read_dir(home.join("plugins")) else {
      return Vec::new();
   };
   let mut names = files
      .flatten()
      .filter_map(|file| {
         let path = file.path();
         path
            .extension()
            .filter(|kind| *kind == "wasm" || *kind == "js")
            .and_then(|_| path.file_stem()?.to_str().map(str::to_owned))
      })
      .collect::<Vec<_>>();
   names.sort();
   names
}

/// Brings over what is not in `done` yet from the clients on this PC.
/// `settings` is Equicord's `settings.json`, if there is one.
pub fn run(home: &Path, settings: Option<&Value>, done: &mut BTreeSet<String>) {
   if let Some(base) =
      phoenix_themes::equicord::equicord_dir().and_then(|dir| dir.parent().map(Path::to_path_buf))
   {
      bring(home, &base, settings, done);
   }
}

fn bring(home: &Path, base: &Path, settings: Option<&Value>, done: &mut BTreeSet<String>) {
   let plugins = installed(home);
   let is_set_up = home.join("plugins.json").is_file();
   // Presets need the names of the plugins here, and settings wait for the
   // first start to choose what is on.
   let waits = |key: &str| key == PRESETS && plugins.is_empty() || key == AUTOCORRECT && !is_set_up;
   let mut brought = BTreeMap::<&str, usize>::new();
   let (mut finished, mut failed) = (BTreeSet::new(), BTreeSet::new());
   let mut take = |key: &str, value: &Value| {
      let Some(what) = holds(key) else {
         return true;
      };
      let mut stored = true;
      for fill in fills(key, value, &plugins) {
         let count = fill.count;
         match fill.store(home) {
            Ok(true) => *brought.entry(what).or_default() += count,
            Ok(false) => {},
            Err(err) => {
               log::warn!("equicord import: saving {what}: {err}");
               stored = false;
               continue;
            },
         }
         finished.insert(format!("{BROUGHT}{key}"));
      }
      if !stored {
         failed.insert(format!("{BROUGHT}{key}"));
      }
      stored
   };
   // Channel Tabs moved its bookmarks to its settings, and only looks at the
   // old ones while there are none.
   let moved = settings
      .and_then(|settings| {
         settings
            .get("plugins")?
            .get("ChannelTabs")?
            .get("bookmarks")
      })
      .filter(|bookmarks| bookmarks.as_object().is_some_and(|all| !all.is_empty()));
   if let Some(bookmarks) = moved
      && !done.contains(&format!("{BROUGHT}{BOOKMARKS}"))
   {
      take(BOOKMARKS, bookmarks);
   }
   for source in sources(base) {
      let mark = source.mark();
      if done.contains(&mark) {
         continue;
      }
      let wanted = |key: &str| {
         holds(key).is_some()
            && !waits(key)
            && (key != BOOKMARKS || moved.is_none())
            && !done.contains(&format!("{BROUGHT}{key}"))
      };
      let found = match indexed_db::read(&source.dir, DATABASE, STORE, &wanted) {
         Ok(found) => found,
         Err(err) => {
            log::warn!("equicord import: {}: {err:?}", source.name);
            continue;
         },
      };
      if found.skipped > 0 {
         log::warn!(
            "equicord import: {}: {} entries can't be read",
            source.name,
            found.skipped
         );
      }
      // A file that comes back later leaves the database's own files alone.
      let mut stored = !waits(PRESETS) && !waits(AUTOCORRECT) && found.missing == 0;
      for (key, value) in &found.values {
         stored &= take(key, value);
      }
      if stored {
         let known = format!("{READ}{}@", source.name);
         done.retain(|entry| !entry.starts_with(&known));
         done.insert(mark);
      }
   }
   for (what, count) in brought {
      log::info!("equicord import: brought {count} {what} over from Equicord");
   }
   // Another client can hold only the part of a key that is saved already.
   done.extend(finished.into_iter().filter(|key| !failed.contains(key)));
}

#[cfg(test)]
mod tests {
   use super::{
      super::fixture::{
         self,
         Folder,
         Js,
         Kept,
      },
      *,
   };

   const ME: &str = "80351110224678912";

   fn saved(home: &Path, file: &str) -> Value {
      serde_json::from_slice(&fs::read(home.join(file)).unwrap()).unwrap()
   }

   fn set_up(folder: &Folder) -> (PathBuf, PathBuf) {
      let (home, base) = (folder.0.join("home"), folder.0.join("base"));
      fs::create_dir_all(home.join("plugins")).unwrap();
      for name in [
         "message-logger.wasm",
         "eq-ClearURLs.js",
         "clear-urls.wasm",
         "eq-pingNotifications.js",
      ] {
         fs::write(home.join("plugins").join(name), "").unwrap();
      }
      fs::write(
         home.join("plugins.json"),
         r#"{"enabled":["autocorrect"],"settings":{"autocorrect":{"dictionary":"","neverSuggest":"mine"}}}"#,
      )
      .unwrap();
      (home, base)
   }

   #[expect(clippy::too_many_lines, reason = "one entry of every kind")]
   fn everything() -> Vec<(String, Value, Kept)> {
      let picture = format!("data:image/png;base64,{}", "A".repeat(90_000));
      vec![
         (
            format!("{MAIN_PROFILES}{ME}"),
            json!([
               {"name": "Day", "timestamp": 1_735_000_000_000_i64, "bio": "hi \u{1F44B}",
                "avatarDataUrl": picture, "themeColors": [1, 2], "customStatus": null},
               {"timestamp": 5},
            ]),
            Kept::PackedFile,
         ),
         (format!("{SERVER_PROFILES}{ME}"), json!([]), Kept::Table),
         (
            BOOKMARKS.to_owned(),
            json!({ME: [
               {"channelId": "11", "guildId": "@me", "name": "A friend"},
               {"name": "Work", "iconColor": "#ff0000", "bookmarks": [
                  {"channelId": "12", "guildId": "13", "name": "general"}, {"name": "broken"}]},
            ]}),
            Kept::Table,
         ),
         (
            TABS.to_owned(),
            json!({ME: {"openTabIndex": 2, "openTabs": [
               {"id": 4, "guildId": "13", "channelId": "12", "compact": true},
               {"id": 5},
               {"id": 6, "guildId": "@me", "channelId": "11", "compact": false, "messageId": "14"},
            ]}}),
            Kept::Log,
         ),
         (
            PRESETS.to_owned(),
            json!([
               {"id": "x", "name": " Quiet ", "created": 1_735_000_000_123_i64, "bd": null,
                "enabled": ["MessageLogger", "ClearURLs", "Unknown"],
                "settings": {
                   "MessageLogger": {"deleteStyle": "text", "limit": 5, "odd": {"a": 1}},
                   "Translate": {"deeplApiKey": "abc", "note": "made-up-login-1-of-a-test", "on": true}}},
               {"id": "y", "name": "quiet", "enabled": []},
            ]),
            Kept::Table,
         ),
         (
            AUTOCORRECT.to_owned(),
            json!({
               "words": ["Pops", "caf\u{e9}"], "blocked": ["teh"], "synced": ["Pops"], "fixed": 12,
               "learned": {"unigrams": {"hello": 3, "bad": 0}, "bigrams": {"hello there": 2}},
               "reverts": [["teh\u{0}the", 2], ["broken", 1]],
            }),
            Kept::Table,
         ),
         (
            VOICE.to_owned(),
            json!({ME: 75, "x": 1, "12": 0}),
            Kept::Table,
         ),
         (
            ALIASES.to_owned(),
            json!({
               "lol": {"kind": "unicode", "name": "joy", "surrogates": "\u{1F602}"},
               "cat": {"kind": "custom", "id": "15", "name": "catjam", "animated": true},
               "Bad": {"kind": "unicode", "name": "joy"},
               "nope": {"kind": "custom", "name": "joy"},
            }),
            Kept::Table,
         ),
         (HIDDEN.to_owned(), json!(["16", 17, "x"]), Kept::Table),
         (
            NOTICES.to_owned(),
            json!([
               {"id": "uuid", "timestamp": 2000, "title": "New", "body": "b", "icon": "https://a/b.png"},
               {"id": "uuid", "timestamp": 2000, "title": "Old", "body": "c", "icon": "blob:x", "color": "red"},
               {"id": "uuid", "timestamp": 1000, "body": "no title"},
            ]),
            Kept::Table,
         ),
         (
            "Vencord_cloudSecret".to_owned(),
            json!({"a": "hush-hush"}),
            Kept::Table,
         ),
         (
            "Vencord_cloudManifest".to_owned(),
            json!("hush-hush"),
            Kept::Table,
         ),
         (
            "rdb-auth".to_owned(),
            json!({"token": "hush-hush"}),
            Kept::Table,
         ),
         (
            "ThemeLibrary_uniqueToken".to_owned(),
            json!("hush-hush"),
            Kept::Log,
         ),
         (
            format!("{MAIN_PROFILES}hush-hush"),
            json!([{"name": "hush-hush"}]),
            Kept::Table,
         ),
      ]
   }

   fn client(base: &Path, profile: &str, all: &[(String, Value, Kept)]) -> PathBuf {
      let all = all
         .iter()
         .map(|(key, value, kept)| (key.as_str(), Js::from(value), *kept))
         .collect::<Vec<_>>();
      fixture::browser(&base.join(profile), ORIGINS[0], &all)
   }

   #[test]
   fn everything_lands_where_its_port_keeps_it() {
      let folder = Folder::new("data-all");
      let (home, base) = set_up(&folder);
      client(&base, "discordptb", &everything());
      let mut done = BTreeSet::new();
      bring(&home, &base, None, &mut done);

      let main = format!("{MAIN_PROFILES}{ME}");
      let sets = saved(&home, "storage/profile-sets.json");
      assert_eq!(sets[&main].as_array().unwrap().len(), 1);
      assert_eq!(sets[&main][0]["bio"], "hi \u{1F44B}");
      assert_eq!(
         sets[&main][0]["avatarDataUrl"].as_str().unwrap().len(),
         90_022
      );
      assert_eq!(sets.as_object().unwrap().len(), 1);
      let channels = saved(&home, "storage/channel-tabs.json");
      assert_eq!(
         channels[format!("bookmarks:{ME}")],
         json!({"list": [
            {"channelId": "11", "guildId": "@me", "name": "A friend"},
            {"folder": true, "name": "Work", "iconColor": "#ff0000", "iconName": null,
             "inside": [{"channelId": "12", "guildId": "13", "name": "general"}]},
         ]})
      );
      assert_eq!(
         channels[format!("tabs:{ME}")],
         json!({"openTabIndex": 1, "openTabs": [
            {"id": 4, "guildId": "13", "channelId": "12", "compact": true, "messageId": null},
            {"id": 6, "guildId": "@me", "channelId": "11", "compact": false, "messageId": "14"},
         ]})
      );
      let presets = saved(&home, "plugin-store/presets.json");
      assert_eq!(
         presets,
         json!([{
            "name": "Quiet", "created": 1_735_000_000,
            "plugins": ["Unknown", "clear-urls", "message-logger"],
            "settings": {"message-logger": {"deleteStyle": "text", "limit": 5.0}, "Translate": {"on": true}},
         }])
      );
      assert_eq!(crate::plugin_store::presets_in(&presets), Some(1));
      let words = saved(&home, "storage/autocorrect.json");
      assert_eq!(
         words,
         json!({
            "learned": {"unigrams": {"hello": 3}, "bigrams": {"hello there": 2}},
            "reverts": "teh\tthe\t2", "fixed": 12,
         })
      );
      let settings = saved(&home, "plugins.json");
      assert_eq!(settings["enabled"], json!(["autocorrect"]));
      assert_eq!(
         settings["settings"]["autocorrect"],
         json!({"dictionary": "Pops\ncaf\u{e9}", "neverSuggest": "mine"})
      );
      assert_eq!(
         saved(&home, "storage/voice-stats.json"),
         json!({VOICE: {ME: 75}})
      );
      assert_eq!(
         saved(&home, "storage/favorite-emoji-first.json"),
         json!({ALIASES: [
            {"alias": "cat", "id": "15", "name": "catjam", "surrogates": null, "animated": true},
            {"alias": "lol", "id": null, "name": "joy", "surrogates": "\u{1F602}", "animated": false},
         ]})
      );
      assert_eq!(
         saved(&home, "storage/hide-media.json"),
         json!({"records": [{"id": "16", "choice": "hide", "forwarded": []}]})
      );
      let notices = saved(&home, "plugin-store/notification-log.json");
      assert_eq!(
         notices,
         json!([
            {"id": 2000, "at": 2000, "title": "New", "body": "b", "icon": "https://a/b.png"},
            {"id": 1999, "at": 2000, "title": "Old", "body": "c", "icon": null},
         ])
      );
      assert_eq!(crate::notice_log::notices_in(&notices), Some(2));

      // Nothing outside the list is anywhere, not even its name.
      let mut all = done.iter().cloned().collect::<String>();
      for dir in ["", "storage", "plugin-store"] {
         for file in fs::read_dir(home.join(dir)).unwrap().flatten() {
            all += &String::from_utf8_lossy(&fs::read(file.path()).unwrap_or_default());
         }
      }
      for secret in ["hush", "cloud", "rdb", "ThemeLibrary", "made-up", "deepl"] {
         assert!(!all.contains(secret), "{secret}");
      }
   }

   #[test]
   fn what_is_there_stays_and_nothing_comes_twice() {
      let folder = Folder::new("data-keep");
      let (home, base) = set_up(&folder);
      client(&base, "discord", &everything());
      fs::create_dir_all(home.join("storage")).unwrap();
      let write = |name: &str, value: &Value| {
         fs::write(home.join("storage").join(name), value.to_string()).unwrap();
      };
      let voice = json!({VOICE: {"99": 1}});
      write("voice-stats.json", &voice);
      // Saved by a version that kept them under another key.
      let sets = json!({format!("presets:{ME}"): [{"name": "Mine"}]});
      write("profile-sets.json", &sets);
      // One that is only empty, and one that is damaged.
      write("favorite-emoji-first.json", &json!({ALIASES: []}));
      fs::write(home.join("storage/hide-media.json"), "{broken").unwrap();
      let mut done = BTreeSet::new();
      bring(&home, &base, None, &mut done);
      assert_eq!(saved(&home, "storage/voice-stats.json"), voice);
      assert_eq!(saved(&home, "storage/profile-sets.json"), sets);
      assert_eq!(
         saved(&home, "storage/favorite-emoji-first.json")[ALIASES]
            .as_array()
            .unwrap()
            .len(),
         2
      );
      assert_eq!(
         fs::read_to_string(home.join("storage/hide-media.json")).unwrap(),
         "{broken"
      );
      assert!(done.contains(&format!("{BROUGHT}{VOICE}")));
      assert!(!done.contains(&format!("{BROUGHT}{HIDDEN}")));

      // Cleared since, so it stays cleared, while what failed is tried again.
      write("favorite-emoji-first.json", &json!({}));
      write("hide-media.json", &json!({}));
      bring(&home, &base, None, &mut done);
      assert_eq!(saved(&home, "storage/favorite-emoji-first.json"), json!({}));
      assert!(done.contains(&format!("{BROUGHT}{HIDDEN}")));
      assert_eq!(
         done.iter().filter(|entry| entry.starts_with(READ)).count(),
         1
      );

      // Without the list, whatever is empty is offered again.
      done.clear();
      bring(&home, &base, None, &mut done);
      assert_ne!(saved(&home, "storage/favorite-emoji-first.json"), json!({}));
      assert_eq!(saved(&home, "storage/voice-stats.json"), voice);
   }

   #[test]
   fn the_client_used_last_comes_first() {
      let folder = Folder::new("data-two");
      let (home, base) = set_up(&folder);
      let voice = |seconds: u32| (VOICE.to_owned(), json!({ME: seconds}), Kept::Table);
      let marks = |user: &str| {
         (
            BOOKMARKS.to_owned(),
            json!({user: [{"channelId": "1", "guildId": "2", "name": user}]}),
            Kept::Table,
         )
      };
      let old = client(&base, "discord", &[voice(1), marks("11"), marks("12")]);
      client(&base, "vesktop/sessionData", &[voice(2), marks("12")]);
      let before = SystemTime::now() - std::time::Duration::from_mins(150);
      for file in fs::read_dir(old).unwrap().flatten() {
         fs::File::options()
            .write(true)
            .open(file.path())
            .and_then(|file| file.set_modified(before))
            .unwrap();
      }
      let mut done = BTreeSet::new();
      bring(&home, &base, None, &mut done);
      assert_eq!(saved(&home, "storage/voice-stats.json")[VOICE][ME], 2);
      assert_eq!(
         done.iter().filter(|entry| entry.starts_with(READ)).count(),
         2
      );
   }

   #[test]
   fn a_part_that_failed_is_tried_again_whatever_another_client_has() {
      let folder = Folder::new("data-part");
      let (home, base) = set_up(&folder);
      let whole = json!({"words": ["Pops"], "fixed": 12});
      let old = client(&base, "discord", &[(
         AUTOCORRECT.to_owned(),
         json!({"fixed": 3}),
         Kept::Table,
      )]);
      client(&base, "vesktop/sessionData", &[(
         AUTOCORRECT.to_owned(),
         whole,
         Kept::Table,
      )]);
      let before = SystemTime::now() - std::time::Duration::from_mins(150);
      for file in fs::read_dir(old).unwrap().flatten() {
         fs::File::options()
            .write(true)
            .open(file.path())
            .and_then(|file| file.set_modified(before))
            .unwrap();
      }
      fs::write(home.join("plugins.json"), "{broken").unwrap();
      let mut done = BTreeSet::new();
      bring(&home, &base, None, &mut done);
      assert_eq!(saved(&home, "storage/autocorrect.json")["fixed"], 12);
      assert!(!done.contains(&format!("{BROUGHT}{AUTOCORRECT}")));

      fs::write(home.join("plugins.json"), "{}").unwrap();
      bring(&home, &base, None, &mut done);
      assert_eq!(
         saved(&home, "plugins.json")["settings"]["autocorrect"]["dictionary"],
         "Pops"
      );
      assert!(done.contains(&format!("{BROUGHT}{AUTOCORRECT}")));
   }

   #[test]
   fn a_value_whose_file_was_away_comes_later() {
      let folder = Folder::new("data-away");
      let (home, base) = set_up(&folder);
      let dir = client(&base, "discord", &[
         (VOICE.to_owned(), json!({ME: 75}), Kept::File),
         (HIDDEN.to_owned(), json!(["16"]), Kept::Table),
      ]);
      let (files, away) = (dir.with_extension("blob"), folder.0.join("away"));
      fs::rename(&files, &away).unwrap();
      let mut done = BTreeSet::new();
      bring(&home, &base, None, &mut done);
      assert!(home.join("storage/hide-media.json").exists());
      assert!(!home.join("storage/voice-stats.json").exists());

      fs::rename(&away, &files).unwrap();
      bring(&home, &base, None, &mut done);
      assert_eq!(saved(&home, "storage/voice-stats.json")[VOICE][ME], 75);
      assert!(done.iter().any(|entry| entry.starts_with(READ)));
   }

   #[test]
   fn bookmarks_in_the_settings_win_over_the_old_ones() {
      let folder = Folder::new("data-marks");
      let (home, base) = set_up(&folder);
      client(&base, "discord", &everything());
      let settings = json!({"plugins": {"ChannelTabs": {"bookmarks": {
         "21": [{"channelId": "1", "guildId": "2", "name": "newer"}],
      }}}});
      let mut done = BTreeSet::new();
      bring(&home, &base, Some(&settings), &mut done);
      let channels = saved(&home, "storage/channel-tabs.json");
      assert_eq!(channels["bookmarks:21"]["list"][0]["name"], "newer");
      assert!(channels.get(format!("bookmarks:{ME}")).is_none());
      assert!(channels.get(format!("tabs:{ME}")).is_some());
   }

   #[test]
   fn waits_for_the_first_start_and_survives_damage() {
      let folder = Folder::new("data-first");
      let (home, base) = (folder.0.join("home"), folder.0.join("base"));
      fs::create_dir_all(&home).unwrap();
      let dir = client(&base, "discordcanary", &everything());
      let mut done = BTreeSet::new();
      bring(&home, &base, None, &mut done);
      assert!(!home.join("plugins.json").exists());
      assert!(!home.join("plugin-store/presets.json").exists());
      assert!(home.join("storage/voice-stats.json").exists());
      fs::create_dir_all(home.join("plugins")).unwrap();
      fs::write(home.join("plugins/message-logger.wasm"), "").unwrap();
      fs::write(home.join("plugins.json"), "{}").unwrap();
      bring(&home, &base, None, &mut done);
      assert_eq!(
         saved(&home, "plugin-store/presets.json")[0]["name"],
         "Quiet"
      );
      assert_eq!(saved(&home, "storage/autocorrect.json")["fixed"], 12);
      assert_eq!(
         saved(&home, "plugins.json")["settings"]["autocorrect"]["neverSuggest"],
         "teh"
      );

      fs::write(dir.join("000006.ldb"), "nonsense").unwrap();
      let (mut again, other) = (BTreeSet::new(), folder.0.join("other"));
      bring(&other, &base, None, &mut again);
      assert!(again.is_empty() && !other.exists());
   }

   #[test]
   fn emptiness_of_what_the_ports_save() {
      for nothing in [
         json!(null),
         json!(""),
         json!([]),
         json!({"list": []}),
         json!(0),
      ] {
         assert!(is_empty(&nothing), "{nothing}");
      }
      for some in [
         json!("a"),
         json!([0]),
         json!({"openTabs": [{}], "openTabIndex": 0}),
         json!(3),
      ] {
         assert!(!is_empty(&some), "{some}");
      }
   }
}
