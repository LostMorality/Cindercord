//! Android website selections, the desktop default set and migration of
//! plugins embedded by older patchers. Completion belongs to app data so
//! removing an installed file never opts it in again.

use std::{
   collections::BTreeMap,
   fs,
   io::ErrorKind,
   path::{
      Path,
      PathBuf,
   },
   sync::{
      Mutex,
      MutexGuard,
      PoisonError,
   },
   thread,
};

use crate::{
   Code,
   Error,
   Header,
   Plugin,
   atomic_file,
   io_error,
   update::{
      Site,
      newer_version,
   },
};

const RECORD: &str = "initial-plugins.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
enum Status {
   Pending,
   Complete,
}

type Record = BTreeMap<String, Status>;

/// Serialize the final file operation with manual installs, updates and
/// removals. Network access and permission prompts run outside this lock.
pub(crate) fn file_lock() -> MutexGuard<'static, ()> {
   static FILES: Mutex<()> = Mutex::new(());
   FILES.lock().unwrap_or_else(PoisonError::into_inner)
}

fn record(home: &Path) -> Result<Record, Error> {
   let path = home.join(RECORD);
   match fs::read(&path) {
      Ok(bytes) => {
         serde_json::from_slice(&bytes).map_err(|err| Error::PluginSetup(err.to_string()))
      },
      Err(err) if err.kind() == ErrorKind::NotFound => Ok(Record::new()),
      Err(err) => Err(io_error(&path)(err)),
   }
}

fn save(home: &Path, entries: &Record) -> Result<(), Error> {
   let path = home.join(RECORD);
   let bytes = serde_json::to_vec(entries).map_err(|err| Error::PluginSetup(err.to_string()))?;
   atomic_file::write_if_changed(&path, &bytes).map_err(io_error(&path))
}

fn present(home: &Path, name: &str) -> Result<bool, Error> {
   for ext in ["js", "wasm"] {
      let path = home.join("plugins").join(format!("{name}.{ext}"));
      if path.try_exists().map_err(io_error(&path))? {
         return Ok(true);
      }
   }
   Ok(false)
}

/// The file plugin `name` runs from in `home/plugins`, and the version it
/// declares.
fn installed(home: &Path, name: &str) -> Result<Option<(PathBuf, Option<String>)>, Error> {
   for ext in ["wasm", "js"] {
      let path = home.join("plugins").join(format!("{name}.{ext}"));
      let bytes = match fs::read(&path) {
         Ok(bytes) => bytes,
         Err(err) if err.kind() == ErrorKind::NotFound => continue,
         Err(err) => return Err(io_error(&path)(err)),
      };
      let version = if ext == "wasm" {
         crate::wasm::version_of(&bytes)
      } else {
         std::str::from_utf8(&bytes)
            .ok()
            .and_then(|source| Header::from(source).version)
      };
      return Ok(Some((path, version)));
   }
   Ok(None)
}

fn catalog_name(name: &str) -> bool {
   !name.is_empty()
      && name
         .bytes()
         .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// Called before either engine scans the plugin directory. Existing local
/// copies take precedence even when a plugin switched between JS and Wasm.
pub fn prepare(home: &Path, selected: Vec<String>, legacy: Vec<Plugin>) -> Result<(), Error> {
   if selected.is_empty() && legacy.is_empty() {
      return Ok(());
   }
   let _guard = file_lock();
   let mut entries = record(home)?;
   for name in selected {
      if !catalog_name(&name) {
         return Err(Error::PluginSetup("invalid catalog plugin name".into()));
      }
      let status = entries.entry(name.clone()).or_insert(Status::Pending);
      if *status == Status::Pending && present(home, &name)? {
         *status = Status::Complete;
      }
   }
   for Plugin { name, code } in legacy {
      if name.is_empty() || name.contains(['/', '\\', '\0']) || matches!(name.as_str(), "." | "..")
      {
         return Err(Error::PluginSetup("invalid embedded plugin name".into()));
      }
      let (ext, version, bytes) = match code {
         Code::Js(source) => {
            (
               "js",
               Header::from(source.as_str()).version,
               source.into_bytes(),
            )
         },
         Code::Wasm(bytes) => ("wasm", crate::wasm::version_of(&bytes), bytes),
      };
      let stale = match installed(home, &name)? {
         None if entries.get(&name) == Some(&Status::Complete) => continue,
         None => None,
         Some((existing, existing_version)) => {
            let newer = version
               .as_deref()
               .zip(existing_version.as_deref())
               .and_then(|(embedded, existing)| newer_version(embedded, existing));
            if newer != Some(true) {
               entries.insert(name, Status::Complete);
               continue;
            }
            log::info!("{name} {existing_version:?} replaced by the embedded {version:?}");
            Some(existing)
         },
      };
      let path = home.join("plugins").join(format!("{name}.{ext}"));
      atomic_file::replace(&path, &bytes).map_err(io_error(&path))?;
      if let Some(stale) = stale.filter(|stale| *stale != path) {
         fs::remove_file(&stale).map_err(io_error(&stale))?;
      }
      entries.insert(name, Status::Complete);
   }
   save(home, &entries)
}

/// Catalog plugins a desktop install starts with, the ports of the Equicord
/// plugins a desktop user expects out of the box.
///
/// Each is offered once:
/// uninstalling one marks it complete, so it never comes back on its own.
pub const DESKTOP_DEFAULTS: &[&str] = &[
   "call-timer",
   "disable-call-idle",
   "favorite-anything",
   "game-activity-toggle",
   "gif-provider-switcher",
   "global-badges",
   "message-logger",
   "more-quick-reactions",
   "new-guild-settings",
   "permissions-viewer",
   "platform-indicators",
   "questify",
   "read-all",
   "relationship-notifier",
   "reviewdb",
   "show-timeout-duration",
   "silent-typing",
   "spotify-tweaks",
   "valid-user",
   "view-icons",
];

/// Plugins built with `// @enabled false` that a desktop install turns on
/// once. A later switch by the user, either way, is never overridden.
pub const DESKTOP_ENABLED: &[&str] = &["eq-PingNotifications", "eq-ShowMessageEmbeds"];

/// Record key that marks a [`DESKTOP_ENABLED`] entry as applied. The colon
/// keeps it apart from catalog names, which never contain one.
fn enabled_key(name: &str) -> String {
   format!("enabled:{name}")
}

/// Desktop counterpart of the Android selection: queues [`DESKTOP_DEFAULTS`]
/// for [`start_downloads`] and applies [`DESKTOP_ENABLED`]. Called before
/// either engine scans the plugin directory or reads `plugins.json`.
pub fn prepare_desktop(home: &Path) -> Result<(), Error> {
   prepare(
      home,
      DESKTOP_DEFAULTS
         .iter()
         .map(|&name| name.to_owned())
         .collect(),
      Vec::new(),
   )?;
   enable_once(home, DESKTOP_ENABLED)
}

/// Adds each of `names` to `plugins.json`'s `enabled` list unless the user
/// already chose either way, once per name.
fn enable_once(home: &Path, names: &[&str]) -> Result<(), Error> {
   let _guard = file_lock();
   let mut entries = record(home)?;
   let todo: Vec<&str> = names
      .iter()
      .copied()
      .filter(|name| !entries.contains_key(&enabled_key(name)))
      .collect();
   if todo.is_empty() {
      return Ok(());
   }
   let path = home.join("plugins.json");
   let mut choices = match fs::read(&path) {
      Ok(bytes) => {
         serde_json::from_slice::<serde_json::Value>(&bytes)
            .map_err(|err| Error::PluginSetup(format!("plugins.json: {err}")))?
      },
      Err(err) if err.kind() == ErrorKind::NotFound => serde_json::json!({}),
      Err(err) => return Err(io_error(&path)(err)),
   };
   let Some(object) = choices.as_object_mut() else {
      return Err(Error::PluginSetup("plugins.json is not an object".into()));
   };
   let listed = |object: &serde_json::Map<String, serde_json::Value>, key: &str, name: &str| {
      object
         .get(key)
         .and_then(serde_json::Value::as_array)
         .is_some_and(|list| list.iter().any(|item| item.as_str() == Some(name)))
   };
   let mut changed = false;
   for &name in &todo {
      if !listed(object, "enabled", name) && !listed(object, "disabled", name) {
         let list = object
            .entry("enabled")
            .or_insert_with(|| serde_json::Value::Array(Vec::new()));
         let Some(list) = list.as_array_mut() else {
            return Err(Error::PluginSetup(
               "plugins.json enabled is not a list".into(),
            ));
         };
         list.push(serde_json::Value::String(name.to_owned()));
         list.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
         changed = true;
      }
   }
   if changed {
      let bytes =
         serde_json::to_vec(&choices).map_err(|err| Error::PluginSetup(err.to_string()))?;
      atomic_file::replace(&path, &bytes).map_err(io_error(&path))?;
   }
   for name in todo {
      entries.insert(enabled_key(name), Status::Complete);
   }
   save(home, &entries)
}

/// A manual removal supersedes an outstanding first-launch download.
pub(crate) fn finish_pending(home: &Path, name: &str) -> Result<(), Error> {
   let mut entries = record(home)?;
   if entries.get(name) == Some(&Status::Pending) {
      entries.insert(name.to_owned(), Status::Complete);
      save(home, &entries)?;
   }
   Ok(())
}

fn finish_download(
   home: &Path,
   name: &str,
   install: impl FnOnce() -> Result<(), Error>,
) -> Result<(), Error> {
   let _guard = file_lock();
   let mut entries = record(home)?;
   if entries.get(name) != Some(&Status::Pending) {
      return Ok(());
   }
   if !present(home, name)? {
      install()?;
      log::info!("installed selected plugin {name}");
   }
   entries.insert(name.to_owned(), Status::Complete);
   save(home, &entries)
}

fn download_pending(home: &Path) -> Result<(), String> {
   let entries = record(home).map_err(|err| err.to_string())?;
   let mut pending = entries
      .into_iter()
      .filter(|(_, status)| *status == Status::Pending)
      .peekable();
   if pending.peek().is_none() {
      return Ok(());
   }
   let site = Site::fetch()?;
   for (name, _) in pending {
      if !catalog_name(&name) {
         log::warn!("skipping invalid pending catalog plugin name");
         continue;
      }
      let result = site.selected(&name).and_then(|code| {
         finish_download(home, &name, || {
            match code {
               Code::Js(source) => {
                  crate::installer::check(&name, &source)?;
                  let choices = crate::wasm::choices(&home.join("plugins.json"), &name)
                     .map_err(Error::Wasm)?;
                  let enabled = choices
                     .enabled
                     .unwrap_or_else(|| !crate::Header::from(source.as_str()).default_off);
                  crate::save_source_locked(&name, source, enabled)
               },
               Code::Wasm(bytes) => crate::save_wasm_locked(&name, &bytes),
            }
         })
         .map_err(|err| err.to_string())
      });
      match result {
         Ok(()) => crate::refresh_settings(),
         Err(err) => log::warn!("initial plugin {name}: {err}, will retry on next launch"),
      }
   }
   Ok(())
}

/// Resume after both engines are ready, including after an offline first
/// launch.
pub fn start_downloads() {
   let Some(state) = crate::state() else { return };
   if state.home.join(RECORD).is_file() {
      thread::spawn(move || {
         if let Err(err) = download_pending(&state.home) {
            log::warn!("initial plugins: {err}, will retry on next launch");
         }
      });
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn selections_survive_offline_start_and_uninstall_wins_over_a_download() {
      let home = std::env::temp_dir().join(format!("sunbird-selected-{}", std::process::id()));
      let name = "no-haptics";
      let setup = || prepare(&home, vec![name.to_owned()], Vec::new()).unwrap();
      setup();
      assert!(finish_download(&home, name, || Err(Error::NotStarted)).is_err());
      setup();
      let path = home.join("plugins/no-haptics.wasm");
      finish_download(&home, name, || {
         atomic_file::replace(&path, b"fixture").map_err(io_error(&path))
      })
      .unwrap();
      fs::remove_file(&path).unwrap();
      setup();
      finish_download(&home, name, || panic!("restored after uninstall")).unwrap();
      assert!(!path.exists());

      prepare(&home, vec!["manual".into()], Vec::new()).unwrap();
      finish_pending(&home, "manual").unwrap();
      finish_download(&home, "manual", || {
         panic!("uninstall lost to a pending download")
      })
      .unwrap();
      assert!(prepare(&home, vec!["../bad".into()], Vec::new()).is_err());
      fs::remove_dir_all(home).unwrap();
   }

   #[test]
   fn desktop_defaults_queue_once_and_enable_respects_user_choices() {
      let home = std::env::temp_dir().join(format!("sunbird-desktop-{}", std::process::id()));
      let choices = home.join("plugins.json");
      atomic_file::replace(
         &choices,
         br#"{"disabled":["eq-ShowMessageEmbeds"],"enabled":["quest-runner"],"staff":false}"#,
      )
      .unwrap();
      let present = home.join("plugins/read-all.wasm");
      atomic_file::replace(&present, b"fixture").unwrap();
      prepare_desktop(&home).unwrap();
      let entries = record(&home).unwrap();
      assert_eq!(entries.get("call-timer"), Some(&Status::Pending));
      assert_eq!(entries.get("read-all"), Some(&Status::Complete));
      assert!(DESKTOP_DEFAULTS.iter().all(|name| catalog_name(name)));
      let saved: serde_json::Value = serde_json::from_slice(&fs::read(&choices).unwrap()).unwrap();
      assert_eq!(
         saved["enabled"],
         serde_json::json!(["eq-PingNotifications", "quest-runner"])
      );
      assert_eq!(
         saved["disabled"],
         serde_json::json!(["eq-ShowMessageEmbeds"])
      );
      assert_eq!(saved["staff"], serde_json::json!(false));

      // The user turns it off and uninstalls a default: neither comes back.
      atomic_file::replace(&choices, br#"{"disabled":["eq-PingNotifications"]}"#).unwrap();
      finish_pending(&home, "call-timer").unwrap();
      prepare_desktop(&home).unwrap();
      let saved: serde_json::Value = serde_json::from_slice(&fs::read(&choices).unwrap()).unwrap();
      assert_eq!(
         saved,
         serde_json::json!({"disabled": ["eq-PingNotifications"]})
      );
      assert_eq!(
         record(&home).unwrap().get("call-timer"),
         Some(&Status::Complete)
      );
      fs::remove_dir_all(home).unwrap();
   }

   #[test]
   fn legacy_files_migrate_once_and_preserve_existing_overrides() {
      let home = std::env::temp_dir().join(format!("sunbird-legacy-{}", std::process::id()));
      let local = home.join("plugins/override.js");
      atomic_file::replace(&local, b"local edit").unwrap();
      let migrate = || {
         let plugin = |name: &str| {
            Plugin {
               name: name.into(),
               code: Code::Wasm(vec![1, 2]),
            }
         };
         prepare(&home, Vec::new(), vec![
            plugin("legacy"),
            plugin("override"),
         ])
         .unwrap();
      };
      migrate();
      let saved = home.join("plugins/legacy.wasm");
      assert_eq!(fs::read(&saved).unwrap(), [1, 2]);
      assert_eq!(fs::read(&local).unwrap(), b"local edit");
      assert!(!home.join("plugins/override.wasm").exists());
      fs::remove_file(&saved).unwrap();
      migrate();
      assert!(!saved.exists());
      fs::remove_dir_all(home).unwrap();
   }
}
