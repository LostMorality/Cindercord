// SPDX-License-Identifier: GPL-3.0-or-later
//! The parts of the Equicord installer that need no Discord.
//!
//! They read Equibored's `plugins.json`, the desktop status table
//! (`assets/equicord/compat.json`, made by `equicord/tools/compat.mjs` from
//! the port plan's `plugins.tsv`), jsDelivr's answers and a built plugin's
//! header, and join, name and search them.
//!
//! Nothing here touches the engine, the network or the disk.

use std::collections::{
   HashMap,
   HashSet,
};

use serde::Deserialize;

use crate::permissions::Permission;

/// Entries past this many are not read.
pub const MAX_ENTRIES: usize = 1000;
/// The filtered file list handed to the builder.
pub const MAX_FILES_TEXT: usize = 1 << 20;
const MAX_NAME: usize = 60;
const MAX_DESCRIPTION: usize = 300;
const MAX_AUTHOR: usize = 40;
const MAX_TERMS: usize = 20;
/// Characters of the description or reason a card shows.
pub const SUBTITLE_CHARS: usize = 140;
/// Characters of the description a card shows when a reason follows it.
pub const SUBTITLE_DESCRIPTION_CHARS: usize = 90;
/// Source files the builder can use. `.txt` and `.html` are only read as
/// text, through Equicord's `file://` imports.
const EXTENSIONS: [&str; 9] = [
   ".ts", ".tsx", ".js", ".jsx", ".json", ".css", ".scss", ".txt", ".html",
];
/// Outside `src/`, the release's const enums (`@vencord/discord-types/enums`):
/// esbuild inlines their values, so the builder links them as real source.
const ENUMS: &str = "packages/discord-types/enums/";
/// Equibored targets made for another Discord app: Electron, the browser or
/// Vesktop/Equibop. Without a row in the table they count as unavailable.
const OTHER_APPS: [&str; 5] = ["discordDesktop", "vesktop", "equibop", "browser", "web"];

/// How well a plugin works on desktop Cindercord, as its badge says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Status {
   /// Runs through the translator as it is.
   Full,
   /// Runs, with some of it missing on desktop.
   Partial,
   /// Not in the status table: a plugin newer than the table.
   Untested,
   /// Known not to work through the translator, with the reason.
   Unavailable,
}

impl Status {
   /// The badge, at most 21 characters.
   #[must_use]
   pub const fn label(self) -> &'static str {
      match self {
         Self::Full => "Full",
         Self::Partial => "Partial",
         Self::Untested => "Untested",
         Self::Unavailable => "Unavailable",
      }
   }

   /// Whether one press installs it.
   #[must_use]
   pub const fn tested(self) -> bool {
      matches!(self, Self::Full | Self::Partial)
   }

   /// Whether the page offers to install it at all.
   #[must_use]
   pub const fn installable(self) -> bool {
      !matches!(self, Self::Unavailable)
   }

   /// Best first, for sorting.
   #[must_use]
   pub const fn order(self) -> u8 {
      match self {
         Self::Full => 0,
         Self::Partial => 1,
         Self::Untested => 2,
         Self::Unavailable => 3,
      }
   }
}

/// One Equicord plugin the page lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
   /// Equicord's name for it, like `ClearURLs`.
   pub name:        String,
   pub description: String,
   pub authors:     Vec<String>,
   /// Equibored's `filePath`: a folder or a single `.ts(x)` file under `src/`.
   pub file_path:   String,
   pub status:      Status,
   /// Why it has that status, from the table.
   pub reason:      Option<String>,
   /// The plugin it installs as, like `eq-clearURLs`.
   pub plugin:      String,
   /// A plugin Equicord always runs, so it is never switched on by the user.
   pub required:    bool,
   /// Lowercase name, description, tags, search terms and authors.
   hay:             String,
}

impl Entry {
   /// Whether every word of `query` is in the entry's name, description,
   /// tags, search terms or authors, ignoring case. An empty query matches.
   #[must_use]
   pub fn matches(&self, query: &str) -> bool {
      query
         .to_lowercase()
         .split_whitespace()
         .all(|word| self.hay.contains(word))
   }

   /// How well the entry's name matches `query`, best first: 0 when the name
   /// starts with it, 1 when the name holds it, 2 otherwise.
   #[must_use]
   pub fn rank(&self, query: &str) -> u8 {
      let query = query.trim().to_lowercase();
      let name = self.name.to_lowercase();
      if name.starts_with(&query) {
         0
      } else if name.contains(&query) {
         1
      } else {
         2
      }
   }

   /// `by <first author> · <description> · <reason>`: the description, then
   /// for a plugin that partly works or is unavailable the table's reason
   /// (when it gives one), so the card says both what the plugin does and
   /// what is wrong with it. The description is cut to
   /// [`SUBTITLE_DESCRIPTION_CHARS`] when a reason follows, else to
   /// [`SUBTITLE_CHARS`]; the reason to [`SUBTITLE_CHARS`].
   #[must_use]
   pub fn subtitle(&self) -> String {
      let reason = matches!(self.status, Status::Partial | Status::Unavailable)
         .then_some(self.reason.as_deref())
         .flatten()
         .map(str::trim)
         .filter(|reason| !reason.is_empty());
      let description = self.description.trim();
      let mut parts = Vec::new();
      if let Some(author) = self.authors.first() {
         parts.push(format!("by {author}"));
      }
      if !description.is_empty() {
         let max = if reason.is_some() {
            SUBTITLE_DESCRIPTION_CHARS
         } else {
            SUBTITLE_CHARS
         };
         parts.push(cut(description, max));
      }
      if let Some(reason) = reason {
         parts.push(cut(reason, SUBTITLE_CHARS));
      }
      parts.join(" · ")
   }
}

/// What two plugin names have in common when they are the same plugin from
/// different lists: lowercase, without `eq-`, `-`, `_` and spaces.
#[must_use]
pub fn twin_key(name: &str) -> String {
   let name = name.trim();
   name
      .strip_prefix("eq-")
      .unwrap_or(name)
      .chars()
      .filter(|char| *char != '-' && *char != '_' && !char.is_whitespace())
      .flat_map(char::to_lowercase)
      .collect()
}

/// Whether `a` and `b` are the same plugin from different lists (a bundled
/// `clear-urls` and a translated `eq-clearURLs`, say): other names, same
/// [`twin_key`].
#[must_use]
pub fn is_twin(a: &str, b: &str) -> bool {
   a != b && !twin_key(a).is_empty() && twin_key(a) == twin_key(b)
}

/// Why an install takes a second press, or `None` when one press installs.
#[must_use]
pub fn confirm_hint(
   clash: Option<&str>,
   twin: Option<&str>,
   failed: Option<&str>,
   status: Status,
) -> Option<String> {
   let mut parts = Vec::new();
   if let Some(clash) = clash {
      parts.push(format!("Another plugin is called {clash}. This replaces it."));
   }
   if let Some(twin) = twin {
      parts.push(format!("You have it already as {twin}."));
   }
   match failed {
      Some("renamed") => parts.push("You had an old copy of it.".to_owned()),
      Some("hang") => parts.push("It froze last time.".to_owned()),
      Some("too-big") => parts.push("It was too big last time.".to_owned()),
      Some(_) => parts.push("It didn't work last time.".to_owned()),
      None if !status.tested() => parts.push("Not tested on desktop yet.".to_owned()),
      None => {},
   }
   if parts.is_empty() {
      return None;
   }
   parts.push("Press again to go ahead.".to_owned());
   Some(parts.join(" "))
}

/// What a right lets a plugin do, in plain words.
#[must_use]
pub const fn right_words(right: Permission) -> &'static str {
   match right {
      Permission::Gateway => "see your messages and events",
      Permission::Rewrite => "change events before Discord shows them",
      Permission::DiscordRead => "read your Discord data",
      Permission::DiscordWrite => "act on Discord as you",
      Permission::Http => "reach other websites",
      Permission::Database => "keep its own database",
      Permission::Files => "save new files where you choose",
      Permission::DroppedFiles => "read files you drop or paste into a chat",
      Permission::FilePicker => "read files you pick",
      Permission::Links => "open websites and apps",
      Permission::Ipc => "swap data with your other plugins",
      Permission::LocalSockets => "talk to other programs on this computer",
      Permission::Messages => "read and change what you send",
      Permission::GatewaySend => "change what Discord sends, like your status",
      Permission::GlobalShortcuts => "see keys you press in any app",
      Permission::Hooks => "reach everything",
      Permission::Native => "run its own code, unchecked",
   }
}

/// The line that asks before a build gets `rights`: a fresh install, or the
/// rights an update adds.
#[must_use]
pub fn rights_line(name: &str, rights: &[Permission], update: bool) -> String {
   let words = rights.iter().map(|&right| right_words(right)).collect::<Vec<_>>();
   let list = match words.as_slice() {
      [] => String::new(),
      [one] => (*one).to_owned(),
      [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
   };
   if update {
      format!("The new {name} also wants to {list}. Press Allow to update.")
   } else {
      format!("{name} can {list}. Press Allow to install.")
   }
}

/// One entry of Equibored's `plugins.json`, as far as the page reads it.
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct RawEntry {
   name:         String,
   description:  String,
   authors:      Vec<RawAuthor>,
   file_path:    String,
   dir_name:     String,
   tags:         Vec<String>,
   search_terms: Vec<String>,
   target:       Option<String>,
   required:     bool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawAuthor {
   name: String,
}

/// Reads an Equibored-shaped list. Entries that do not check out are skipped,
/// not the whole list. `None` when the body is not a JSON array.
#[must_use]
pub fn parse_list(body: &[u8]) -> Option<Vec<RawPlugin>> {
   let values = serde_json::from_slice::<Vec<serde_json::Value>>(body).ok()?;
   Some(
      values
         .into_iter()
         .take(MAX_ENTRIES)
         .filter_map(|value| serde_json::from_value::<RawEntry>(value).ok())
         .filter_map(RawPlugin::from_raw)
         .collect(),
   )
}

/// A checked list entry, before the status table is joined in.
#[derive(Clone, Debug)]
pub struct RawPlugin {
   name:         String,
   description:  String,
   authors:      Vec<String>,
   file_path:    String,
   dir_name:     String,
   tags:         Vec<String>,
   search_terms: Vec<String>,
   target:       Option<String>,
   required:     bool,
}

impl RawPlugin {
   /// Where it is in Equicord's sources and what a search or filter goes by.
   pub(crate) fn listed(self) -> crate::plugin_shelf::Listed {
      crate::plugin_shelf::Listed {
         name:  self.name,
         path:  self.file_path,
         tags:  self.tags,
         terms: self.search_terms,
      }
   }

   fn from_raw(raw: RawEntry) -> Option<Self> {
      let name = one_line(&raw.name, MAX_NAME);
      if name.is_empty() || !path_ok(&raw.file_path) {
         return None;
      }
      let short = |values: Vec<String>| {
         values
            .iter()
            .map(|value| one_line(value, MAX_AUTHOR))
            .filter(|value| !value.is_empty())
            .take(MAX_TERMS)
            .collect::<Vec<String>>()
      };
      Some(Self {
         name,
         description: one_line(&raw.description, MAX_DESCRIPTION),
         authors: short(raw.authors.into_iter().map(|author| author.name).collect()),
         dir_name: raw.dir_name,
         file_path: raw.file_path,
         tags: short(raw.tags),
         search_terms: short(raw.search_terms),
         target: raw.target.filter(|target| !target.is_empty()),
         required: raw.required,
      })
   }
}

/// A path under `src/` with plain characters and no `..`.
fn path_ok(path: &str) -> bool {
   path.starts_with("src/") && plain_path(path)
}

/// A file the builder may fetch: [`path_ok`], or one of the enum files.
fn listed_ok(path: &str) -> bool {
   path_ok(path)
      || (path.starts_with(ENUMS)
         && std::path::Path::new(path)
            .extension()
            .is_some_and(|ext| ext == "ts")
         && plain_path(path))
}

/// Plain characters, no `..` and no empty parts.
fn plain_path(path: &str) -> bool {
   path.len() <= 200
      && !path
         .split('/')
         .any(|part| part.is_empty() || part == "." || part == "..")
      && path
         .bytes()
         .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b'/'))
}

/// The desktop status table: by `dir` (Equibored's `filePath`) and by name.
#[derive(Default)]
pub struct Compat {
   by_dir:      HashMap<String, (String, Option<String>)>,
   by_name:     HashMap<String, (String, Option<String>)>,
   /// The Equicord commit the table was made against.
   pub commit:  Option<String>,
   /// That commit's Equicord version.
   pub version: Option<String>,
   /// The day of that commit, like `20261217`.
   pub date:    Option<String>,
}

#[derive(Deserialize)]
struct CompatFile {
   format:   u64,
   #[serde(default)]
   platform: Option<String>,
   #[serde(default, rename = "equicordCommit")]
   commit:   Option<String>,
   #[serde(default, rename = "equicordVersion")]
   version:  Option<String>,
   #[serde(default, rename = "equicordDate")]
   date:     Option<String>,
   plugins:  Vec<CompatRow>,
}

#[derive(Deserialize)]
struct CompatRow {
   #[serde(default)]
   dir:    String,
   #[serde(default)]
   name:   String,
   #[serde(default)]
   status: String,
   #[serde(default)]
   reason: Option<String>,
}

/// Whether `name` and `other` name one plugin, whatever case and dashes either
/// has: `no-rpc` is `NoRPC`.
#[must_use]
pub fn same_name(name: &str, other: &str) -> bool {
   let letters = |name| {
      str::bytes(name)
         .filter(|&c| c != b'-')
         .map(|c| c.to_ascii_lowercase())
   };
   letters(name).eq(letters(other))
}

impl Compat {
   /// Reads `compat.json`. A table of another format or platform is ignored,
   /// which makes every plugin Untested (or Unavailable, by its target).
   #[must_use]
   pub fn parse(text: &str) -> Self {
      let Ok(file) = serde_json::from_str::<CompatFile>(text) else {
         return Self::default();
      };
      if file.format != 1 || file.platform.as_deref().is_some_and(|platform| platform != "desktop") {
         return Self::default();
      }
      let mut compat = Self {
         commit: file.commit,
         version: file.version,
         date: file.date,
         ..Self::default()
      };
      for row in file.plugins {
         let value = (
            row.status,
            row.reason
               .map(|reason| one_line(&reason, MAX_DESCRIPTION))
               .filter(|reason| !reason.is_empty()),
         );
         if !row.name.is_empty() {
            compat
               .by_name
               .entry(row.name)
               .or_insert_with(|| value.clone());
         }
         if !row.dir.is_empty() {
            compat.by_dir.entry(row.dir).or_insert(value);
         }
      }
      compat
   }

   /// The table's name for the plugin a bundled one is called `name` after.
   #[must_use]
   pub fn name_of(&self, name: &str) -> Option<&str> {
      self
         .by_name
         .keys()
         .find(|held| same_name(held, name))
         .map(String::as_str)
   }

   /// How many plugins the table rates.
   #[must_use]
   pub fn len(&self) -> usize {
      self.by_dir.len()
   }

   #[must_use]
   pub fn is_empty(&self) -> bool {
      self.by_dir.is_empty()
   }

   fn lookup(&self, plugin: &RawPlugin) -> Option<&(String, Option<String>)> {
      self
         .by_dir
         .get(&plugin.file_path)
         .or_else(|| self.by_name.get(&plugin.name))
   }
}

/// The reason given for a plugin made for another Discord app that the table
/// has no row for.
pub const OTHER_APP: &str = "Made for another Discord app, not desktop Cindercord.";

/// What the page shows of `plugin`, or `None` when it is hidden: `hidden` in
/// the table, or a developer tool the table does not list.
fn status_of(plugin: &RawPlugin, compat: &Compat) -> Option<(Status, Option<String>)> {
   let target = plugin.target.as_deref();
   match compat.lookup(plugin) {
      Some((status, reason)) => {
         let status = match status.as_str() {
            "hidden" => return None,
            "full" => Status::Full,
            "partial" => Status::Partial,
            "unavailable" => Status::Unavailable,
            _ => Status::Untested,
         };
         Some((status, reason.clone()))
      },
      None if target == Some("dev") => None,
      None if target.is_some_and(|target| OTHER_APPS.contains(&target)) => {
         Some((Status::Unavailable, Some(OTHER_APP.to_owned())))
      },
      None => Some((Status::Untested, None)),
   }
}

/// The plugin name an entry of the list installs as.
#[must_use]
pub fn raw_plugin_name(plugin: &RawPlugin) -> String {
   plugin_name(if plugin.dir_name.is_empty() {
      &plugin.file_path
   } else {
      &plugin.dir_name
   })
}

/// Joins the list with the status table, drops hidden entries and repeats,
/// and sorts by name ignoring case.
///
/// Also returns the `filePath`s of entries
/// dropped because their plugin name (ignoring case) was taken. Entries are
/// taken in `filePath` order, so which one wins a clash does not depend on
/// the list's order.
#[must_use]
pub fn merge_report(mut plugins: Vec<RawPlugin>, compat: &Compat) -> (Vec<Entry>, Vec<String>) {
   plugins.sort_by(|a, b| a.file_path.cmp(&b.file_path));
   let mut seen = HashSet::new();
   let mut dropped = Vec::new();
   let mut entries = plugins
      .into_iter()
      .filter_map(|plugin| {
         let (status, reason) = status_of(&plugin, compat)?;
         let name = raw_plugin_name(&plugin);
         if !seen.insert(name.to_lowercase()) {
            dropped.push(plugin.file_path);
            return None;
         }
         let hay = [&plugin.name, &plugin.description]
            .into_iter()
            .chain(&plugin.tags)
            .chain(&plugin.search_terms)
            .chain(&plugin.authors)
            .map(|text| text.to_lowercase())
            .collect::<Vec<String>>()
            .join("\n");
         Some(Entry {
            name: plugin.name,
            description: plugin.description,
            authors: plugin.authors,
            file_path: plugin.file_path,
            status,
            reason,
            plugin: name,
            required: plugin.required,
            hay,
         })
      })
      .collect::<Vec<Entry>>();
   entries.sort_by_cached_key(|entry| (entry.name.to_lowercase(), entry.file_path.clone()));
   (entries, dropped)
}

/// The endings Equicord gives a plugin's folder to say where it runs. They
/// are not part of the plugin's name.
pub const PLATFORM_ENDINGS: [&str; 7] = [
   ".desktop",
   ".discordDesktop",
   ".web",
   ".browser",
   ".vesktop",
   ".equibop",
   ".dev",
];

/// The plugin name for an Equibored `dirName` (or `filePath`): `eq-` and the
/// last part without a `.ts/.tsx/.js/.jsx` ending or a platform ending, with
/// anything outside `[A-Za-z0-9_-]` turned into `_`.
#[must_use]
pub fn plugin_name(dir_name: &str) -> String {
   let last = dir_name.rsplit('/').next().unwrap_or(dir_name);
   let stem = [".tsx", ".ts", ".jsx", ".js"]
      .iter()
      .find_map(|ending| last.strip_suffix(ending))
      .unwrap_or(last);
   let stem = PLATFORM_ENDINGS
      .iter()
      .find_map(|ending| stem.strip_suffix(ending).filter(|rest| !rest.is_empty()))
      .unwrap_or(stem);
   let clean = stem
      .chars()
      .map(|char| {
         if char.is_ascii_alphanumeric() || char == '-' || char == '_' {
            char
         } else {
            '_'
         }
      })
      .collect::<String>();
   format!("eq-{clean}")
}

/// Whether `name` in `<home>/equicord` is a temporary file of an atomic write
/// (`<file>.<n>.tmp`), left by a run that was killed mid-write.
#[must_use]
pub fn is_temp(name: &str) -> bool {
   name
      .rsplit_once('.')
      .is_some_and(|(_, extension)| extension == "tmp")
}

/// The entry an installed build named `plugin`, on no entry any more, was
/// most likely made from after Equicord renamed its folder:
///
/// the entry whose
/// plugin name is the same but for case, `-` and `_`, else the one with the
/// build's `@name` (`shown`). `None` while an entry has its exact name.
#[must_use]
pub fn renamed_entry<'a>(
   entries: &'a [Entry],
   plugin: &str,
   shown: Option<&str>,
) -> Option<(usize, &'a Entry)> {
   if entries.iter().any(|entry| entry.plugin == plugin) {
      return None;
   }
   let key = twin_key(plugin);
   entries
      .iter()
      .enumerate()
      .find(|(_, entry)| twin_key(&entry.plugin) == key)
      .or_else(|| {
         let shown = shown.map(str::trim).filter(|shown| !shown.is_empty())?;
         entries
            .iter()
            .enumerate()
            .find(|(_, entry)| entry.name.eq_ignore_ascii_case(shown))
      })
}

/// Which of `orphans` (installed Equicord builds on no entry of the list:
/// plugin name and `@name`) a fresh build of `name` is an older copy of.
/// `formerly` is what the plugin was called before.
#[must_use]
pub fn former_copy<'a>(
   name: &str,
   formerly: &[String],
   orphans: impl IntoIterator<Item = (&'a str, Option<&'a str>)>,
) -> Option<&'a str> {
   let name = name.trim();
   orphans.into_iter().find_map(|(plugin, shown)| {
      let shown = shown.map(str::trim).filter(|shown| !shown.is_empty())?;
      (shown.eq_ignore_ascii_case(name)
         || formerly
            .iter()
            .any(|old| old.trim().eq_ignore_ascii_case(shown)))
      .then_some(plugin)
   })
}

/// The newest `YYYY-MM-DD` version in jsDelivr's package answer
/// (`{"versions": [{"version": "..."}]}`, or a bare array of strings).
#[must_use]
pub fn newest_tag(body: &[u8]) -> Option<String> {
   #[derive(Deserialize)]
   #[serde(untagged)]
   enum Version {
      Named { version: String },
      Bare(String),
      Other(serde::de::IgnoredAny),
   }
   #[derive(Deserialize)]
   struct Package {
      #[serde(default)]
      versions: Vec<Version>,
   }

   let package = serde_json::from_slice::<Package>(body).ok()?;
   package
      .versions
      .into_iter()
      .filter_map(|version| {
         match version {
            Version::Named { version } | Version::Bare(version) => Some(version),
            Version::Other(_) => None,
         }
      })
      .filter(|version| dated(version))
      .max()
}

/// `YYYY-MM-DD`.
#[must_use]
pub fn dated(tag: &str) -> bool {
   let bytes = tag.as_bytes();
   bytes.len() == 10
      && bytes.iter().enumerate().all(|(at, byte)| {
         if at == 4 || at == 7 {
            *byte == b'-'
         } else {
            byte.is_ascii_digit()
         }
      })
}

/// Why a file listing was refused.
#[derive(Debug, PartialEq, Eq)]
pub enum ListingError {
   NotAListing,
   TooBig,
}

/// The rules of [`file_list`], as a number, so a list saved under older rules
/// is fetched again. Bump it whenever [`file_list`], [`listed_ok`] or
/// [`EXTENSIONS`] change.
pub const FILE_LIST_FORMAT: u32 = 2;

/// The name of release `tag`'s saved file list.
#[must_use]
pub fn files_cache_name(tag: &str) -> String {
   format!("files-v{FILE_LIST_FORMAT}-{tag}.txt")
}

/// Whether a saved file list can be used: not empty, not too long, and every
/// line one [`file_list`] would keep.
#[must_use]
pub fn cached_files_ok(text: &str) -> bool {
   !text.is_empty()
      && text.len() <= MAX_FILES_TEXT
      && text
         .lines()
         .all(|path| listed_ok(path) && EXTENSIONS.iter().any(|ending| path.ends_with(ending)))
}

/// The paths of jsDelivr's flat listing the builder can use: under `src/`
/// (or the enums), with a source ending, one per line, no leading `/`,
/// sorted.
pub fn file_list(body: &[u8]) -> Result<String, ListingError> {
   #[derive(Deserialize)]
   struct File {
      name: String,
   }
   #[derive(Deserialize)]
   struct Flat {
      files: Vec<serde_json::Value>,
   }

   let flat = serde_json::from_slice::<Flat>(body).map_err(|_| ListingError::NotAListing)?;
   kept_paths(
      flat
         .files
         .into_iter()
         .filter_map(|file| serde_json::from_value::<File>(file).ok())
         .map(|file| file.name),
   )
}

/// [`file_list`] from GitHub's recursive tree answer.
///
/// (`{"tree": [{"path": "...", "type": "blob"}], "truncated": false}`), the
/// fallback when jsDelivr's listing API does not answer. A truncated tree is
/// refused: it would leave files out.
pub fn tree_list(body: &[u8]) -> Result<String, ListingError> {
   #[derive(Deserialize)]
   struct Node {
      path:  String,
      #[serde(rename = "type")]
      kind:  String,
   }
   #[derive(Deserialize)]
   struct Tree {
      tree:      Vec<serde_json::Value>,
      #[serde(default)]
      truncated: bool,
   }

   let tree = serde_json::from_slice::<Tree>(body).map_err(|_| ListingError::NotAListing)?;
   if tree.truncated {
      return Err(ListingError::TooBig);
   }
   kept_paths(
      tree
         .tree
         .into_iter()
         .filter_map(|node| serde_json::from_value::<Node>(node).ok())
         .filter(|node| node.kind == "blob")
         .map(|node| node.path),
   )
}

fn kept_paths(names: impl Iterator<Item = String>) -> Result<String, ListingError> {
   let mut paths = names
      .map(|name| name.trim_start_matches('/').to_owned())
      .filter(|path| listed_ok(path) && EXTENSIONS.iter().any(|ending| path.ends_with(ending)))
      .collect::<Vec<String>>();
   paths.sort();
   paths.dedup();
   let text = paths.join("\n");
   if text.len() > MAX_FILES_TEXT {
      return Err(ListingError::TooBig);
   }
   Ok(text)
}

/// The newest `YYYY-MM-DD` tag in GitHub's `git/matching-refs/tags/...`
/// answer (`[{"ref": "refs/tags/..."}]`), the fallback for [`newest_tag`].
#[must_use]
pub fn newest_tag_ref(body: &[u8]) -> Option<String> {
   #[derive(Deserialize)]
   struct Ref {
      #[serde(rename = "ref")]
      name: String,
   }

   serde_json::from_slice::<Vec<serde_json::Value>>(body)
      .ok()?
      .into_iter()
      .filter_map(|value| serde_json::from_value::<Ref>(value).ok())
      .filter_map(|tag| tag.name.strip_prefix("refs/tags/").map(str::to_owned))
      .filter(|tag| dated(tag))
      .max()
}

/// `path` of release `tag` on raw.githubusercontent.com, for a source file
/// [`CDN`] did not serve. `None` for any other URL.
#[must_use]
pub fn raw_github_url(cdn_url: &str) -> Option<String> {
   let rest = cdn_url.strip_prefix(CDN)?;
   let (tag, path) = rest.split_once('/')?;
   (dated(tag) && listed_ok(path)).then(|| format!("{RAW_GITHUB}{tag}/{path}"))
}

/// Where [`raw_github_url`] points.
pub const RAW_GITHUB: &str = "https://raw.githubusercontent.com/Equicord/Equicord/";

/// What a built plugin's header says about where it came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
   /// Equibored's `filePath`, from `@source equicord:<filePath>@<tag>`.
   pub file_path: String,
   /// The release tag it was built from: `@version`, else the one in
   /// `@source`.
   pub tag:       String,
   pub builder:   Option<String>,
   pub srchash:   Option<String>,
}

impl Installed {
   /// `None` unless `source` is an `equicord:` source line.
   #[must_use]
   pub fn new(
      source: Option<&str>,
      version: Option<&str>,
      builder: Option<&str>,
      srchash: Option<&str>,
   ) -> Option<Self> {
      let (file_path, tag) = source?.strip_prefix("equicord:")?.rsplit_once('@')?;
      if !path_ok(file_path) {
         return None;
      }
      let tag = version.filter(|version| !version.is_empty()).unwrap_or(tag);
      Some(Self {
         file_path: file_path.to_owned(),
         tag:       tag.to_owned(),
         builder:   builder.map(str::to_owned),
         srchash:   srchash.map(str::to_owned),
      })
   }

   /// Whether a rebuild could give something newer. A new builder always
   /// does; a new release only may, so it is told apart. `checked` is the
   /// release this build was last found up to date against.
   #[must_use]
   pub fn behind(&self, tag: Option<&str>, builder: Option<&str>, checked: Option<&str>) -> Behind {
      if builder.is_some_and(|builder| self.builder.as_deref() != Some(builder)) {
         Behind::Builder
      } else if tag.is_some_and(|tag| tag != self.tag && Some(tag) != checked) {
         Behind::Release
      } else {
         Behind::No
      }
   }

   /// Whether a fresh build is the same plugin: same sources, same builder.
   #[must_use]
   pub fn same_build(&self, other: &Self) -> bool {
      self.srchash.is_some()
         && self.srchash == other.srchash
         && self.builder.is_some()
         && self.builder == other.builder
   }
}

/// How an installed build stands against the newest release and builder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Behind {
   No,
   /// A newer release is out; the plugin may or may not have changed.
   Release,
   /// The builder changed, so a rebuild changes the plugin.
   Builder,
}

/// The version in the builder's first line, `// @builder-version <v>`.
#[must_use]
pub fn embedded_version(builder: &str) -> Option<&str> {
   let version = builder
      .lines()
      .next()?
      .strip_prefix("// @builder-version ")?
      .trim();
   (!version.is_empty()).then_some(version)
}

/// The `// @source` line every build of `file_path` at `tag` carries.
#[must_use]
pub fn source_line(file_path: &str, tag: &str) -> String {
   format!("equicord:{file_path}@{tag}")
}

/// The builder's request, every field present (contract format 1).
#[must_use]
pub fn request(entry: &Entry, tag: &str, files: &str, limits: &Limits) -> String {
   request_from(
      &entry.plugin,
      &entry.file_path,
      &entry.name,
      &entry.description,
      &entry.authors,
      tag,
      files,
      CDN,
      limits,
   )
}

/// [`request`] from its parts, with the source base `cdn`.
#[expect(clippy::too_many_arguments, reason = "one per request field")]
#[must_use]
pub fn request_from(
   plugin: &str,
   dir: &str,
   name: &str,
   description: &str,
   authors: &[String],
   tag: &str,
   files: &str,
   cdn: &str,
   limits: &Limits,
) -> String {
   serde_json::json!({
      "format": 1,
      "plugin": plugin,
      "dir": dir,
      "tag": tag,
      "files": files,
      "cdn": cdn,
      "meta": {
         "name": name,
         "description": description,
         "authors": authors,
      },
      "limits": {
         "maxFiles": limits.max_files,
         "maxBytes": limits.max_bytes,
         "maxOutBytes": limits.max_out_bytes,
         "inFlight": limits.in_flight,
      },
   })
   .to_string()
}

/// Where the builder downloads sources: `CDN + tag + "/" + path`.
pub const CDN: &str = "https://cdn.jsdelivr.net/gh/Equicord/Equicord@";

pub struct Limits {
   pub max_files:     u32,
   pub max_bytes:     u32,
   pub max_out_bytes: u32,
   pub in_flight:     u32,
}

pub const LIMITS: Limits = Limits {
   max_files:     80,
   max_bytes:     2 << 20,
   max_out_bytes: 3 << 20,
   in_flight:     6,
};

/// The builder's answer.
#[derive(Deserialize, Debug, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct BuildResult {
   pub ok:          bool,
   pub source:      String,
   pub name:        String,
   pub src_hash:    String,
   pub files:       u64,
   pub out_bytes:   u64,
   pub code:        String,
   pub step:        String,
   pub message:     String,
   pub detail:      String,
   pub stubs:       Vec<String>,
   /// The names the plugin had before (its `migratePluginSettings` calls).
   pub formerly:    Vec<String>,
   /// What the build's module graph reaches, as its `@permissions` line says.
   pub permissions: Vec<String>,
   /// Whether the build starts off (`// @enabled false`): it sends, writes
   /// or reaches the web.
   pub default_off: bool,
}

impl BuildResult {
   #[must_use]
   pub fn parse(json: &str) -> Option<Self> {
      let value = serde_json::from_str::<serde_json::Value>(json).ok()?;
      if !value.is_object() {
         return None;
      }
      serde_json::from_value(value).ok()
   }
}

/// The entry a press named by `index` into `previous` (the list it was drawn
/// from), found again in `current` by plugin name.
#[must_use]
pub fn entry_again<'a>(
   previous: &[Entry],
   current: &'a [Entry],
   index: usize,
) -> Option<&'a Entry> {
   let plugin = &previous.get(index)?.plugin;
   current.iter().find(|entry| &entry.plugin == plugin)
}

/// The crash a just-saved build shows, from its plugin's state: its error,
/// but only while it runs.
#[must_use]
pub fn start_crash(enabled: bool, error: Option<String>) -> Option<String> {
   error.filter(|_| enabled)
}

/// Whether a failure says something about the plugin itself, not about this
/// moment (no internet, another install running, a release without it yet).
#[must_use]
pub fn failure_about_plugin(code: &str) -> bool {
   !matches!(
      code,
      "network"
         | "timeout"
         | "busy"
         | "loading"
         | "internal"
         | "replaces"
         | "removed"
         | "not-in-release"
         | "unavailable"
   )
}

/// What a failed build tells the user, by the builder's code or Rust's own.
#[must_use]
pub fn failure_message(code: &str) -> &'static str {
   match code {
      "network" => "Couldn't download it. Check your internet and try again.",
      "not-in-release" => "Not in Equicord's latest release yet. Try again later.",
      "too-big" => "This plugin is too big to build.",
      "transpile" | "link" | "no-plugin" => "This plugin doesn't work on Cindercord yet.",
      "unavailable" => "This plugin can't run on desktop Cindercord yet.",
      "start-failed" => "It built, but crashed on start, so it was removed.",
      "start-failed-update" => "It built, but crashed on start, so the old version was kept.",
      "start-failed-replaced" => {
         "It built, but crashed on start, so the plugin it replaced was put back."
      },
      "start-failed-off" => "It built, but crashed on start, so it was turned off.",
      "old-failed" => {
         "It didn't work, and the plugin it replaced failed to start too, so it was stopped."
      },
      "replaces" => "Another plugin has this name. Press again to replace it.",
      "timeout" => "Building took too long. Try again.",
      "busy" => "Another install is running. Wait a moment.",
      "loading" => "The list is still loading. Try again in a moment.",
      "hang" => "It froze while it was checked, so it may not work here.",
      "removed" => "It was removed while it was building, so it was not put back.",
      "renamed" => "You have it under its old name. Remove that copy first.",
      _ => "Something went wrong. The log has the details.",
   }
}

/// A row's label while its build runs.
#[must_use]
pub const fn building_label(update: bool) -> &'static str {
   if update { "Updating..." } else { "Installing..." }
}

/// The "renamed" failure, naming the copy to remove.
#[must_use]
pub fn renamed_message(old: &str) -> String {
   format!(
      "You have it as {}. Remove that copy first.",
      one_line(old, 40)
   )
}

/// Why an update failed, for a plugin whose old version is still installed.
#[must_use]
pub fn update_failure_message(code: &str) -> String {
   let reason = match code {
      "network" => "Couldn't download it.",
      "not-in-release" => "It isn't in Equicord's latest release yet.",
      "too-big" => "The new version is too big to build.",
      "transpile" | "link" | "no-plugin" => "The new version doesn't work on Cindercord yet.",
      "start-failed" | "start-failed-update" | "start-failed-replaced" => {
         "The new version crashed on start."
      },
      // The old version could not be put back, so nothing still works.
      "start-failed-off" => {
         return "The new version crashed on start, so it was turned off.".to_owned();
      },
      // The old version was put back but failed on start too.
      "old-failed" => {
         return "The new version didn't work, and the old version failed to start too, so it was                  stopped."
            .to_owned();
      },
      "timeout" => "Building took too long.",
      "busy" => "Another install is running.",
      "loading" => "The list was still loading.",
      "hang" => "The new version froze while it was checked.",
      "removed" | "renamed" | "unavailable" => return failure_message(code).to_owned(),
      _ => "Something went wrong (the log has the details).",
   };
   format!("{reason} The old version still works.")
}

/// The page's line for a failed install (`update` off) or update of `name`.
#[must_use]
pub fn failure_status(name: &str, code: &str, update: bool) -> String {
   if update {
      format!("Couldn't update {name}. {}", update_failure_message(code))
   } else {
      format!("Couldn't install {name}. {}", failure_message(code))
   }
}

/// Text on one line, without control or invisible characters, cut to `max`
/// characters with an ellipsis.
#[must_use]
pub fn one_line(value: &str, max: usize) -> String {
   let line = value
      .split_whitespace()
      .collect::<Vec<&str>>()
      .join(" ")
      .chars()
      .filter(|char| !char.is_control() && !invisible(*char))
      .collect::<String>();
   cut(line.trim(), max)
}

/// `text` cut to `max` characters, the last ones an ellipsis when cut.
#[must_use]
pub fn cut(text: &str, max: usize) -> String {
   if text.chars().count() <= max {
      return text.to_owned();
   }
   let mut cut = text
      .chars()
      .take(max.saturating_sub(3))
      .collect::<String>()
      .trim_end()
      .to_owned();
   cut.push_str("...");
   cut
}

/// Unicode format characters (category Cf) that could hide or reorder text.
const fn invisible(char: char) -> bool {
   matches!(
      char,
      '\u{AD}'
         | '\u{600}'..='\u{605}'
         | '\u{61C}'
         | '\u{6DD}'
         | '\u{70F}'
         | '\u{180E}'
         | '\u{200B}'..='\u{200F}'
         | '\u{202A}'..='\u{202E}'
         | '\u{2060}'..='\u{2064}'
         | '\u{2066}'..='\u{206F}'
         | '\u{FEFF}'
         | '\u{FFF9}'..='\u{FFFB}'
         | '\u{E0001}'
         | '\u{E0020}'..='\u{E007F}'
   )
}

#[cfg(test)]
mod tests {
   use super::*;

   const COMPAT: &str = include_str!("../../assets/equicord/compat.json");
   const SNAPSHOT: &str = include_str!("../../assets/equicord/snapshot.json");
   const A_TIER: [&str; 4] = [
      "VoiceJoinMessages",
      "GoogleThat",
      "PolishWording",
      "WriteUpperCase",
   ];

   fn entries() -> Vec<Entry> {
      let compat = Compat::parse(COMPAT);
      let raw = parse_list(SNAPSHOT.as_bytes()).expect("the snapshot is a list");
      merge_report(raw, &compat).0
   }

   #[test]
   fn the_embedded_table_loads_with_every_plugin() {
      let compat = Compat::parse(COMPAT);
      assert_eq!(compat.len(), 400);
      assert!(compat.commit.as_deref().is_some_and(|commit| commit.starts_with("5e7e680")));
      let entries = entries();
      assert_eq!(entries.len(), 400, "nothing hidden or doubled");
      let count = |status| entries.iter().filter(|entry| entry.status == status).count();
      assert_eq!(count(Status::Full), 4);
      assert_eq!(count(Status::Partial), 13);
      assert_eq!(count(Status::Untested), 0);
      assert_eq!(count(Status::Unavailable), 383);
   }

   #[test]
   fn the_a_tier_is_full_and_installable() {
      let entries = entries();
      for name in A_TIER {
         let entry = entries
            .iter()
            .find(|entry| entry.name == name)
            .unwrap_or_else(|| panic!("{name} is listed"));
         assert_eq!(entry.status, Status::Full, "{name}");
         assert!(entry.status.installable() && entry.status.tested());
         assert!(entry.plugin.starts_with("eq-"));
      }
      // They work, but lose a part the card has to name.
      for name in ["AtSomeone", "TriviaAI", "UnitConverter"] {
         let entry = entries.iter().find(|entry| entry.name == name).expect("listed");
         assert_eq!(entry.status, Status::Partial, "{name}");
         assert!(entry.reason.as_deref().is_some_and(|reason| !reason.is_empty()), "{name} says what it loses");
      }
      let google = entries.iter().find(|entry| entry.name == "GoogleThat").expect("listed");
      assert_eq!(google.plugin, "eq-googleThat");
      assert_eq!(google.file_path, "src/equicordplugins/googleThat");
   }

   #[test]
   fn cards_name_the_bundled_plugin_of_the_same_name() {
      // Bundled, but not offered yet.
      const HELD: &str = "song-link";
      let plain = |name: &str| {
         name
            .replace(|c: char| !c.is_ascii_alphanumeric(), "")
            .to_lowercase()
      };
      let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugins");
      let bundled: Vec<String> = std::fs::read_dir(folder)
         .expect("the bundled plugins")
         .map(|plugin| plugin.expect("a readable plugin folder"))
         .filter(|plugin| plugin.path().join("Cargo.toml").exists())
         .filter_map(|plugin| plugin.file_name().into_string().ok())
         .filter(|name| name != HELD)
         .collect();
      let entries = entries();
      let stale: Vec<&str> = entries
         .iter()
         // Translate+ is another plugin than Translate.
         .filter(|entry| !entry.name.ends_with('+'))
         .filter(|entry| {
            bundled.iter().any(|name| {
               plain(name) == plain(&entry.name)
                  && !entry
                     .reason
                     .as_deref()
                     .is_some_and(|reason| reason.split_whitespace().any(|word| word == name))
            })
         })
         .map(|entry| entry.name.as_str())
         .collect();
      assert!(
         stale.is_empty(),
         "run node equicord/tools/native.mjs: {stale:?}"
      );
      let missing: Vec<&str> = entries
         .iter()
         .filter_map(|entry| {
            let (_, rest) = entry.reason.as_deref()?.split_once("turn on ")?;
            rest.split_once(" in Plugins.").map(|(name, _)| name)
         })
         .filter(|name| !bundled.iter().any(|held| held == name))
         .collect();
      assert!(missing.is_empty(), "not bundled: {missing:?}");
   }

   #[test]
   fn unavailable_rows_carry_a_reason() {
      let entries = entries();
      assert!(
         entries
            .iter()
            .filter(|entry| entry.status == Status::Unavailable)
            .all(|entry| entry.reason.as_deref().is_some_and(|reason| !reason.is_empty()))
      );
      // Installing an _api plugin alone does nothing: every user of the API gets it from the shim.
      let api = entries.iter().find(|entry| entry.name == "MessagePopoverAPI").expect("listed");
      assert_eq!(api.status, Status::Unavailable);
      assert!(!api.status.installable());
      assert!(api.reason.as_deref().is_some_and(|reason| reason.starts_with("Built into Cindercord")));
      // A card says what the plugin does as well as what it lacks.
      let partial = entries
         .iter()
         .find(|entry| {
            entry.status == Status::Partial
               && !entry.description.is_empty()
               && entry.reason.as_deref().is_some_and(|reason| !reason.is_empty())
         })
         .expect("a partial row with a description and a reason");
      let subtitle = partial.subtitle();
      let reason = partial.reason.as_deref().unwrap_or_default();
      assert!(subtitle.contains(&cut(&partial.description, SUBTITLE_DESCRIPTION_CHARS)), "{subtitle}");
      assert!(subtitle.contains(&cut(reason, SUBTITLE_CHARS)), "{subtitle}");
   }

   #[test]
   fn another_platform_or_format_is_ignored() {
      let mobile = r#"{"format":1,"platform":"android","plugins":[{"dir":"src/plugins/x","status":"full"}]}"#;
      assert!(Compat::parse(mobile).is_empty());
      assert!(Compat::parse(r#"{"format":2,"plugins":[]}"#).is_empty());
      assert!(Compat::parse("not json").is_empty());
   }

   #[test]
   fn statuses_and_targets() {
      let compat = Compat::parse(
         r#"{"format":1,"platform":"desktop","plugins":[
            {"dir":"src/plugins/a","name":"A","status":"full"},
            {"dir":"src/plugins/b","name":"B","status":"hidden"},
            {"dir":"src/plugins/c","name":"C","status":"unavailable","reason":"  no   hook  "}]}"#,
      );
      let list = br#"[
         {"name":"A","filePath":"src/plugins/a","dirName":"a"},
         {"name":"B","filePath":"src/plugins/b","dirName":"b"},
         {"name":"C","filePath":"src/plugins/c","dirName":"c"},
         {"name":"D","filePath":"src/plugins/d.web","dirName":"d.web","target":"web"},
         {"name":"E","filePath":"src/plugins/e.dev","dirName":"e.dev","target":"dev"},
         {"name":"F","filePath":"src/plugins/f","dirName":"f"},
         {"name":"Bad","filePath":"../etc","dirName":"x"}]"#;
      let entries = merge_report(parse_list(list).expect("a list"), &compat).0;
      let names = entries.iter().map(|entry| entry.name.as_str()).collect::<Vec<_>>();
      assert_eq!(names, ["A", "C", "D", "F"]);
      assert_eq!(entries[0].status, Status::Full);
      assert_eq!(entries[1].status, Status::Unavailable);
      assert_eq!(entries[1].reason.as_deref(), Some("no hook"));
      assert_eq!(entries[2].status, Status::Unavailable);
      assert_eq!(entries[2].reason.as_deref(), Some(OTHER_APP));
      assert_eq!(entries[2].plugin, "eq-d");
      assert_eq!(entries[3].status, Status::Untested);
   }

   #[test]
   fn names_and_search() {
      assert_eq!(plugin_name("_api/commands.ts"), "eq-commands");
      assert_eq!(plugin_name("statusWhileActive.desktop"), "eq-statusWhileActive");
      assert_eq!(plugin_name("we ird"), "eq-we_ird");
      assert!(is_twin("eq-clearURLs", "clear-urls"));
      assert!(!is_twin("x", "x"));
      let entries = entries();
      let google = entries.iter().find(|entry| entry.name == "GoogleThat").expect("listed");
      assert!(google.matches("google SEARCH"));
      assert!(!google.matches("google nothing-like-this"));
      assert_eq!(google.rank("goo"), 0);
      assert_eq!(google.rank("that"), 1);
   }

   #[test]
   fn the_request_carries_every_field() {
      let entries = entries();
      let entry = entries.iter().find(|entry| entry.name == "Unindent").expect("listed");
      let request = request(entry, "2026-12-04", "src/plugins/unindent/index.ts", &LIMITS);
      let value: serde_json::Value = serde_json::from_str(&request).expect("JSON");
      assert_eq!(value["format"], 1);
      assert_eq!(value["plugin"], "eq-unindent");
      assert_eq!(value["dir"], "src/plugins/unindent");
      assert_eq!(value["cdn"], CDN);
      assert_eq!(value["meta"]["name"], "Unindent");
      assert_eq!(value["limits"]["maxFiles"], 80);
   }

   #[test]
   fn installed_builds_and_updates() {
      let installed = Installed::new(
         Some("equicord:src/plugins/unindent@2026-12-01"),
         Some("2026-12-01"),
         Some("2.0.0+1"),
         Some("abcd1234"),
      )
      .expect("an Equicord build");
      assert_eq!(installed.behind(Some("2026-12-01"), Some("2.0.0+1"), None), Behind::No);
      assert_eq!(installed.behind(Some("2026-12-04"), Some("2.0.0+1"), None), Behind::Release);
      assert_eq!(
         installed.behind(Some("2026-12-04"), Some("2.0.0+1"), Some("2026-12-04")),
         Behind::No
      );
      assert_eq!(installed.behind(None, Some("2.0.0+2"), None), Behind::Builder);
      assert!(installed.same_build(&installed.clone()));
      assert!(Installed::new(Some("equicord:../x@t"), None, None, None).is_none());
      assert!(Installed::new(Some("https://x"), None, None, None).is_none());
   }

   #[test]
   fn jsdelivr_answers() {
      assert_eq!(
         newest_tag(br#"{"versions":[{"version":"2026-11-30"},{"version":"2026-12-04"},{"version":"v1"}]}"#)
            .as_deref(),
         Some("2026-12-04")
      );
      assert_eq!(newest_tag(br#"{"versions":["2026-01-02"]}"#).as_deref(), Some("2026-01-02"));
      let flat = br#"{"files":[{"name":"/src/plugins/a/index.ts"},{"name":"/README.md"},
         {"name":"/packages/discord-types/enums/x.ts"},{"name":"/src/../x.ts"}]}"#;
      let list = file_list(flat).expect("a listing");
      assert_eq!(list, "packages/discord-types/enums/x.ts\nsrc/plugins/a/index.ts");
      assert!(cached_files_ok(&list));
      assert!(!cached_files_ok("README.md"));
      assert_eq!(file_list(b"[]"), Err(ListingError::NotAListing));
      let tree = br#"{"tree":[{"path":"src/plugins/a/index.ts","type":"blob"},{"path":"src/plugins/a","type":"tree"},
         {"path":"packages/discord-types/enums/x.ts","type":"blob"},{"path":"README.md","type":"blob"}],"truncated":false}"#;
      assert_eq!(tree_list(tree).as_deref(), Ok(list.as_str()));
      assert_eq!(tree_list(br#"{"tree":[],"truncated":true}"#), Err(ListingError::TooBig));
      assert_eq!(
         newest_tag_ref(br#"[{"ref":"refs/tags/2026-12-04"},{"ref":"refs/tags/2026-12-05"},{"ref":"refs/tags/v1.2"}]"#)
            .as_deref(),
         Some("2026-12-05")
      );
      assert_eq!(
         raw_github_url(&format!("{CDN}2026-12-05/src/plugins/a/index.ts")).as_deref(),
         Some("https://raw.githubusercontent.com/Equicord/Equicord/2026-12-05/src/plugins/a/index.ts")
      );
      assert_eq!(raw_github_url("https://example.com/x"), None);
      assert_eq!(raw_github_url(&format!("{CDN}2026-12-05/src/../x.ts")), None);
   }

   #[test]
   fn builder_answers_and_messages() {
      let result = BuildResult::parse(
         r#"{"ok":true,"source":"x","name":"N","srcHash":"h","permissions":["messages"]}"#,
      )
      .expect("a result");
      assert!(result.ok);
      assert_eq!(result.permissions, ["messages"]);
      assert!(BuildResult::parse("[]").is_none());
      assert_eq!(embedded_version("// @builder-version 2.0.0+x\nrest"), Some("2.0.0+x"));
      assert_eq!(embedded_version("nothing"), None);
      assert!(failure_about_plugin("start-failed"));
      assert!(!failure_about_plugin("network"));
      assert!(failure_status("X", "start-failed", false).contains("removed"));
      assert!(failure_status("X", "network", true).ends_with("The old version still works."));
      assert!(failure_about_plugin("start-failed-off"));
      assert!(failure_status("X", "start-failed-off", false).ends_with("turned off."));
      assert!(!failure_status("X", "start-failed-off", true).contains("old version"));
      assert!(failure_about_plugin("old-failed"));
      assert!(!failure_status("X", "old-failed", true).contains("still works"));
      assert!(failure_status("X", "old-failed", true).ends_with("stopped."));
      assert!(failure_status("X", "old-failed", false).contains("stopped"));
      assert_eq!(start_crash(false, Some("e".into())), None);
      assert_eq!(confirm_hint(None, None, None, Status::Full), None);
      assert!(
         confirm_hint(Some("eq-x"), None, None, Status::Full)
            .is_some_and(|hint| hint.contains("replaces it"))
      );
      assert!(confirm_hint(None, None, None, Status::Untested).is_some());
      assert!(
         confirm_hint(None, None, Some("renamed"), Status::Full)
            .is_some_and(|hint| hint.ends_with("Press again to go ahead."))
      );
   }

   #[test]
   fn badges_fit_their_labels() {
      for status in [Status::Full, Status::Partial, Status::Untested, Status::Unavailable] {
         assert!(status.label().chars().count() <= 21);
      }
      assert_eq!(one_line("a\u{200B}b \n c", 10), "ab c");
      assert_eq!(cut("abcdefghij", 6), "abc...");
   }

   #[test]
   fn rights_read_plainly() {
      assert_eq!(
         rights_line("X", &[Permission::Gateway, Permission::DiscordWrite], false),
         "X can see your messages and events and act on Discord as you. Press Allow to install."
      );
      assert_eq!(
         rights_line("X", &[Permission::Http], true),
         "The new X also wants to reach other websites. Press Allow to update."
      );
   }
}
