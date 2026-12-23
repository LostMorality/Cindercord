//! What each sound is set to, and what Discord plays for it.

use std::collections::BTreeMap;

use sunbird_sdk::{
   FromJson,
   ToJson,
};

use crate::{
   sounds::{
      PACKS,
      SOUNDS,
      Sound,
      listed,
      usual,
   },
   sunbird::plugin::{
      json::Value,
      sounds::SoundFile,
   },
};

pub const DEFAULT: &str = "default";
pub const CUSTOM: &str = "custom";
const FULL: u8 = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Override {
   pub enabled: bool,
   pub volume:  u8,
   /// [`DEFAULT`], [`CUSTOM`] or a seasonal sound.
   pub source:  String,
   /// A kept file's id, empty when none is selected.
   pub file:    String,
}

impl Default for Override {
   fn default() -> Self {
      Self {
         enabled: false,
         volume:  FULL,
         source:  DEFAULT.to_owned(),
         file:    String::new(),
      }
   }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
   Bundled(String),
   File(String),
}

#[derive(FromJson, ToJson)]
struct Saved {
   #[json(default)]
   id:      String,
   #[json(default)]
   enabled: Option<bool>,
   #[json(default, rename = "selectedSound")]
   source:  Option<String>,
   #[json(default, skip_if_none, rename = "selectedFileId")]
   file:    Option<String>,
   #[json(default)]
   volume:  Option<f64>,
}

#[derive(ToJson)]
struct Export {
   overrides: Vec<Saved>,
   #[json(rename = "__note")]
   note:      String,
}

#[derive(Default)]
pub struct Model {
   /// The sounds this Discord bundles.
   pub names:     Vec<String>,
   /// The kept files.
   pub files:     Vec<SoundFile>,
   pub pack:      String,
   pub search:    String,
   pub overrides: BTreeMap<&'static str, Override>,
}

/// `value` as a volume in percent.
#[expect(
   clippy::cast_possible_truncation,
   clippy::cast_sign_loss,
   reason = "it is clamped to whole percent"
)]
pub fn percent(value: f64) -> u8 {
   value.clamp(0.0, f64::from(FULL)).round() as u8
}

impl Model {
   pub fn has(&self, name: &str) -> bool {
      self.names.iter().any(|known| known == name)
   }

   /// The listed sounds this Discord has.
   pub fn sounds(&self) -> impl Iterator<Item = &'static Sound> + '_ {
      SOUNDS.iter().filter(|sound| self.has(sound.id))
   }

   /// The seasonal versions of `sound` this Discord has.
   pub fn seasonal(&self, sound: &Sound) -> impl Iterator<Item = &'static str> + '_ {
      sound.seasonal.iter().copied().filter(|name| self.has(name))
   }

   /// The kept file `id`.
   pub fn file(&self, id: &str) -> Option<&SoundFile> {
      self.files.iter().find(|file| file.id == id)
   }

   pub fn get(&self, id: &str) -> Override {
      self.overrides.get(id).cloned().unwrap_or_default()
   }

   /// `change` as sound `id` can take it here: a source or file that is gone is
   /// unset.
   pub fn settle(&self, sound: &Sound, mut change: Override) -> Override {
      let known = change.source == DEFAULT
         || change.source == CUSTOM
         || self.seasonal(sound).any(|name| name == change.source);
      if !known {
         DEFAULT.clone_into(&mut change.source);
      }
      if self.file(&change.file).is_none() {
         change.file.clear();
      }
      change
   }

   /// Resets every sound, then takes what an export holds. False, with nothing
   /// changed, when `json` is not one.
   pub fn import(&mut self, json: &str) -> bool {
      let Some(parsed) = Value::parse(json) else {
         return false;
      };
      let saved = parsed
         .get("overrides")
         .map(|list| {
            list
               .items()
               .into_iter()
               .filter_map(<Saved as crate::FromJson>::from_json)
               .collect::<Vec<_>>()
         })
         .unwrap_or_default();
      self.overrides.clear();
      for entry in saved {
         let Some(sound) = SOUNDS.iter().find(|sound| sound.id == entry.id) else {
            continue;
         };
         let change = Override {
            enabled: entry.enabled.unwrap_or_default(),
            volume:  entry.volume.map_or(FULL, percent),
            source:  entry.source.unwrap_or_else(|| DEFAULT.to_owned()),
            file:    entry.file.unwrap_or_default(),
         };
         let change = self.settle(sound, change);
         self.overrides.insert(sound.id, change);
      }
      true
   }

   /// The export's text, and how many sounds it holds.
   pub fn export(&self) -> (String, usize) {
      let overrides = SOUNDS
         .iter()
         .map(|sound| (sound.id, self.get(sound.id)))
         .filter(|(_, set)| set.enabled || set.source != DEFAULT)
         .map(|(id, set)| {
            Saved {
               id:      id.to_owned(),
               enabled: Some(set.enabled),
               source:  Some(set.source),
               file:    (!set.file.is_empty()).then_some(set.file),
               volume:  Some(f64::from(set.volume)),
            }
         })
         .collect::<Vec<_>>();
      let count = overrides.len();
      let export = Export {
         overrides,
         note: "Audio files are not included in exports and will need to be re-uploaded after \
                import"
            .to_owned(),
      };
      let json = crate::ToJson::to_json(&export);
      (
         Value::parse(&json).map_or(json, |json| json.to_pretty_text()),
         count,
      )
   }

   /// What to play when Discord plays `name`. None leaves the sound alone.
   pub fn wanted(&self, name: &str) -> Option<(Source, u8)> {
      let packed = PACKS
         .iter()
         .find(|pack| pack.value == self.pack)
         .map_or(name, |pack| {
            let usual = usual(name);
            pack.sound(usual).unwrap_or(usual)
         });
      let set = listed(packed)
         .map(|sound| self.get(sound.id))
         .unwrap_or_default();
      let (source, volume) = if !set.enabled {
         (Source::Bundled(packed.to_owned()), FULL)
      } else if set.source == DEFAULT || set.source == CUSTOM && set.file.is_empty() {
         (Source::Bundled(packed.to_owned()), set.volume)
      } else if set.source == CUSTOM {
         (Source::File(set.file), set.volume)
      } else {
         (Source::Bundled(set.source), set.volume)
      };
      let kept = match &source {
         Source::Bundled(sound) => (sound != name || volume != FULL) && self.has(sound),
         Source::File(id) => self.file(id).is_some(),
      };
      kept.then_some((source, volume))
   }
}
