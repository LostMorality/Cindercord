//! What the palette remembers: pins, aliases, hotkeys, how often each command
//! ran and the user's own commands.

use std::collections::BTreeMap;

use crate::{
   FromJson,
   ToJson,
   sunbird::plugin::{
      host::now,
      json::Value,
      log::{
         Level,
         write,
      },
      storage,
      ui::Shortcut,
   },
};

const DAY: u64 = 86_400_000;

#[derive(Clone, sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
pub struct Usage {
   count: u32,
   last:  u64,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
pub enum Kind {
   #[json(rename = "url")]
   Url,
   #[json(rename = "settings")]
   Settings,
   #[json(rename = "message")]
   Message,
}

/// A command the user made.
#[derive(Clone, sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
pub struct Custom {
   pub id:    String,
   pub name:  String,
   pub kind:  Kind,
   pub value: String,
}

#[derive(Default)]
pub struct Store {
   pub pins:    Vec<String>,
   pub aliases: BTreeMap<String, String>,
   /// Each command's keys, its modifiers first.
   pub hotkeys: BTreeMap<String, Vec<String>>,
   usage:       BTreeMap<String, Usage>,
   pub custom:  Vec<Custom>,
}

fn load<T: FromJson + Default>(key: &str) -> T {
   storage::get(key)
      .and_then(|saved| Value::parse(&saved))
      .and_then(T::from_json)
      .unwrap_or_default()
}

fn save(key: &str, json: &str) {
   if storage::set(key, json).is_err() {
      write(Level::Warn, &format!("{key} was not saved"));
   }
}

fn list<T: ToJson>(items: &[T]) -> String {
   let items = items.iter().map(ToJson::to_json).collect::<Vec<_>>();
   format!("[{}]", items.join(","))
}

fn map<T>(items: &BTreeMap<String, T>, json: impl Fn(&T) -> String) -> String {
   let items = items
      .iter()
      .map(|(key, value)| format!("{}:{}", key.to_json(), json(value)))
      .collect::<Vec<_>>();
   format!("{{{}}}", items.join(","))
}

impl Store {
   pub fn load() -> Self {
      Self {
         pins:    load("pins"),
         aliases: load("aliases"),
         hotkeys: load("hotkeys"),
         usage:   load("frecency"),
         custom:  load("customCommands"),
      }
   }

   pub fn toggle_pin(&mut self, command: &str) {
      if self.pins.iter().any(|pin| pin == command) {
         self.pins.retain(|pin| pin != command);
      } else {
         self.pins.push(command.to_owned());
      }
      save("pins", &list(&self.pins));
   }

   pub fn set_alias(&mut self, command: &str, alias: &str) {
      let alias = alias.trim();
      if alias.is_empty() {
         self.aliases.remove(command);
      } else {
         self.aliases.insert(command.to_owned(), alias.to_owned());
      }
      save("aliases", &map(&self.aliases, ToJson::to_json));
   }

   pub fn set_hotkey(&mut self, command: &str, keys: Option<Vec<String>>) {
      match keys {
         Some(keys) => self.hotkeys.insert(command.to_owned(), keys),
         None => self.hotkeys.remove(command),
      };
      save("hotkeys", &map(&self.hotkeys, |keys| list(keys)));
   }

   pub fn record_use(&mut self, command: &str) {
      let usage = self
         .usage
         .entry(command.to_owned())
         .or_insert(Usage { count: 0, last: 0 });
      usage.count = usage.count.saturating_add(1);
      usage.last = now();
      save("frecency", &map(&self.usage, ToJson::to_json));
   }

   pub fn frecency(&self, command: &str) -> f64 {
      let Some(usage) = self.usage.get(command) else {
         return 0.0;
      };
      let age = now().saturating_sub(usage.last);
      let recency = if age < DAY {
         1.0
      } else if age < 7 * DAY {
         0.6
      } else if age < 30 * DAY {
         0.3
      } else {
         0.1
      };
      f64::from(usage.count.min(20)) * recency
   }

   /// The commands run most, the first of all first.
   pub fn most_used(&self) -> Vec<String> {
      let mut used = self.usage.keys().cloned().collect::<Vec<_>>();
      used.sort_by(|a, b| self.frecency(b).total_cmp(&self.frecency(a)));
      used
   }

   pub fn save_custom(&self) {
      save("customCommands", &list(&self.custom));
   }
}

/// `keys` as the host takes them, none without Ctrl or Alt.
pub fn shortcut(keys: &[String]) -> Option<Shortcut> {
   let has = |name: &str| keys.iter().any(|key| key == name);
   let key = keys
      .iter()
      .find(|key| !["ctrl", "shift", "alt"].contains(&key.as_str()))?;
   (has("ctrl") || has("alt")).then(|| {
      Shortcut {
         key:   key.clone(),
         ctrl:  has("ctrl"),
         shift: has("shift"),
         alt:   has("alt"),
      }
   })
}
