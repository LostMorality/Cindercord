//! What plugins offer each other through the `plugin-store` surface: values
//! one shares for others to read, and the entries it adds to the toolbox.
//! Offering needs no `hooks`, as a plugin only gives out what it chose to;
//! listing and pressing the toolbox's entries does.
//!
//! Shared values are kept in `<home>/plugin-store/shared.json`, so they read
//! back while their plugin is off. Toolbox entries last until Discord closes
//! and only show while their plugin is on.

use std::{
   collections::{
      BTreeMap,
      BTreeSet,
   },
   path::Path,
   sync::{
      Mutex,
      MutexGuard,
      PoisonError,
   },
};

use phoenix_runtime::{
   Surface,
   SurfaceError,
};
use serde::{
   Deserialize,
   Serialize,
};
use serde_json::{
   Map,
   Value,
   json,
};

use crate::{
   plugin_store::{
      store_file,
      submit,
      write_json,
   },
   surfaces::{
      any,
      emit,
      tell,
   },
};

const SHARED_FILE: &str = "shared.json";
pub const SHARED_CHANGED: &str = "shared-changed";
pub const TOOLBOX_PRESS: &str = "toolbox-press";

/// The most values one plugin shares, the longest key and the largest value
/// as JSON.
const MAX_KEYS: usize = 64;
const MAX_KEY: usize = 64;
const MAX_VALUE: usize = 256 << 10;
/// The most toolbox entries a plugin adds, those in submenus included, and
/// the longest label.
const MAX_ENTRIES: usize = 256;
const MAX_LABEL: usize = 120;

type Shared = BTreeMap<String, Map<String, Value>>;

/// The shared values by plugin and key, `None` until they are first read.
static SHARED: Mutex<Option<Shared>> = Mutex::new(None);
/// The toolbox entries by plugin.
static TOOLBOX: Mutex<BTreeMap<String, Vec<Entry>>> = Mutex::new(BTreeMap::new());

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
   mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
   #[default]
   Button,
   Check,
   Radio,
}

/// One row of the toolbox. One with `children` opens a submenu of them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Entry {
   id:       String,
   label:    String,
   #[serde(default)]
   kind:     Kind,
   #[serde(default)]
   checked:  bool,
   #[serde(default)]
   children: Vec<Self>,
}

fn load(path: &Path) -> Result<Shared, SurfaceError> {
   if !path.exists() {
      return Ok(Shared::new());
   }
   let bytes = std::fs::read(path).map_err(|err| {
      log::warn!("plugin-store: {}: {err}", path.display());
      SurfaceError::Failed
   })?;
   // Plugins share again as they start, so a broken file is started over.
   Ok(serde_json::from_slice(&bytes).unwrap_or_else(|err| {
      log::warn!("plugin-store: {}: {err}", path.display());
      Shared::new()
   }))
}

/// Puts `value` in `shared`, `null` taking it out. `false` when it was so
/// already.
fn put(shared: &mut Shared, plugin: &str, key: &str, value: &Value) -> Result<bool, SurfaceError> {
   if key.trim().is_empty() || key.len() > MAX_KEY || value.to_string().len() > MAX_VALUE {
      return Err(SurfaceError::Invalid);
   }
   if value.is_null() {
      let Some(values) = shared.get_mut(plugin) else {
         return Ok(false);
      };
      let held = values.remove(key).is_some();
      if values.is_empty() {
         shared.remove(plugin);
      }
      return Ok(held);
   }
   let values = shared.entry(plugin.to_owned()).or_default();
   if values.get(key) == Some(value) {
      return Ok(false);
   }
   if !values.contains_key(key) && values.len() >= MAX_KEYS {
      return Err(SurfaceError::Invalid);
   }
   values.insert(key.to_owned(), value.clone());
   Ok(true)
}

/// `share` `{key, value}`: gives out `value` under `key` in `plugin`'s name.
pub fn share(plugin: &str, args: &Value) -> Result<Value, SurfaceError> {
   let key = text(args, "key")?;
   let value = args.get("value").ok_or(SurfaceError::Invalid)?;
   let path = store_file(SHARED_FILE)?;
   let mut held = lock(&SHARED);
   let mut shared = match held.as_ref() {
      Some(shared) => shared.clone(),
      None => load(&path)?,
   };
   if put(&mut shared, plugin, key, value)? {
      write_json(&path, &shared)?;
      let payload = json!({ "plugin": plugin, "key": key, "value": value }).to_string();
      if any(Surface::PluginStore, SHARED_CHANGED) {
         submit(Box::new(move || {
            emit(Surface::PluginStore, SHARED_CHANGED, &payload);
         }));
      }
   }
   *held = Some(shared);
   drop(held);
   Ok(Value::Null)
}

/// What `plugin` shares under `key`, `null` for nothing.
pub fn shared(plugin: &str, key: &str) -> Result<Value, SurfaceError> {
   let mut held = lock(&SHARED);
   if held.is_none() {
      *held = Some(load(&store_file(SHARED_FILE)?)?);
   }
   Ok(held
      .as_ref()
      .and_then(|shared| shared.get(plugin)?.get(key).cloned())
      .unwrap_or_default())
}

pub fn text<'a>(args: &'a Value, key: &str) -> Result<&'a str, SurfaceError> {
   args
      .get(key)
      .and_then(Value::as_str)
      .filter(|text| !text.trim().is_empty())
      .ok_or(SurfaceError::Invalid)
}

/// The entries of `args.items`, each with an id of its own and at most one
/// level of submenus.
fn entries_of(args: &Value) -> Result<Vec<Entry>, SurfaceError> {
   let items = args.get("items").ok_or(SurfaceError::Invalid)?;
   let entries = Vec::<Entry>::deserialize(items).map_err(|_| SurfaceError::Invalid)?;
   let mut ids = BTreeSet::new();
   for entry in entries
      .iter()
      .flat_map(|entry| std::iter::once(entry).chain(&entry.children))
   {
      if entry.id.is_empty()
         || entry.label.is_empty()
         || entry.label.chars().count() > MAX_LABEL
         || !ids.insert(entry.id.as_str())
      {
         return Err(SurfaceError::Invalid);
      }
   }
   let nested = entries
      .iter()
      .flat_map(|entry| &entry.children)
      .any(|child| !child.children.is_empty());
   if nested || ids.len() > MAX_ENTRIES {
      return Err(SurfaceError::Invalid);
   }
   Ok(entries)
}

/// `set-toolbox` `{items}`: replaces the entries `plugin` adds to the toolbox.
pub fn set_toolbox(plugin: &str, args: &Value) -> Result<Value, SurfaceError> {
   let entries = entries_of(args)?;
   let mut toolbox = lock(&TOOLBOX);
   if entries.is_empty() {
      toolbox.remove(plugin);
   } else {
      toolbox.insert(plugin.to_owned(), entries);
   }
   drop(toolbox);
   Ok(Value::Null)
}

/// Takes back what `plugin` added to the toolbox.
pub fn clear_toolbox(plugin: &str) {
   lock(&TOOLBOX).remove(plugin);
}

/// `toolbox`: the entries of each plugin that is `on`.
pub fn toolbox(on: impl Fn(&str) -> bool) -> Value {
   Value::Array(
      lock(&TOOLBOX)
         .iter()
         .filter(|(plugin, _)| on(plugin))
         .map(|(plugin, items)| json!({ "plugin": plugin, "items": items }))
         .collect(),
   )
}

fn has_row(entries: &[Entry], id: &str) -> bool {
   entries.iter().any(|entry| {
      if entry.children.is_empty() {
         entry.id == id
      } else {
         has_row(&entry.children, id)
      }
   })
}

/// `press-toolbox`: tells `plugin`, and nobody else, that its entry `id` was
/// pressed.
pub fn press_toolbox(plugin: &str, id: &str) -> Result<Value, SurfaceError> {
   if !lock(&TOOLBOX)
      .get(plugin)
      .is_some_and(|entries| has_row(entries, id))
   {
      return Err(SurfaceError::Invalid);
   }
   tell(
      Surface::PluginStore,
      TOOLBOX_PRESS,
      plugin,
      json!({ "id": id }).to_string(),
   );
   Ok(Value::Null)
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn shared_values_are_kept_by_plugin() {
      let mut shared = Shared::new();
      assert_eq!(put(&mut shared, "a", "key", &json!("one")), Ok(true));
      assert_eq!(put(&mut shared, "a", "key", &json!("one")), Ok(false));
      assert_eq!(put(&mut shared, "b", "key", &json!(["two"])), Ok(true));
      assert_eq!(shared["a"]["key"], json!("one"));
      assert_eq!(shared["b"]["key"], json!(["two"]));
      assert_eq!(put(&mut shared, "a", "key", &Value::Null), Ok(true));
      assert_eq!(put(&mut shared, "a", "key", &Value::Null), Ok(false));
      assert!(!shared.contains_key("a"));
   }

   #[test]
   fn shared_values_have_limits() {
      let mut shared = Shared::new();
      let long = "k".repeat(MAX_KEY + 1);
      assert_eq!(
         put(&mut shared, "a", &long, &json!(1)),
         Err(SurfaceError::Invalid)
      );
      let big = json!("v".repeat(MAX_VALUE));
      assert_eq!(
         put(&mut shared, "a", "key", &big),
         Err(SurfaceError::Invalid)
      );
      for key in 0..MAX_KEYS {
         assert_eq!(
            put(&mut shared, "a", &key.to_string(), &json!(1)),
            Ok(true)
         );
      }
      assert_eq!(
         put(&mut shared, "a", "more", &json!(1)),
         Err(SurfaceError::Invalid)
      );
      assert_eq!(put(&mut shared, "a", "0", &json!(2)), Ok(true));
   }

   #[test]
   fn toolbox_entries_are_checked() {
      let entries = entries_of(&json!({ "items": [
         { "id": "show", "label": "Show", "kind": "check", "checked": true },
         { "id": "pick", "label": "Pick", "children": [
            { "id": "one", "label": "One", "kind": "radio", "checked": true },
         ] },
      ] }))
      .unwrap();
      assert_eq!(entries[0].kind, Kind::Check);
      assert_eq!(entries[1].children[0].kind, Kind::Radio);
      assert!(has_row(&entries, "show") && has_row(&entries, "one"));
      // A submenu's own row opens it.
      assert!(!has_row(&entries, "pick"));
      for bad in [
         json!({}),
         json!({ "items": [{ "id": "", "label": "A" }] }),
         json!({ "items": [{ "id": "a", "label": "" }] }),
         json!({ "items": [{ "id": "a", "label": "A", "kind": "slider" }] }),
         json!({ "items": [{ "id": "a", "label": "A" }, { "id": "a", "label": "B" }] }),
         json!({ "items": [{ "id": "a", "label": "A", "children": [
            { "id": "b", "label": "B", "children": [{ "id": "c", "label": "C" }] },
         ] }] }),
      ] {
         assert_eq!(entries_of(&bad), Err(SurfaceError::Invalid), "{bad}");
      }
   }

   #[test]
   fn the_toolbox_lists_plugins_that_are_on() {
      let items = json!({ "items": [{ "id": "open", "label": "Open" }] });
      set_toolbox("links-test-on", &items).unwrap();
      set_toolbox("links-test-off", &items).unwrap();
      let listed = toolbox(|plugin| plugin == "links-test-on");
      assert_eq!(listed.as_array().unwrap().len(), 1);
      assert_eq!(listed[0]["plugin"], "links-test-on");
      assert_eq!(listed[0]["items"][0]["kind"], "button");
      assert_eq!(press_toolbox("links-test-on", "open"), Ok(Value::Null));
      assert_eq!(
         press_toolbox("links-test-on", "close"),
         Err(SurfaceError::Invalid)
      );
      set_toolbox("links-test-on", &json!({ "items": [] })).unwrap();
      assert_eq!(toolbox(|plugin| plugin == "links-test-on"), json!([]));
      set_toolbox("links-test-off", &json!({ "items": [] })).unwrap();
   }
}
