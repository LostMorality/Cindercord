//! Brings settings over from the Equicord client's `settings.json`, once
//! each, before the plugins load: those a ported plugin keeps in its own
//! storage, its settings page's switches, which `plugins.json` keeps, and
//! those of each installed `eq-` shim into `plugins.json`. What the plugins
//! keep in the browser's database instead comes over in [`data`].
//! Equicord's files are only read.

mod bytes;
mod data;
#[cfg(test)]
mod fixture;
mod indexed_db;
mod leveldb;
mod snappy;
mod structured_clone;

use std::{
   collections::{
      BTreeMap,
      BTreeSet,
   },
   fs,
   io::{
      BufRead,
      BufReader,
   },
   path::Path,
};

use serde_json::{
   Map,
   Value,
};

/// Where a port keeps a setting.
#[derive(Clone, Copy)]
enum Target {
   /// Its storage file, `storage/<plugin>.json`.
   Storage,
   /// Its settings page, under `settings.<plugin>` in `plugins.json`.
   Setting,
}

/// One setting to bring over.
struct Import {
   /// The ported plugin.
   plugin:   &'static str,
   target:   Target,
   /// The key it keeps the setting under.
   key:      &'static str,
   /// The Equicord plugin's name in `settings.json`'s `plugins`.
   equicord: &'static str,
   /// The setting there.
   setting:  &'static str,
   /// The JSON the port stores for Equicord's value, `None` for one it
   /// can't use.
   convert:  fn(&Value) -> Option<Value>,
   /// The port's default for the setting. Its settings page saves every
   /// switch, so one still at its default was never set by him and does not
   /// stop the import.
   default:  Option<bool>,
}

/// An `EquiTweaks` switch the port has, under the same name.
const fn tweak(key: &'static str) -> Import {
   Import {
      plugin: "equi-tweaks",
      target: Target::Setting,
      key,
      equicord: "EquiTweaks",
      setting: key,
      convert: switch,
      default: Some(false),
   }
}

const IMPORTS: [Import; 13] = [
   Import {
      plugin:   "greet-sticker-picker-plus",
      target:   Target::Storage,
      key:      "defaultSticker",
      equicord: "GreetStickerPicker+",
      setting:  "defaultStickerId",
      convert:  snowflake,
      default:  None,
   },
   tweak("noBulletPoints"),
   tweak("noOnboarding"),
   tweak("noModalAnimation"),
   tweak("noMirroredCamera"),
   tweak("removeActivitySection"),
   tweak("showAllBadges"),
   tweak("hideVoiceIndicatorForMutedChannels"),
   tweak("removeChannelSuggestions"),
   tweak("disableAdoptTagPrompt"),
   tweak("restoreFileDownloadButton"),
   tweak("forceRoleIcon"),
   tweak("accountStandingButton"),
];

/// The file under phoenix's home listing the imports done, as
/// `<plugin>/<key>`, so a setting cleared later is never brought back.
/// Deleting it offers everything again.
const DONE_FILE: &str = "equicord-imports.json";

/// A Discord id, as a string of digits.
fn snowflake(value: &Value) -> Option<Value> {
   let id = match value {
      Value::String(id) => id.trim().to_owned(),
      Value::Number(id) => id.as_u64()?.to_string(),
      _ => return None,
   };
   (!id.is_empty() && id.len() <= 20 && id.bytes().all(|byte| byte.is_ascii_digit()) && id != "0")
      .then_some(Value::String(id))
}

/// A switch's value.
fn switch(value: &Value) -> Option<Value> {
   value.as_bool().map(Value::Bool)
}

/// Equicord's `settings.json`, if it has one.
fn equicord_settings() -> Option<Value> {
   let root = phoenix_themes::equicord::equicord_dir()?;
   let bytes = fs::read(root.join("settings").join("settings.json")).ok()?;
   serde_json::from_slice(&bytes)
      .inspect_err(|_| log::warn!("equicord import: Equicord's settings.json is not JSON"))
      .ok()
}

/// Runs every import not done yet, from Equicord's settings and the database
/// of each Electron client, if there are any.
pub fn run(home: &Path) {
   let done_path = home.join(DONE_FILE);
   let mut done = fs::read(&done_path)
      .ok()
      .and_then(|bytes| serde_json::from_slice::<BTreeSet<String>>(&bytes).ok())
      .unwrap_or_default();
   let before = done.clone();
   let settings = equicord_settings();
   if let Some(settings) = &settings {
      plugin_settings(home, settings, &mut done);
      shim_settings(home, settings, &mut done);
   }
   data::run(home, settings.as_ref(), &mut done);
   if done != before
      && let Ok(json) = serde_json::to_vec(&done)
      && let Err(err) = write(&done_path, &json)
   {
      log::warn!("equicord import: {}: {err}", done_path.display());
   }
}

/// Runs the [`IMPORTS`] not in `done` from Equicord's `settings`.
fn plugin_settings(home: &Path, settings: &Value, done: &mut BTreeSet<String>) {
   for import in &IMPORTS {
      let name = format!("{}/{}", import.plugin, import.key);
      if done.contains(&name) {
         continue;
      }
      let Some(value) = settings
         .get("plugins")
         .and_then(|plugins| plugins.get(import.equicord))
         .and_then(|plugin| plugin.get(import.setting))
         .and_then(import.convert)
      else {
         continue;
      };
      match store(home, import, value) {
         Ok(true) => {
            log::info!("equicord import: brought {name} over from Equicord");
            done.insert(name);
         },
         Ok(false) => {
            done.insert(name);
         },
         Err(err) => log::warn!("equicord import: {name}: {err}"),
      }
   }
}

/// The `eq-` name an older Equicord tab installed Equicord plugin `name`
/// under; a build without a `@name` line is only matched by it.
fn shim_name(name: &str) -> String {
   let clean = name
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

/// The Equicord plugin an `eq-` build is, from its header's `// @name`
/// line. The file name can't tell: the tab names a build after the plugin's
/// folder (`eq-pingNotifications`), Equicord's settings after the plugin
/// (`PingNotifications`).
fn header_name(path: &Path) -> Option<String> {
   let file = fs::File::open(path).ok()?;
   BufReader::new(file)
      .lines()
      .take(64)
      .map_while(Result::ok)
      .take_while(|line| line.starts_with("//"))
      .find_map(|line| {
         line
            .trim_start_matches('/')
            .trim()
            .strip_prefix("@name")
            .filter(|rest| rest.starts_with(char::is_whitespace))
            .map(|rest| rest.trim().to_owned())
      })
      .filter(|name| !name.is_empty())
}

/// The installed `eq-` builds, by the Equicord plugin each one is.
fn installed_shims(plugins: &Path) -> BTreeMap<String, String> {
   let Ok(entries) = fs::read_dir(plugins) else {
      return BTreeMap::new();
   };
   let mut found = BTreeMap::new();
   for entry in entries.flatten() {
      let Ok(file) = entry.file_name().into_string() else {
         continue;
      };
      let Some(stem) = file.strip_suffix(".js").filter(|stem| stem.starts_with("eq-")) else {
         continue;
      };
      match header_name(&entry.path()) {
         Some(name) => {
            found.insert(name, stem.to_owned());
         },
         None => {
            found
               .entry(stem.trim_start_matches("eq-").to_owned())
               .or_insert_with(|| stem.to_owned());
         },
      }
   }
   found
}

/// An Equicord setting as `plugins.json` stores it: a switch, number, text
/// or list of texts. `None` for anything else, which no shim setting holds.
fn shim_value(value: &Value) -> Option<Value> {
   match value {
      Value::Bool(_) | Value::String(_) => Some(value.clone()),
      Value::Number(number) => number.as_f64().filter(|number| number.is_finite()).map(Value::from),
      Value::Array(items) => items.iter().all(Value::is_string).then(|| value.clone()),
      _ => None,
   }
}

/// Copies the settings of each installed `eq-` plugin from Equicord's
/// `settings` into `plugins.json`, key by key, keeping any the user already
/// set here. Each key is copied once, so one reset later stays reset.
/// Nothing happens before `plugins.json` exists: no shim is installed then.
fn shim_settings(home: &Path, settings: &Value, done: &mut BTreeSet<String>) {
   let Some(equicord) = settings.get("plugins").and_then(Value::as_object) else {
      return;
   };
   let installed = installed_shims(&home.join("plugins"));
   if installed.is_empty() {
      return;
   }
   let path = home.join("plugins.json");
   let Ok(bytes) = fs::read(&path) else {
      return;
   };
   let Ok(Value::Object(mut root)) = serde_json::from_slice::<Value>(&bytes) else {
      log::warn!("equicord import: {} is not a JSON object", path.display());
      return;
   };
   let Value::Object(chosen) = root
      .entry("settings")
      .or_insert_with(|| Value::Object(Map::new()))
   else {
      log::warn!("equicord import: {}'s settings is not an object", path.display());
      return;
   };
   let (mut copied, mut seen) = (0usize, Vec::new());
   for (name, values) in equicord {
      let plugin = match installed.get(name) {
         Some(stem) => stem.clone(),
         None if installed.values().any(|stem| *stem == shim_name(name)) => shim_name(name),
         None => continue,
      };
      let Some(values) = values.as_object() else {
         continue;
      };
      for (key, value) in values {
         let id = format!("{plugin}/{key}");
         if key == "enabled" || done.contains(&id) {
            continue;
         }
         let Some(value) = shim_value(value) else {
            continue;
         };
         let Value::Object(own) = chosen
            .entry(plugin.clone())
            .or_insert_with(|| Value::Object(Map::new()))
         else {
            continue;
         };
         if !own.contains_key(key) {
            own.insert(key.clone(), value);
            copied += 1;
         }
         seen.push(id);
      }
   }
   if copied > 0 {
      let written = serde_json::to_vec(&root)
         .map_err(std::io::Error::other)
         .and_then(|json| write(&path, &json));
      if let Err(err) = written {
         log::warn!("equicord import: {}: {err}", path.display());
         return;
      }
      log::info!("equicord import: brought {copied} Equicord plugin settings over");
   }
   done.extend(seen);
}

/// Sets `import`'s key where its plugin keeps it to `value`, unless the port
/// already holds one. Whether it set it.
fn store(home: &Path, import: &Import, value: Value) -> std::io::Result<bool> {
   let path = match import.target {
      Target::Storage => home.join("storage").join(format!("{}.json", import.plugin)),
      Target::Setting => home.join("plugins.json"),
   };
   let mut stored = match fs::read(&path) {
      Ok(bytes) => {
         serde_json::from_slice::<Map<String, Value>>(&bytes)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?
      },
      Err(err) if err.kind() == std::io::ErrorKind::NotFound => Map::new(),
      Err(err) => return Err(err),
   };
   let invalid = |what: &str| {
      std::io::Error::new(
         std::io::ErrorKind::InvalidData,
         format!("{} {what} is not an object", path.display()),
      )
   };
   let keys = match import.target {
      Target::Storage => &mut stored,
      Target::Setting => {
         stored
            .entry("settings")
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .ok_or_else(|| invalid("settings"))?
            .entry(import.plugin)
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .ok_or_else(|| invalid(import.plugin))?
      },
   };
   let unset = |old: &Value| import.default.is_some_and(|default| *old == Value::Bool(default));
   if keys.get(import.key).is_some_and(|old| !unset(old)) {
      return Ok(false);
   }
   keys.insert(import.key.to_owned(), value);
   if let Some(dir) = path.parent() {
      fs::create_dir_all(dir)?;
   }
   write(&path, &serde_json::to_vec(&stored).map_err(std::io::Error::other)?)?;
   Ok(true)
}

/// Writes `bytes` through a file beside `path`, so a crash never leaves half
/// a file.
fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
   let temp = path.with_extension("json.import");
   fs::write(&temp, bytes)?;
   fs::rename(&temp, path).inspect_err(|_| {
      let _ = fs::remove_file(&temp);
   })
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn snowflakes_only() {
      assert_eq!(
         snowflake(&Value::from("1545400094700998736")),
         Some(Value::from("1545400094700998736"))
      );
      assert_eq!(
         snowflake(&Value::from(42u64)),
         Some(Value::from("42"))
      );
      assert_eq!(snowflake(&Value::from("")), None);
      assert_eq!(snowflake(&Value::from("12a")), None);
      assert_eq!(snowflake(&Value::from("0")), None);
      assert_eq!(snowflake(&Value::Null), None);
   }

   #[test]
   fn shim_settings_fill_only_unset_keys() {
      let home = std::env::temp_dir().join(format!("equicord-shim-import-{}", std::process::id()));
      let _ = fs::remove_dir_all(&home);
      fs::create_dir_all(home.join("plugins")).unwrap();
      // Named after the folder, as the tab installs it now.
      fs::write(
         home.join("plugins").join("eq-pingNotifications.js"),
         "// @name PingNotifications\n// @version 1\n\"use strict\";\n// @name Wrong\n",
      )
      .unwrap();
      // An older build without a header, named after the plugin.
      fs::write(home.join("plugins").join("eq-NoTrack.js"), "\"use strict\";").unwrap();
      fs::write(
         home.join("plugins.json"),
         r#"{"enabled":["eq-pingNotifications"],"settings":{"eq-pingNotifications":{"showInActive":true}}}"#,
      )
      .unwrap();
      let settings = serde_json::json!({"plugins": {
         "PingNotifications": {"enabled": true, "dms": false, "ignoreMuted": false, "showInActive": false, "odd": {"a": 1}},
         "NoTrack": {"enabled": true, "disableAnalytics": false},
         "NotInstalled": {"x": true},
      }});
      let mut done = BTreeSet::new();
      shim_settings(&home, &settings, &mut done);
      let saved: Value = serde_json::from_slice(&fs::read(home.join("plugins.json")).unwrap()).unwrap();
      let ping = &saved["settings"]["eq-pingNotifications"];
      assert_eq!(ping["dms"], Value::Bool(false));
      assert_eq!(ping["ignoreMuted"], Value::Bool(false));
      assert_eq!(ping["showInActive"], Value::Bool(true));
      assert!(ping.get("enabled").is_none() && ping.get("odd").is_none());
      assert_eq!(saved["settings"]["eq-NoTrack"]["disableAnalytics"], Value::Bool(false));
      assert!(saved["settings"].get("eq-NotInstalled").is_none());
      assert!(saved["settings"].get("eq-PingNotifications").is_none());
      assert_eq!(saved["enabled"][0], "eq-pingNotifications");
      assert!(done.contains("eq-pingNotifications/dms"));
      // A key reset after the import is not brought back.
      fs::write(home.join("plugins.json"), r#"{"settings":{}}"#).unwrap();
      shim_settings(&home, &settings, &mut done);
      let saved: Value = serde_json::from_slice(&fs::read(home.join("plugins.json")).unwrap()).unwrap();
      assert_eq!(saved["settings"], serde_json::json!({}));
      let _ = fs::remove_dir_all(&home);
   }

   #[test]
   fn shim_names_match_the_equicord_tab() {
      assert_eq!(shim_name("PingNotifications"), "eq-PingNotifications");
      assert_eq!(shim_name("GreetStickerPicker+"), "eq-GreetStickerPicker_");
   }

   #[test]
   fn keeps_what_the_port_holds() {
      let home = std::env::temp_dir().join(format!("equicord-import-{}", std::process::id()));
      let _ = fs::remove_dir_all(&home);
      let import = &IMPORTS[0];
      assert!(store(&home, import, Value::from("1")).unwrap());
      assert!(!store(&home, import, Value::from("2")).unwrap());
      let stored: Map<String, Value> = serde_json::from_slice(
         &fs::read(home.join("storage").join(format!("{}.json", import.plugin))).unwrap(),
      )
      .unwrap();
      assert_eq!(stored.get(import.key), Some(&Value::from("1")));
      let _ = fs::remove_dir_all(&home);
   }

   #[test]
   fn switches_go_to_the_settings_page() {
      let home = std::env::temp_dir().join(format!("equicord-import-set-{}", std::process::id()));
      let _ = fs::remove_dir_all(&home);
      fs::create_dir_all(&home).unwrap();
      fs::write(
         home.join("plugins.json"),
         r#"{"enabled":["equi-tweaks"],"settings":{"equi-tweaks":{"noOnboarding":true,"noModalAnimation":false}}}"#,
      )
      .unwrap();
      let bullets = IMPORTS.iter().find(|i| i.key == "noBulletPoints").unwrap();
      let onboarding = IMPORTS.iter().find(|i| i.key == "noOnboarding").unwrap();
      let animation = IMPORTS.iter().find(|i| i.key == "noModalAnimation").unwrap();
      assert!(store(&home, bullets, Value::Bool(true)).unwrap());
      assert!(!store(&home, onboarding, Value::Bool(false)).unwrap());
      assert!(store(&home, animation, Value::Bool(true)).unwrap());
      let saved: Value =
         serde_json::from_slice(&fs::read(home.join("plugins.json")).unwrap()).unwrap();
      assert_eq!(saved["enabled"][0], "equi-tweaks");
      assert_eq!(saved["settings"]["equi-tweaks"]["noBulletPoints"], true);
      assert_eq!(saved["settings"]["equi-tweaks"]["noOnboarding"], true);
      assert_eq!(saved["settings"]["equi-tweaks"]["noModalAnimation"], true);
      assert_eq!(switch(&Value::from("yes")), None);
      let _ = fs::remove_dir_all(&home);
   }
}
