// SPDX-License-Identifier: GPL-3.0-or-later
//! Equicord plugins built on the PC, inside Discord.
//!
//! The Equicord tab lists Equibored's `plugins.json` with a desktop status
//! from the table embedded here ([`list`]). Install downloads the plugin's
//! source from Equicord's newest release, builds it with the embedded JS
//! builder in a runtime of its own (`js/build.rs`), and saves the result as a
//! normal plugin named `eq-<dirName>`.
//!
//! A build whose `start()` throws is never left running: a synchronous throw
//! is refused by the engine before anything is saved, and one reported later
//! through `phoenix.fail` (an async `start()`) is rolled back by
//! [`install`], turned off again by [`set_enabled`], and stopped for the
//! run at startup by [`turn_off_failed`] (its switch stays on).
//!
//! Files in `<home>/equicord`: `plugins.json` (the list, refreshed after 6 h),
//! `release.txt` (the newest release tag), `files-v<N>-<tag>.txt` (the source
//! files of that release the builder may fetch) and `checked.json` (the
//! release each installed build was last found up to date against).

pub mod list;

use std::{
   collections::{
      BTreeMap,
      HashMap,
      HashSet,
   },
   fs,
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
      atomic::{
         AtomicBool,
         AtomicU64,
         Ordering,
      },
   },
   time::{
      Duration,
      Instant,
      SystemTime,
   },
};

pub use list::{
   Behind,
   Entry,
   Installed,
   Status,
};
use list::{
   BuildResult,
   Compat,
   LIMITS,
   ListingError,
};

use crate::{
   Chosen,
   Error,
   Header,
   PluginInfo,
   js::build::{
      self as builder,
      BuildError,
   },
   permissions::{
      Permission,
      Permissions,
   },
};

/// Where plugins installed from the tab count as coming from.
pub const ORIGIN: &str = "https://raw.githubusercontent.com/Equicord/Equibored/main/plugins.json";
const MIRROR: &str = "https://cdn.jsdelivr.net/gh/Equicord/Equibored@main/plugins.json";
const DATA_API: &str = "https://data.jsdelivr.com/v1/packages/gh/Equicord/Equicord";
/// GitHub's answers for when jsDelivr's listing API does not respond (it
/// times out for hours at a time while its CDN keeps serving files).
const GITHUB_TAGS: &str = "https://api.github.com/repos/Equicord/Equicord/git/matching-refs/tags/20";
const GITHUB_TREE: &str = "https://api.github.com/repos/Equicord/Equicord/git/trees/";
/// The builder: sucrase, resolver, linker and emitter, ending in
/// `return CindercordBuilder;`. Made by `equicord/build.mjs`.
pub const BUILDER: &str = include_str!("../assets/equicord/builder.js");
/// The desktop status table, made by `equicord/tools/compat.mjs`.
pub const COMPAT: &str = include_str!("../assets/equicord/compat.json");
/// The list used until the live one loads.
pub const SNAPSHOT: &str = include_str!("../assets/equicord/snapshot.json");
const MAX_LIST: usize = 2 << 20;
const MAX_VERSIONS: usize = 512 << 10;
const MAX_FLAT: usize = 4 << 20;
const MAX_OUT: usize = 3 << 20;
const STALE: Duration = Duration::from_hours(6);

/// Where the list the tab shows came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
   /// Downloaded now, or saved less than 6 h ago.
   Live,
   /// The saved copy or the embedded one, since downloading failed.
   Offline,
}

/// What the tab shows, cheap to copy for a render.
#[derive(Clone)]
pub struct View {
   pub entries:    Arc<Vec<Entry>>,
   pub origin:     Origin,
   /// The newest release tag, when known.
   pub tag:        Option<String>,
   /// The embedded builder's version.
   pub builder:    Option<String>,
   /// The release each installed build was last found up to date against,
   /// by plugin name.
   pub checked:    Arc<HashMap<String, String>>,
   /// Bumped whenever `entries` changes.
   pub generation: u64,
   pub loading:    bool,
}

struct List {
   view:    View,
   /// When the list was last downloaded (or read from a fresh saved copy).
   fetched: Option<Instant>,
}

static COMPAT_TABLE: LazyLock<Compat> = LazyLock::new(|| Compat::parse(COMPAT));

static LIST: LazyLock<Mutex<List>> = LazyLock::new(|| {
   Mutex::new(List {
      view:    View {
         entries:    Arc::new(builtin()),
         origin:     Origin::Offline,
         tag:        saved_tag(),
         builder:    builder_version().map(str::to_owned),
         checked:    Arc::new(saved_checked()),
         generation: 0,
         loading:    false,
      },
      fetched: None,
   })
});

/// Set while a build runs: one at a time.
static BUSY: AtomicBool = AtomicBool::new(false);
/// Stops the running build at its next step.
static CANCEL: LazyLock<Mutex<Arc<AtomicBool>>> =
   LazyLock::new(|| Mutex::new(Arc::new(AtomicBool::new(false))));

fn lock() -> MutexGuard<'static, List> {
   LIST.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The list as it stands.
#[must_use]
pub fn view() -> View {
   lock().view.clone()
}

/// Whether a build is running.
#[must_use]
pub fn building() -> bool {
   BUSY.load(Ordering::Relaxed)
}

/// Stops the running build at its next step.
pub fn cancel() {
   CANCEL
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .store(true, Ordering::Relaxed);
}

/// The embedded builder's version, from its first line.
#[must_use]
pub fn builder_version() -> Option<&'static str> {
   list::embedded_version(BUILDER)
}

/// The Equicord commit the status table was made against.
#[must_use]
pub fn table_commit() -> Option<&'static str> {
   COMPAT_TABLE.commit.as_deref()
}

/// Equicord's name for its plugin called `name` here, like `PinDMs` for
/// `pin-dms`.
#[must_use]
pub fn name_of(name: &str) -> Option<&'static str> {
   COMPAT_TABLE.name_of(name)
}

/// The version and day (like `20261217`) of [`table_commit`].
#[must_use]
pub fn table_version() -> Option<(&'static str, &'static str)> {
   COMPAT_TABLE
      .version
      .as_deref()
      .zip(COMPAT_TABLE.date.as_deref())
}

/// Joins `raw` with the status table, logging entries dropped for a name
/// another entry has.
fn merge(raw: Vec<list::RawPlugin>) -> Vec<Entry> {
   let (entries, dropped) = list::merge_report(raw, &COMPAT_TABLE);
   if !dropped.is_empty() {
      log::warn!(
         "[equicord] left out for a name another plugin has: {}",
         dropped.join(", ")
      );
   }
   entries
}

/// The embedded list.
fn builtin() -> Vec<Entry> {
   merge(list::parse_list(SNAPSHOT.as_bytes()).unwrap_or_default())
}

/// `<home>/equicord`. Its first use in a run deletes the temporary files a
/// killed run left behind.
fn dir() -> Option<PathBuf> {
   static SWEPT: std::sync::Once = std::sync::Once::new();
   let dir = crate::state()?.home.join("equicord");
   SWEPT.call_once(|| sweep_temps(&dir));
   Some(dir)
}

fn sweep_temps(dir: &Path) {
   let Ok(entries) = fs::read_dir(dir) else {
      return;
   };
   for entry in entries.flatten() {
      if list::is_temp(&entry.file_name().to_string_lossy()) {
         match fs::remove_file(entry.path()) {
            Ok(()) => log::info!("[equicord] removed {}, left by a killed run", entry.path().display()),
            Err(err) => log::warn!("[equicord] {}: {err}", entry.path().display()),
         }
      }
   }
}

fn age(path: &Path) -> Option<Duration> {
   fs::metadata(path)
      .and_then(|meta| meta.modified())
      .ok()
      .and_then(|modified| SystemTime::now().duration_since(modified).ok())
}

/// Writes through a temporary file of its own, so a crash keeps the old
/// contents and two writers never mix.
fn write(path: &Path, bytes: &[u8]) {
   static NEXT: AtomicU64 = AtomicU64::new(0);
   let temp = path.with_extension(format!("{}.tmp", NEXT.fetch_add(1, Ordering::Relaxed)));
   let result = path
      .parent()
      .map_or(Ok(()), fs::create_dir_all)
      .and_then(|()| {
         use std::io::Write as _;
         let mut file = fs::File::create(&temp)?;
         file.write_all(bytes)?;
         file.sync_all()
      })
      .and_then(|()| fs::rename(&temp, path));
   if let Err(err) = result {
      log::warn!("[equicord] {}: {err}", path.display());
      let _ = fs::remove_file(&temp);
   }
}

fn saved_checked() -> HashMap<String, String> {
   dir()
      .and_then(|dir| fs::read(dir.join("checked.json")).ok())
      .and_then(|bytes| serde_json::from_slice::<HashMap<String, String>>(&bytes).ok())
      .unwrap_or_default()
}

/// Remembers that `plugin`'s build is up to date against `tag`, or forgets
/// it (`None`).
fn set_checked(plugin: &str, tag: Option<&str>) {
   let mut list = lock();
   let mut checked = (*list.view.checked).clone();
   let changed = match tag {
      Some(tag) => checked.insert(plugin.to_owned(), tag.to_owned()).as_deref() != Some(tag),
      None => checked.remove(plugin).is_some(),
   };
   if !changed {
      return;
   }
   if let Some(dir) = dir()
      && let Ok(json) = serde_json::to_vec(&checked)
   {
      write(&dir.join("checked.json"), &json);
   }
   list.view.checked = Arc::new(checked);
}

fn saved_tag() -> Option<String> {
   let text = fs::read_to_string(dir()?.join("release.txt")).ok()?;
   let tag = text.trim();
   list::dated(tag).then(|| tag.to_owned())
}

/// Why a download gave nothing.
enum Download {
   TooLarge,
   Failed(String),
}

/// The body of a 2xx answer to a GET of `url`, at most `limit` bytes.
fn get_limited(url: &str, limit: usize) -> Result<Vec<u8>, Download> {
   let response = crate::fetch::send(&crate::fetch::Request {
      url:              url.to_owned(),
      method:           "GET".to_owned(),
      headers:          Vec::new(),
      body:             None,
      follow_redirects: true,
   })
   .map_err(|err| Download::Failed(err.to_string()))?;
   if !(200..300).contains(&response.status) {
      return Err(Download::Failed(format!("{url}: HTTP {}", response.status)));
   }
   if response.body.len() > limit {
      return Err(Download::TooLarge);
   }
   Ok(response.body)
}

/// Loads the list and the release tag again, unless they are less than 6 h
/// old and `force` is off. Never while a build runs.
///
/// Blocks on the network: runs off Discord's UI thread.
pub fn refresh(force: bool) {
   {
      let mut list = lock();
      if building() {
         log::info!("[equicord] not loading the list while a build runs");
         return;
      }
      if list.view.loading || (!force && list.fetched.is_some_and(|at| at.elapsed() < STALE)) {
         return;
      }
      list.view.loading = true;
   }
   let (entries, origin) = load_list(force);
   let tag = fetch_tag();
   let mut list = lock();
   if *list.view.entries != entries {
      list.view.entries = Arc::new(entries);
      list.view.generation += 1;
   }
   list.view.origin = origin;
   if let Some(tag) = tag {
      list.view.tag = Some(tag);
   }
   if origin == Origin::Live {
      list.fetched = Some(Instant::now());
   }
   list.view.loading = false;
}

/// The list: the saved copy while fresh, else downloaded, else the saved
/// copy of any age, else the embedded one.
fn load_list(force: bool) -> (Vec<Entry>, Origin) {
   let saved = dir().map(|dir| dir.join("plugins.json"));
   let read_saved = || {
      let path = saved.as_ref()?;
      list::parse_list(&fs::read(path).ok()?).filter(|raw| !raw.is_empty())
   };
   if !force
      && saved
         .as_deref()
         .and_then(age)
         .is_some_and(|age| age < STALE)
      && let Some(raw) = read_saved()
   {
      return (merge(raw), Origin::Live);
   }
   for url in [ORIGIN, MIRROR] {
      match get_limited(url, MAX_LIST) {
         Ok(body) => {
            match list::parse_list(&body).filter(|raw| !raw.is_empty()) {
               Some(raw) => {
                  if let Some(path) = &saved {
                     write(path, &body);
                  }
                  log::info!("[equicord] list: {} entries from {url}", raw.len());
                  return (merge(raw), Origin::Live);
               },
               None => log::warn!("[equicord] {url}: not a plugin list"),
            }
         },
         Err(Download::TooLarge) => log::warn!("[equicord] {url}: larger than {MAX_LIST} bytes"),
         Err(Download::Failed(err)) => log::warn!("[equicord] list: {err}"),
      }
   }
   let entries = read_saved().map_or_else(builtin, merge);
   (entries, Origin::Offline)
}

/// Reads the newest release tag out of a listing answer.
type NewestTag = fn(&[u8]) -> Option<String>;

/// Reads the file list out of a listing answer.
type FileList = fn(&[u8]) -> Result<String, ListingError>;

/// The newest dated release, remembered in `release.txt`.
fn fetch_tag() -> Option<String> {
   let sources: [(&str, NewestTag); 2] =
      [(DATA_API, list::newest_tag), (GITHUB_TAGS, list::newest_tag_ref)];
   let tag = sources.into_iter().find_map(|(url, newest)| {
      match get_limited(url, MAX_VERSIONS) {
         Ok(body) => {
            let tag = newest(&body);
            if tag.is_none() {
               log::warn!("[equicord] release: no dated version in {url}");
            }
            tag
         },
         Err(Download::TooLarge) => {
            log::warn!("[equicord] release: {url}: answer too large");
            None
         },
         Err(Download::Failed(err)) => {
            log::warn!("[equicord] release: {err}");
            None
         },
      }
   })?;
   if let Some(dir) = dir() {
      write(&dir.join("release.txt"), tag.as_bytes());
   }
   Some(tag)
}

/// The release to build from: the one the list knows, else asked now.
fn current_tag() -> Option<String> {
   let known = lock().view.tag.clone();
   if known.is_some() {
      return known;
   }
   let tag = fetch_tag()?;
   lock().view.tag = Some(tag.clone());
   Some(tag)
}

/// The source files of release `tag`, saved per release; older releases'
/// lists are deleted when a new one is saved.
fn files_for(tag: &str) -> Result<String, &'static str> {
   let dir = dir().ok_or("internal")?;
   let path = dir.join(list::files_cache_name(tag));
   if let Ok(text) = fs::read_to_string(&path)
      && list::cached_files_ok(&text)
   {
      return Ok(text);
   }
   let sources: [(String, FileList); 2] = [
      (format!("{DATA_API}@{tag}?structure=flat"), list::file_list),
      (format!("{GITHUB_TREE}{tag}?recursive=1"), list::tree_list),
   ];
   let mut failure = "network";
   let mut text = None;
   for (url, listing) in sources {
      let body = match get_limited(&url, MAX_FLAT) {
         Ok(body) => body,
         Err(Download::TooLarge) => {
            log::warn!("[equicord] {url}: larger than {MAX_FLAT} bytes");
            failure = "too-big";
            continue;
         },
         Err(Download::Failed(err)) => {
            log::warn!("[equicord] files: {err}");
            continue;
         },
      };
      match listing(&body) {
         Ok(listed) => {
            text = Some(listed);
            break;
         },
         Err(err) => {
            log::warn!("[equicord] {url}: {err:?}");
            if err == ListingError::TooBig {
               failure = "too-big";
            }
         },
      }
   }
   let text = text.ok_or(failure)?;
   write(&path, text.as_bytes());
   if let Ok(entries) = fs::read_dir(&dir) {
      for entry in entries.flatten() {
         let name = entry.file_name();
         let name = name.to_string_lossy();
         if name.starts_with("files-") && name.ends_with(".txt") && entry.path() != path {
            let _ = fs::remove_file(entry.path());
         }
      }
   }
   Ok(text)
}

fn forget_files(tag: &str) {
   if let Some(dir) = dir() {
      let _ = fs::remove_file(dir.join(list::files_cache_name(tag)));
   }
}

/// The Equicord build a plugin's header describes, if it is one.
#[must_use]
pub fn installed(header: &Header) -> Option<Installed> {
   Installed::new(
      header.source.as_deref(),
      header.version.as_deref(),
      header.builder.as_deref(),
      header.srchash.as_deref(),
   )
}

/// How `plugin`'s build stands against the newest release and builder.
#[must_use]
pub fn behind(plugin: &PluginInfo, installed: &Installed, view: &View) -> Behind {
   installed.behind(
      view.tag.as_deref(),
      view.builder.as_deref(),
      view.checked.get(&plugin.name).map(String::as_str),
   )
}

/// Installed Equicord builds whose plugin name no entry of `entries` has.
fn orphans<'a>(
   plugins: &'a [PluginInfo],
   entries: &[Entry],
) -> impl Iterator<Item = &'a PluginInfo> {
   let listed = entries
      .iter()
      .map(|entry| entry.plugin.clone())
      .collect::<HashSet<String>>();
   plugins
      .iter()
      .filter(move |plugin| installed(&plugin.header).is_some() && !listed.contains(&plugin.name))
}

/// Whether `plugin` holds `entry`'s own build (or there is none), so saving
/// over it replaces nothing else.
#[must_use]
pub fn owns(entry: &Entry, plugin: Option<&PluginInfo>) -> bool {
   plugin.is_none_or(|plugin| installed(&plugin.header).is_some() && plugin.name == entry.plugin)
}

/// How an install ended. `on` is whether the plugin runs now.
#[derive(Debug)]
pub enum Done {
   Installed { name: String, on: bool },
   Updated { name: String, on: bool },
   UpToDate(String),
   /// Built but not saved: it reaches `rights` the user has not agreed to
   /// yet (all it declares for a fresh install, the new ones for an update).
   /// Installing again with them approved saves this build.
   Asks { name: String, rights: Vec<Permission> },
}

/// The build that asked for rights ([`Done::Asks`]): its plugin, release tag
/// and result, kept so the press that approves them needs no second build.
static HELD: Mutex<Option<(String, String, BuildResult)>> = Mutex::new(None);

/// The held build of `plugin` from release `tag`, if there is one. A held
/// build of `plugin` from another release is dropped; one of another plugin
/// stays for its own Allow press.
fn take_held(plugin: &str, tag: &str) -> Option<BuildResult> {
   let mut slot = HELD.lock().unwrap_or_else(PoisonError::into_inner);
   if slot.as_ref().is_none_or(|held| held.0 != plugin) {
      return None;
   }
   let held = slot.take()?;
   drop(slot);
   (held.1 == tag).then_some(held.2)
}

/// What `source` declares past `previous` (the code it replaces), or all of
/// it when nothing it replaces was an Equicord build the user agreed to.
fn new_rights(source: &str, previous: Option<&str>) -> Result<Vec<Permission>, &'static str> {
   let newer = source.parse::<Permissions>().map_err(|err| {
      log::error!("[equicord] the build's @permissions line: {err}");
      "internal"
   })?;
   Ok(previous
      .filter(|old| installed(&Header::from(*old)).is_some())
      .and_then(|old| old.parse::<Permissions>().ok())
      .map_or_else(|| newer.declared(), |old| old.widened(&newer)))
}

/// Why an install failed: the builder's or the installer's code, and the
/// message for the user.
#[derive(Debug)]
pub struct Failure {
   pub code:    &'static str,
   pub message: String,
   /// For "renamed": the installed copy of it under its old name.
   pub old:     Option<String>,
}

impl Failure {
   /// Whether the failure says something about the plugin itself.
   #[must_use]
   pub fn about_plugin(&self) -> bool {
      list::failure_about_plugin(self.code)
   }
}

/// How long a fresh build gets to report a failed async `start()` before it
/// counts as running.
const START_WATCH: Duration = Duration::from_millis(1500);

/// Clears [`BUSY`] when the build ends, however it ends.
struct Busy;

impl Busy {
   fn take() -> Option<Self> {
      BUSY
         .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
         .is_ok()
         .then_some(Self)
   }
}

impl Drop for Busy {
   fn drop(&mut self) {
      BUSY.store(false, Ordering::Release);
   }
}

/// The copy a "renamed" failure found (its plugin name and the name it
/// shows). One build runs at a time.
static RENAMED: Mutex<Option<(String, String)>> = Mutex::new(None);

/// Builds `entry` from the newest release and saves it as its plugin, or
/// updates the installed one. A plugin of that name that is not this entry's
/// build is only replaced when `replace` is set.
///
/// Blocks for the whole build: runs on a thread of its own. The error's
/// message is for the user.
///
/// A build that reaches rights not in `approved` is not saved: it answers
/// [`Done::Asks`] and is held for the install that approves them.
pub fn install(entry: &Entry, replace: bool, approved: &[Permission]) -> Result<Done, Failure> {
   let Some(_busy) = Busy::take() else {
      return Err(failure("busy"));
   };
   // Taken after the build slot: a refresh that got the list lock first has
   // set `loading` by now, and one that comes later sees the slot taken.
   if lock().view.loading {
      return Err(failure("loading"));
   }
   *CANCEL.lock().unwrap_or_else(PoisonError::into_inner) = Arc::new(AtomicBool::new(false));
   let started = Instant::now();
   let result = build_and_save(entry, replace, approved);
   let took = started.elapsed().as_millis();
   match &result {
      Ok(_) => log::info!("[equicord] {} done in {took} ms", entry.plugin),
      Err(code) => log::error!("[equicord] {} failed ({code}) after {took} ms", entry.plugin),
   }
   result.map_err(|code| {
      let old = (code == "renamed")
         .then(|| RENAMED.lock().unwrap_or_else(PoisonError::into_inner).take())
         .flatten();
      match old {
         Some((plugin, shown)) => {
            Failure {
               code,
               message: list::renamed_message(&shown),
               old: Some(plugin),
            }
         },
         None => failure(code),
      }
   })
}

fn failure(code: &'static str) -> Failure {
   Failure {
      code,
      message: list::failure_message(code).to_owned(),
      old: None,
   }
}

/// The builder's failure codes, as static strings.
fn code_of(code: &str) -> &'static str {
   match code {
      "network" => "network",
      "not-in-release" => "not-in-release",
      "too-big" => "too-big",
      "transpile" => "transpile",
      "link" => "link",
      "no-plugin" => "no-plugin",
      _ => "internal",
   }
}

/// Whether release listing `files` holds `entry`'s file or folder.
fn in_release(entry: &Entry, files: &str) -> bool {
   let folder = format!("{}/", entry.file_path);
   files
      .lines()
      .any(|path| path == entry.file_path || path.starts_with(&folder))
}

/// What a plugin keeps from before a build replaces it.
fn saved_state(plugin: &str) -> Saved {
   Saved {
      storage: storage_snapshot(plugin),
      choices: crate::engine().and_then(|engine| engine.choices_of(plugin)),
      on:      crate::plugins()
         .iter()
         .find(|installed| installed.name == plugin)
         .is_some_and(|installed| installed.state.requested()),
   }
}

/// The error code for a build that threw on start, by what it replaced.
const fn start_failure(updated: bool, replaced: bool) -> &'static str {
   if updated {
      "start-failed-update"
   } else if replaced {
      "start-failed-replaced"
   } else {
      "start-failed"
   }
}

fn build_and_save(entry: &Entry, replace: bool, approved: &[Permission]) -> Result<Done, &'static str> {
   if !entry.status.installable() {
      return Err("unavailable");
   }
   let current = crate::plugins()
      .into_iter()
      .find(|plugin| plugin.name == entry.plugin);
   if !replace && !owns(entry, current.as_ref()) {
      return Err("replaces");
   }
   let tag = current_tag().ok_or("network")?;
   let files = files_for(&tag)?;
   if !in_release(entry, &files) {
      return Err("not-in-release");
   }

   let mut result = match take_held(&entry.plugin, &tag) {
      Some(held) => held,
      None => build(entry, &tag, &files)?,
   };
   former_copy(entry, &result)?;
   let source = std::mem::take(&mut result.source);
   if source.len() > MAX_OUT {
      return Err("too-big");
   }
   let header = Header::from(source.as_str());
   let built = installed(&header)
      .filter(|built| built.file_path == entry.file_path && built.tag == tag)
      .ok_or_else(|| {
         log::error!(
            "[equicord] {}: the build's header does not name {}",
            entry.plugin,
            list::source_line(&entry.file_path, &tag)
         );
         "internal"
      })?;
   if let Some(version) = &built.builder {
      lock().view.builder = Some(version.clone());
   }

   let previous = crate::source(&entry.plugin);
   // Uninstalled while it built: the build must not bring it back.
   if current.is_some() && previous.is_none() {
      log::warn!("[equicord] {} was removed during its build; not saving it", entry.plugin);
      return Err("removed");
   }
   let before = previous
      .as_deref()
      .and_then(|source| installed(&Header::from(source)));
   // Same sources, same builder: saving would only restart it.
   if before
      .as_ref()
      .is_some_and(|before| before.same_build(&built))
   {
      set_checked(&entry.plugin, Some(&tag));
      return Ok(Done::UpToDate(entry.name.clone()));
   }

   // Nothing gets rights the user has not seen: a fresh install shows all it
   // reaches, an update what it reaches past the copy it replaces.
   let rights = new_rights(&source, previous.as_deref())?;
   if rights.iter().any(|right| !approved.contains(right)) {
      let name = entry.name.clone();
      result.source = source;
      *HELD.lock().unwrap_or_else(PoisonError::into_inner) = Some((entry.plugin.clone(), tag, result));
      return Ok(Done::Asks { name, rights });
   }

   let saved = saved_state(&entry.plugin);
   // A fresh build that starts off (it sends, writes or reaches the web)
   // stays off until the user turns it on, also over a plugin of the same
   // name that was not an Equicord build.
   match crate::save_source_as(&entry.plugin, source, !header.default_off, before.is_none()) {
      Ok(()) => {},
      Err(Error::PluginStart { error, .. }) => {
         log::error!("[equicord] {} threw on start: {error}", entry.plugin);
         if restore_saved(&entry.plugin, previous.is_some(), saved) {
            return Err("old-failed");
         }
         return Err(start_failure(before.is_some(), previous.is_some()));
      },
      Err(err @ Error::PluginNotSaved { .. }) => {
         log::error!("[equicord] saving {}: {err}", entry.plugin);
         if restore_saved(&entry.plugin, previous.is_some(), saved) {
            return Err("old-failed");
         }
         return Err("internal");
      },
      Err(err) => {
         log::error!("[equicord] saving {}: {err}", entry.plugin);
         return Err("internal");
      },
   }
   let (on, crashed) = watch_start(&entry.plugin);
   if let Some(error) = crashed {
      log::error!("[equicord] {} failed on start: {error}", entry.plugin);
      return Err(roll_back(&entry.plugin, previous, before.is_some(), saved, &error));
   }
   set_checked(&entry.plugin, None);
   let name = entry.name.clone();
   Ok(if before.is_some() {
      Done::Updated { name, on }
   } else {
      Done::Installed { name, on }
   })
}

/// Puts `plugin`'s storage and settings back as `saved` after the engine
/// already put its code back over a build that ran but was not kept. Old
/// code running again (`had_old`) runs over data the build may have written,
/// so it is stopped while the old data goes back, then started on it.
/// Returns whether that old code failed on start too and was stopped.
fn restore_saved(plugin: &str, had_old: bool, saved: Saved) -> bool {
   let running = had_old
      && crate::plugins()
         .iter()
         .any(|info| info.name == plugin && info.state.is_on());
   if running && let Some(engine) = crate::engine() {
      engine.stop(plugin);
   }
   restore_storage(plugin, saved.storage);
   if let Some(engine) = crate::engine() {
      engine.restore_choices(plugin, saved.choices);
   }
   if running {
      if let Some(mut engine) = crate::engine() {
         engine.reload(plugin);
      }
      return stop_old_if_failed(plugin);
   }
   false
}

/// Runs the builder on `entry` from release `tag`, whose source files are
/// `files`. The error is a failure code.
fn build(entry: &Entry, tag: &str, files: &str) -> Result<BuildResult, &'static str> {
   let request = list::request(entry, tag, files, &LIMITS);
   let cancel = Arc::clone(&CANCEL.lock().unwrap_or_else(PoisonError::into_inner));
   let json = builder::build(
      BUILDER,
      request,
      fetcher(),
      builder::LIMITS,
      cancel,
   )
   .map_err(|err: BuildError| {
      log::error!("[equicord] {}: {err}", entry.plugin);
      err.code()
   })?;
   let result = BuildResult::parse(&json).ok_or_else(|| {
      log::error!(
         "[equicord] {}: the builder's answer is not a result: {}",
         entry.plugin,
         list::cut(&json, 300)
      );
      "internal"
   })?;
   if !result.ok {
      log::warn!(
         "[equicord] {} failed at {} ({}): {}",
         entry.plugin,
         result.step,
         result.code,
         list::cut(&result.detail, 300)
      );
      let code = code_of(&result.code);
      if code == "not-in-release" {
         forget_files(tag);
      }
      return Err(code);
   }
   log::info!(
      "[equicord] built {} from {} files, {} bytes, reaches [{}], stubs: [{}]",
      entry.plugin,
      result.files,
      result.source.len(),
      result.permissions.join(" "),
      result.stubs.join(", ")
   );
   Ok(result)
}

/// The platform fetcher, asking raw.githubusercontent.com for a source file
/// jsDelivr's CDN did not serve (no answer or a 5xx).
fn fetcher() -> builder::Fetcher {
   let platform = builder::platform_fetcher();
   Arc::new(move |url: &str| {
      let first = platform(url);
      let failed = match &first {
         Ok((status, _)) => *status >= 500,
         Err(err) => !err.contains("larger than"),
      };
      match list::raw_github_url(url) {
         Some(raw) if failed => {
            log::warn!("[equicord] {url} failed, trying {raw}");
            platform(&raw).or(first)
         },
         _ => first,
      }
   })
}

/// Fails as "renamed" when the plugin `result` built is installed already
/// under the name it had before Equicord renamed it.
fn former_copy(entry: &Entry, result: &BuildResult) -> Result<(), &'static str> {
   let entries = lock().view.entries.clone();
   let plugins = crate::plugins();
   let old = list::former_copy(
      &result.name,
      &result.formerly,
      orphans(&plugins, &entries)
         .filter(|plugin| plugin.name != entry.plugin)
         .map(|plugin| (plugin.name.as_str(), plugin.header.name.as_deref())),
   );
   if let Some(old) = old {
      log::warn!("[equicord] {} is installed as {old} already", entry.plugin);
      let shown = plugins
         .iter()
         .find(|plugin| plugin.name == old)
         .map_or(old, PluginInfo::shown)
         .to_owned();
      *RENAMED.lock().unwrap_or_else(PoisonError::into_inner) = Some((old.to_owned(), shown));
      return Err("renamed");
   }
   Ok(())
}

/// Whether plugin `name` runs, and the error it failed with on start, if any:
/// an async `start()` gets [`START_WATCH`] to report through `phoenix.fail`.
fn watch_start(name: &str) -> (bool, Option<String>) {
   let started = Instant::now();
   loop {
      let plugin = crate::plugins()
         .into_iter()
         .find(|plugin| plugin.name == name);
      let on = plugin.as_ref().is_some_and(|plugin| plugin.state.is_on());
      let error = list::start_crash(
         on,
         plugin.and_then(|plugin| plugin.state.error().map(str::to_owned)),
      );
      if !on || error.is_some() || started.elapsed() >= START_WATCH {
         return (on, error);
      }
      std::thread::sleep(Duration::from_millis(100));
   }
}

/// A plugin's data from before a build was saved over it.
struct Saved {
   storage: Snapshot,
   choices: Option<BTreeMap<String, Chosen>>,
   /// Whether its switch was on.
   on:      bool,
}

/// A plugin's storage file as it was before a build was saved over it.
#[derive(Debug, PartialEq, Eq)]
enum Snapshot {
   /// It had none.
   Missing,
   Bytes(Vec<u8>),
   /// It could not be read (held open, say), so a rollback leaves it alone.
   Unreadable,
}

impl Snapshot {
   fn of(read: std::io::Result<Vec<u8>>) -> Self {
      match read {
         Ok(bytes) => Self::Bytes(bytes),
         Err(err) if err.kind() == std::io::ErrorKind::NotFound => Self::Missing,
         Err(_) => Self::Unreadable,
      }
   }
}

/// `plugin`'s storage file as it is now.
fn storage_snapshot(plugin: &str) -> Snapshot {
   let Some(state) = crate::state() else {
      return Snapshot::Unreadable;
   };
   let path = state.storage_path(plugin);
   let snapshot = Snapshot::of(fs::read(&path));
   if snapshot == Snapshot::Unreadable {
      log::warn!("[equicord] couldn't read {}; a rollback will leave it as it is", path.display());
   }
   snapshot
}

/// Puts `plugin`'s storage file back as `snapshot`: its bytes, no file, or,
/// when it could not be read, as it is.
/// Callers stop the plugin first: a loaded plugin keeps the file in memory
/// and would write that back; the file is read again on its next load.
fn restore_storage(plugin: &str, snapshot: Snapshot) {
   let Some(state) = crate::state() else {
      return;
   };
   let path = state.storage_path(plugin);
   if let Err(err) = put_storage_back(&path, snapshot) {
      log::warn!("[equicord] {}: {err}", path.display());
   }
}

fn put_storage_back(path: &std::path::Path, snapshot: Snapshot) -> std::io::Result<()> {
   match snapshot {
      Snapshot::Bytes(bytes) => crate::atomic_file::replace(path, &bytes),
      Snapshot::Missing => {
         match fs::remove_file(path) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err),
            _ => Ok(()),
         }
      },
      Snapshot::Unreadable => Ok(()),
   }
}

/// Puts back what was there before a build that failed on start: the old
/// code (`previous`) with its switch, or for a fresh install no plugin, and
/// its storage and settings as they were. `error` is what the build failed with. Returns
/// the failure code.
///
/// What can't be put back (its file is held open, say) leaves the crashed
/// build in place, so it is turned off and saved off instead: nothing of it
/// runs now or next launch.
fn roll_back(
   plugin: &str,
   previous: Option<String>,
   update: bool,
   saved: Saved,
   error: &str,
) -> &'static str {
   let Some(old) = previous else {
      if let Err(err) = crate::uninstall(plugin) {
         log::error!("[equicord] removing {plugin}: {err}");
         crate::set_enabled(plugin, false);
         restore_storage(plugin, saved.storage);
         return "start-failed-off";
      }
      restore_storage(plugin, saved.storage);
      return "start-failed";
   };
   // The failed build's cleanups may still write its storage and settings,
   // so they run first; the old data goes back before the old code starts.
   // Marked failed, so old code that fails to start too is kept instead of
   // the engine putting the crashed build back.
   if let Some(mut engine) = crate::engine() {
      engine.stop_failed(plugin, error);
   }
   restore_storage(plugin, saved.storage);
   if let Some(engine) = crate::engine() {
      engine.restore_choices(plugin, saved.choices);
   }
   // Its own switch, not the crashed build's: a plugin the user had off
   // stays off.
   if let Err(err) = crate::save_source_as(plugin, old, saved.on, true) {
      // The crashed build is what runs and what is on disk again.
      log::error!("[equicord] restoring {plugin}: {err}");
      crate::set_enabled(plugin, false);
      return "start-failed-off";
   }
   if stop_old_if_failed(plugin) {
      return "old-failed";
   }
   if update {
      "start-failed-update"
   } else {
      "start-failed-replaced"
   }
}

/// Watches the old code just started again for `plugin` after a build failed.
/// Old code that fails on start too (it throws, or its async `start()`
/// reports a failure) is stopped and kept shown as failed, so nothing it
/// registered before failing stays running. Returns whether it failed.
fn stop_old_if_failed(plugin: &str) -> bool {
   let (_, Some(error)) = watch_start(plugin) else {
      return false;
   };
   if let Some(mut engine) = crate::engine() {
      engine.stop_failed(plugin, &error);
   }
   log::error!("[equicord] the kept version of {plugin} failed on start too and was stopped: {error}");
   true
}

/// Removes the installed build `plugin` and what was remembered about it.
pub fn uninstall(plugin: &str) -> Result<(), Error> {
   if BUSY.load(Ordering::Acquire) {
      log::info!("[equicord] removing {plugin} while a build runs");
   }
   crate::uninstall(plugin)?;
   set_checked(plugin, None);
   Ok(())
}

/// Turns `plugin` on or off. A plugin turned on that fails to start (now, or
/// within [`START_WATCH`] for an async `start()`) is turned off again, and
/// its error returned.
///
/// Blocks for up to [`START_WATCH`]: runs off Discord's UI thread.
pub fn set_enabled(plugin: &str, on: bool) -> Result<(), TurnOnError> {
   crate::set_enabled(plugin, on);
   if !on {
      return Ok(());
   }
   let (running, crashed) = watch_start(plugin);
   if let Some(error) = crashed {
      crate::set_enabled(plugin, false);
      log::error!("[equicord] {plugin} failed on start and was turned off: {error}");
      return Err(TurnOnError::Crashed(error));
   }
   if !running {
      log::warn!("[equicord] {plugin} could not be turned on");
      return Err(TurnOnError::NotRunning);
   }
   Ok(())
}

/// Why [`set_enabled`] could not turn a plugin on.
#[derive(Debug)]
pub enum TurnOnError {
   /// It threw on start and was turned off again; its error.
   Crashed(String),
   /// It is not running, though nothing crashed (the runtime is not up, or
   /// the plugin is gone).
   NotRunning,
}

/// Stops every Equicord build whose start failed in this run, so none is
/// left half running.
///
/// Its switch stays on and is not saved: a start that
/// failed only because of startup timing gets another try next launch.
/// Returns each one's shown name and error.
#[must_use]
pub fn turn_off_failed() -> Vec<(String, String)> {
   let failed = crate::plugins()
      .into_iter()
      .filter(|plugin| plugin.header.from_equicord())
      .filter_map(|plugin| {
         let error = plugin.state.error()?.to_owned();
         Some((plugin.name.clone(), plugin.shown().to_owned(), error))
      })
      .collect::<Vec<_>>();
   if failed.is_empty() {
      return Vec::new();
   }
   let Some(mut engine) = crate::engine() else {
      return Vec::new();
   };
   // Stopping clears the phoenix.fail report that marked it failed, so the
   // engine keeps the error on the plugin itself: its row must not look on
   // and healthy while nothing of it runs.
   failed
      .into_iter()
      .map(|(name, shown, error)| {
         engine.stop_failed(&name, &error);
         log::error!("[equicord] {name} failed on start and was stopped for this run: {error}");
         (shown, error)
      })
      .collect()
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn the_embedded_assets_agree() {
      let version = builder_version().expect("the builder names its version");
      assert!(version.starts_with("2."), "{version}");
      assert!(table_commit().is_some());
      let entries = builtin();
      assert_eq!(entries.len(), 400);
      let names = entries.iter().map(|entry| entry.plugin.as_str()).collect::<HashSet<_>>();
      assert_eq!(names.len(), entries.len(), "every plugin name is unique");
   }

   #[test]
   fn owning_and_failures() {
      let entries = builtin();
      let entry = entries.iter().find(|entry| entry.name == "GoogleThat").expect("listed");
      assert!(owns(entry, None));
      let mut foreign = PluginInfo {
         name:        entry.plugin.clone(),
         state:       crate::PluginState::On,
         installed:   true,
         header:      Header::default(),
         settings:    Vec::new(),
         permissions: Vec::new(),
      };
      assert!(!owns(entry, Some(&foreign)), "a hand-made plugin of that name");
      foreign.header.source = Some(list::source_line(&entry.file_path, "2026-12-04"));
      assert!(owns(entry, Some(&foreign)));
      assert_eq!(code_of("link"), "link");
      assert_eq!(code_of("weird"), "internal");
      assert!(failure("start-failed").about_plugin());
      assert!(!failure("busy").about_plugin());
      assert!(failure("old-failed").about_plugin());
   }

   #[test]
   fn a_storage_file_that_could_not_be_read_is_left_alone() {
      use std::io::{Error as IoError, ErrorKind};
      assert_eq!(Snapshot::of(Ok(b"{}".to_vec())), Snapshot::Bytes(b"{}".to_vec()));
      assert_eq!(Snapshot::of(Err(IoError::from(ErrorKind::NotFound))), Snapshot::Missing);
      assert_eq!(
         Snapshot::of(Err(IoError::from(ErrorKind::PermissionDenied))),
         Snapshot::Unreadable
      );

      let dir = std::env::temp_dir().join(format!("phoenix-eq-storage-{}", std::process::id()));
      fs::create_dir_all(&dir).expect("temp dir");
      let path = dir.join("X.json");
      fs::write(&path, b"kept").expect("write");
      put_storage_back(&path, Snapshot::Unreadable).expect("left alone");
      assert_eq!(fs::read(&path).expect("still there"), b"kept");
      put_storage_back(&path, Snapshot::Bytes(b"old".to_vec())).expect("replaced");
      assert_eq!(fs::read(&path).expect("put back"), b"old");
      put_storage_back(&path, Snapshot::Missing).expect("removed");
      assert!(!path.exists());
      put_storage_back(&path, Snapshot::Missing).expect("already gone");
      let _ = fs::remove_dir_all(&dir);
   }
}
