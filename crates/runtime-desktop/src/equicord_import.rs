//! Brings settings a ported plugin keeps in its own storage over from the
//! Equicord client's `settings.json`, once each, before the plugins load.
//! Equicord's file is only read.

use std::{
   collections::BTreeSet,
   fs,
   path::Path,
};

use serde_json::{
   Map,
   Value,
};

/// One setting to bring over.
struct Import {
   /// The ported plugin, whose storage file is `storage/<plugin>.json`.
   plugin:   &'static str,
   /// The key it keeps the setting under.
   key:      &'static str,
   /// The Equicord plugin's name in `settings.json`'s `plugins`.
   equicord: &'static str,
   /// The setting there.
   setting:  &'static str,
   /// The JSON the port stores for Equicord's value, `None` for one it
   /// can't use.
   convert:  fn(&Value) -> Option<Value>,
}

const IMPORTS: [Import; 1] = [Import {
   plugin:   "greet-sticker-picker-plus",
   key:      "defaultSticker",
   equicord: "GreetStickerPicker+",
   setting:  "defaultStickerId",
   convert:  snowflake,
}];

/// The file under phoenix's home listing the imports done, as
/// `<plugin>/<key>`, so a setting cleared later is never brought back.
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

/// Runs every import not done yet, from Equicord's settings if it has any.
pub fn run(home: &Path) {
   let Some(root) = phoenix_themes::equicord::equicord_dir() else {
      return;
   };
   let Ok(bytes) = fs::read(root.join("settings").join("settings.json")) else {
      return;
   };
   let Ok(settings) = serde_json::from_slice::<Value>(&bytes) else {
      log::warn!("equicord import: Equicord's settings.json is not JSON");
      return;
   };
   let done_path = home.join(DONE_FILE);
   let mut done = fs::read(&done_path)
      .ok()
      .and_then(|bytes| serde_json::from_slice::<BTreeSet<String>>(&bytes).ok())
      .unwrap_or_default();
   let before = done.len();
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
   if done.len() != before
      && let Ok(json) = serde_json::to_vec(&done)
      && let Err(err) = write(&done_path, &json)
   {
      log::warn!("equicord import: {}: {err}", done_path.display());
   }
}

/// Sets `import`'s key in its plugin's storage to `value`, unless the port
/// already holds one. Whether it set it.
fn store(home: &Path, import: &Import, value: Value) -> std::io::Result<bool> {
   let path = home.join("storage").join(format!("{}.json", import.plugin));
   let mut stored = match fs::read(&path) {
      Ok(bytes) => {
         serde_json::from_slice::<Map<String, Value>>(&bytes)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?
      },
      Err(err) if err.kind() == std::io::ErrorKind::NotFound => Map::new(),
      Err(err) => return Err(err),
   };
   if stored.contains_key(import.key) {
      return Ok(false);
   }
   stored.insert(import.key.to_owned(), value);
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
}
