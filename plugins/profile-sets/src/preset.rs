//! Saved presets, in the shape the original keeps and exports them in.

use crate::{
   FromJson,
   ToJson,
   sunbird::plugin::{
      host::now,
      json::{
         Kind,
         Value,
      },
      log::{
         Level,
         write,
      },
      storage,
   },
};

/// The profile's parts by the original's names, each as JSON text. A part a
/// preset lacks is left alone when it loads, while `null` clears it.
#[derive(Clone, Debug, Default)]
pub struct Parts(Vec<(String, String)>);

impl Parts {
   pub fn get(&self, key: &str) -> Option<&str> {
      self
         .0
         .iter()
         .find(|(name, _)| name == key)
         .map(|(_, json)| json.as_str())
   }

   pub fn set(&mut self, key: &str, json: String) {
      match self.0.iter_mut().find(|(name, _)| name == key) {
         Some((_, old)) => *old = json,
         None => self.0.push((key.to_owned(), json)),
      }
   }

   pub fn remove(&mut self, key: &str) {
      self.0.retain(|(name, _)| name != key);
   }

   pub const fn is_empty(&self) -> bool {
      self.0.is_empty()
   }

   pub fn value(&self, key: &str) -> Option<Value> {
      self.get(key).and_then(Value::parse)
   }

   pub fn text(&self, key: &str) -> Option<String> {
      self.value(key)?.text()
   }

   /// Takes over every part of `other`.
   pub fn merge(&mut self, other: Self) {
      for (key, json) in other.0 {
         self.set(&key, json);
      }
   }
}

#[derive(Clone, Debug)]
pub struct Preset {
   pub name:      String,
   pub timestamp: u64,
   pub parts:     Parts,
}

impl FromJson for Preset {
   fn from_json(value: Value) -> Option<Self> {
      if value.kind() != Kind::Object {
         return None;
      }
      let name = value.get("name")?.text()?;
      if name.trim().is_empty() {
         return None;
      }
      let timestamp = value
         .get("timestamp")
         .filter(|at| at.kind() == Kind::Number)
         .and_then(|at| at.number())
         .map_or_else(now, |at| at as u64);
      let parts = value
         .entries()
         .into_iter()
         .filter(|(key, _)| key != "name" && key != "timestamp")
         .map(|(key, part)| (key, part.to_text()))
         .collect();
      Some(Self {
         name,
         timestamp,
         parts: Parts(parts),
      })
   }
}

impl ToJson for Preset {
   fn write_json(&self, out: &mut String) {
      out.push_str("{\"name\":");
      self.name.write_json(out);
      out.push_str(",\"timestamp\":");
      self.timestamp.write_json(out);
      for (key, json) in &self.parts.0 {
         out.push(',');
         key.write_json(out);
         out.push(':');
         out.push_str(json);
      }
      out.push('}');
   }
}

/// The two lists the original keeps apart. All servers share theirs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Section {
   #[default]
   Main,
   Server,
}

impl Section {
   pub const fn name(self) -> &'static str {
      match self {
         Self::Main => "main",
         Self::Server => "server",
      }
   }

   fn key(self, me: u64) -> String {
      match self {
         Self::Main => format!("ProfilePresets_v2_Main:{me}"),
         Self::Server => format!("ProfilePresets_v2_Server:{me}"),
      }
   }
}

/// The names this port first saved its parts under.
const OLD_NAMES: [(&str, &str); 7] = [
   ("global_name", "globalName"),
   ("avatar_data", "avatarDataUrl"),
   ("banner_data", "bannerDataUrl"),
   ("bio", "bio"),
   ("pronouns", "pronouns"),
   ("accent_color", "accentColor"),
   ("theme_colors", "themeColors"),
];

fn renamed(old: &Preset) -> Preset {
   let mut parts = Parts::default();
   for (from, to) in OLD_NAMES {
      if let Some(json) = old.parts.get(from) {
         parts.set(to, json.to_owned());
      }
   }
   Preset {
      name: old.name.clone(),
      timestamp: old.timestamp,
      parts,
   }
}

pub fn load(section: Section, me: u64) -> Vec<Preset> {
   if let Some(json) = storage::get(&section.key(me)) {
      return Vec::<Preset>::parse(&json).unwrap_or_default();
   }
   if section == Section::Server {
      return Vec::new();
   }
   let old_key = format!("presets:{me}");
   let Some(json) = storage::get(&old_key) else {
      return Vec::new();
   };
   let presets = Vec::<Preset>::parse(&json)
      .unwrap_or_default()
      .iter()
      .map(renamed)
      .collect::<Vec<_>>();
   if store(section, me, &presets) {
      storage::delete(&old_key);
   }
   presets
}

pub fn store(section: Section, me: u64, presets: &[Preset]) -> bool {
   match storage::set(&section.key(me), &list_json(presets)) {
      Ok(()) => true,
      Err(err) => {
         write(Level::Error, &format!("could not save the presets: {err:?}"));
         false
      },
   }
}

pub fn list_json(presets: &[Preset]) -> String {
   let mut out = String::from("[");
   for (at, preset) in presets.iter().enumerate() {
      if at > 0 {
         out.push(',');
      }
      preset.write_json(&mut out);
   }
   out.push(']');
   out
}

/// The presets in an exported file, or `None` when it holds none.
pub fn import(bytes: Vec<u8>) -> Option<Vec<Preset>> {
   let text = String::from_utf8(bytes).ok()?;
   let file = Value::parse(text.trim_start_matches('\u{feff}'))?;
   if file.kind() != Kind::Array {
      return None;
   }
   Vec::<Preset>::from_json(file).filter(|presets| !presets.is_empty())
}
