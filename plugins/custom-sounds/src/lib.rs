//! `CustomSounds`, a port of Equicord's: a soundpack, and another sound or
//! volume for each of Discord's sounds.

mod model;
mod page;
mod sounds;

use std::{
   cell::RefCell,
   collections::BTreeMap,
};

use model::{
   CUSTOM,
   DEFAULT,
   Model,
   Override,
   Source,
   percent,
};
use sounds::SOUNDS;
use sunbird::plugin::{
   files,
   log::{
      Level,
      write,
   },
   settings::{
      Choice,
      Kind,
      Select,
      Spec,
      Value,
      define,
      get,
   },
   sounds::{
      SoundSource,
      add_file,
      adopt_file,
      delete_file,
      kept_files,
      names,
      preview,
      replace,
      stop_preview,
   },
   storage,
   tweaks::Held,
   ui::{
      UiError,
      toast,
   },
};

/// Saved once the settings from before the page had cards are read.
const MOVED: &str = "movedOldSettings";
const EXPORT_NAME: &str = "customSounds-settings.json";
const IMPORT_FAILED: &str = "Error importing settings. Check console for details.";

struct Replaced {
   source: Source,
   volume: u8,
   /// Gives the sound back when dropped.
   _held:  Held,
}

thread_local! {
   static MODEL: RefCell<Model> = RefCell::new(Model::default());
   static HELD: RefCell<BTreeMap<String, Replaced>> = const { RefCell::new(BTreeMap::new()) };
}

fn source_of(source: &Source) -> SoundSource {
   match source {
      Source::Bundled(name) => SoundSource::Bundled(name.clone()),
      Source::File(id) => SoundSource::File(id.clone()),
   }
}

/// Replaces the sounds that should play something else, and gives the others
/// back.
fn sync() {
   MODEL.with_borrow(|model| {
      HELD.with_borrow_mut(|held| {
         for name in &model.names {
            let Some((source, volume)) = model.wanted(name) else {
               held.remove(name);
               continue;
            };
            if held
               .get(name)
               .is_some_and(|now| now.source == source && now.volume == volume)
            {
               continue;
            }
            match replace(name, &source_of(&source), volume) {
               Ok(hold) => {
                  held.insert(name.clone(), Replaced {
                     source,
                     volume,
                     _held: hold,
                  });
               },
               Err(err) => {
                  held.remove(name);
                  write(Level::Warn, &format!("{name}: {}", err.name()));
               },
            }
         }
      });
   });
}

/// Saves and plays what `change` made of the sounds.
fn update(change: impl FnOnce(&mut Model)) {
   MODEL.with_borrow_mut(|model| {
      change(model);
      page::store(model);
   });
   sync();
}

/// Takes over the choices of the page before this one: a sound off, or with its
/// own file.
fn move_old() {
   if storage::get(MOVED).is_some() {
      return;
   }
   let listed = MODEL.with_borrow(|model| model.sounds().map(|sound| sound.id).collect::<Vec<_>>());
   let options = ["default", "off", "custom"].map(|value| {
      Choice {
         value: value.to_owned(),
         label: value.to_owned(),
      }
   });
   let old = listed
      .iter()
      .map(|&id| {
         Spec {
            key:         id.to_owned(),
            title:       id.to_owned(),
            description: None,
            kind:        Kind::Select(Select {
               options: options.to_vec(),
               default: "default".to_owned(),
            }),
         }
      })
      .collect::<Vec<_>>();
   define(&old);
   let mut moved = Vec::new();
   for id in listed {
      match get(id) {
         Value::Text(mode) if mode == "off" => {
            moved.push((id, Override {
               enabled: true,
               volume: 0,
               ..Override::default()
            }));
         },
         Value::Text(mode) if mode == "custom" => {
            match adopt_file(id) {
               Ok(Some(file)) => {
                  moved.push((id, Override {
                     enabled: true,
                     source: CUSTOM.to_owned(),
                     file: file.id,
                     ..Override::default()
                  }));
               },
               Ok(None) => {},
               Err(err) => write(Level::Warn, &format!("{id}: {}", err.name())),
            }
         },
         _ => {},
      }
   }
   if !moved.is_empty() {
      MODEL.with_borrow_mut(|model| {
         model.files = kept_files().unwrap_or_default();
         page::load(model);
         model.overrides.extend(moved);
         page::store(model);
      });
   }
   if let Err(err) = storage::set(MOVED, "true") {
      write(Level::Warn, &format!("old settings: {err}"));
   }
}

async fn import() {
   let picked = files::open("Import".to_owned(), vec!["json".to_owned()]).await;
   let file = match picked {
      Ok(Some(file)) => file,
      Ok(None) => return,
      Err(why) => {
         write(Level::Error, &format!("Error importing settings: {why}"));
         toast(IMPORT_FAILED);
         return;
      },
   };
   let text = String::from_utf8_lossy(&file.bytes);
   let mut read = false;
   update(|model| read = model.import(text.trim_start_matches('\u{feff}')));
   if read {
      toast("Settings imported successfully!");
   } else {
      write(
         Level::Error,
         "Error importing settings: the file is not JSON",
      );
      toast(IMPORT_FAILED);
   }
}

async fn export() {
   let (json, count) = MODEL.with_borrow(Model::export);
   match files::save(EXPORT_NAME.to_owned(), json.into_bytes()).await {
      Ok(_) => {
         toast(&format!(
            "Exported {count} settings (audio files not included)"
         ));
      },
      Err(why) => {
         write(Level::Error, &format!("exporting settings: {why}"));
         toast("Error exporting settings.");
      },
   }
}

fn debug() {
   let mut lines = vec!["=== DEBUG INFO ===".to_owned()];
   MODEL.with_borrow(|model| {
      lines.push(format!("Stored files: {}", model.files.len()));
      lines.extend(
         model
            .files
            .iter()
            .map(|file| format!("File {}: {}", file.id, file.name)),
      );
      lines.push("Sound override status:".to_owned());
      for sound in model.sounds() {
         let set = model.get(sound.id);
         lines.push(format!(
            "{}: enabled {}, selectedSound {}, selectedFileId {:?}, volume {}",
            sound.id, set.enabled, set.source, set.file, set.volume
         ));
      }
      let enabled = model.overrides.values().filter(|set| set.enabled).count();
      lines.push(format!("Total enabled overrides: {enabled}"));
   });
   HELD.with_borrow(|held| lines.push(format!("Sounds replaced: {}", held.len())));
   lines.push("=== END DEBUG ===".to_owned());
   for line in lines {
      write(Level::Info, &line);
   }
}

async fn upload(id: &'static str) {
   let file = match add_file().await {
      Ok(Some(file)) => file,
      Ok(None) => return,
      Err(UiError::Failed) => {
         toast("Invalid file type. Please upload an audio file.");
         return;
      },
      Err(err) => {
         toast(&format!("Error uploading file: {}", err.name()));
         return;
      },
   };
   update(|model| {
      let mut set = model.get(id);
      CUSTOM.clone_into(&mut set.source);
      set.file.clone_from(&file.id);
      model.overrides.insert(id, set);
      model.files.push(file.clone());
   });
   toast(&format!("File uploaded successfully: {}", file.name));
}

fn delete(id: &'static str) {
   let file = MODEL.with_borrow(|model| model.get(id).file);
   if file.is_empty() {
      return;
   }
   if let Err(err) = delete_file(&file) {
      write(Level::Error, &format!("deleting a file: {}", err.name()));
      toast("Error deleting file.");
      return;
   }
   update(|model| {
      model.files.retain(|kept| kept.id != file);
      for (&sound, set) in &mut model.overrides {
         if set.file == file {
            set.file.clear();
            if sound == id {
               DEFAULT.clone_into(&mut set.source);
            }
         }
      }
   });
   toast("File deleted successfully");
}

async fn play(id: &'static str) {
   let set = MODEL.with_borrow(|model| model.get(id));
   let custom = set.source == CUSTOM && !set.file.is_empty();
   let (source, volume) = if custom {
      (SoundSource::File(set.file), set.volume)
   } else if set.source == DEFAULT || set.source == CUSTOM {
      (SoundSource::Bundled(id.to_owned()), 100)
   } else {
      (SoundSource::Bundled(set.source), 100)
   };
   if let Err(err) = preview(source, volume).await {
      write(Level::Error, &format!("previewing {id}: {}", err.name()));
      toast(if custom {
         "Error playing custom sound. File may be corrupted."
      } else {
         "Error playing sound."
      });
   }
}

/// A sound's key as its id and the part after it.
fn split(key: &str) -> Option<(&'static str, &str)> {
   let (id, part) = key.rsplit_once('.')?;
   let sound = SOUNDS.iter().find(|sound| sound.id == id)?;
   Some((sound.id, part))
}

/// Takes in what the user set `key` to. None when that changes nothing, else
/// whether other fields show now.
fn take(model: &mut Model, key: &str, value: Value) -> Option<bool> {
   match (key, value) {
      (page::PACK, Value::Text(pack)) => {
         let changed = model.pack != pack;
         model.pack = pack;
         return changed.then_some(false);
      },
      (page::SEARCH, Value::Text(search)) => {
         let changed = model.search != search;
         model.search = search;
         return changed.then_some(true);
      },
      (_, value) => {
         let (id, part) = split(key)?;
         let before = model.get(id);
         let mut set = before.clone();
         match (part, value) {
            (page::ON, Value::Switch(on)) => set.enabled = on,
            (page::VOLUME, Value::Number(volume)) => set.volume = percent(volume),
            (page::SOURCE, Value::Text(source)) => set.source = source,
            (page::FILE, Value::Text(file)) => set.file = file,
            _ => return None,
         }
         if set == before {
            return None;
         }
         model.overrides.insert(id, set);
         Some(part != page::VOLUME)
      },
   }
}

struct CustomSounds;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [files],
   description: "Customize Discord's sounds. (Desktop)",
   version: "1.0.0",
   min_sunbird: "2026.12.20.1823",
   author: "Bilgi, based on Equicord's CustomSounds by ScattrdBlade and TheKodeToad",
)]
impl Plugin for CustomSounds {
   async fn init() -> Result<(), String> {
      let found = match names() {
         Ok(names) => names,
         Err(UiError::NotFoundInThisBuild) => {
            write(Level::Info, "This Discord build has no replaceable sounds.");
            return Ok(());
         },
         Err(err) => return Err(format!("sounds: {}", err.name())),
      };
      let kept = kept_files().map_err(|err| format!("sound files: {}", err.name()))?;
      MODEL.with_borrow_mut(|model| {
         model.names = found;
         model.files = kept;
      });
      move_old();
      MODEL.with_borrow_mut(|model| {
         page::load(model);
         page::show(model);
      });
      sync();
      Ok(())
   }

   async fn setting_changed(key: String, value: Value) {
      // A slider sends a change for every step: only the newest counts. A field
      // that is off the page by now has none.
      let value = match get(&key) {
         Value::None => value,
         newest => newest,
      };
      let redraw = MODEL.with_borrow_mut(|model| {
         let redraw = take(model, &key, value)?;
         if redraw {
            page::show(model);
         }
         Some(redraw)
      });
      if redraw.is_some() {
         sync();
      }
   }

   async fn setting_pressed(key: String) {
      match key.as_str() {
         page::IMPORT => import().await,
         page::EXPORT => export().await,
         page::RESET => {
            update(|model| model.overrides.clear());
            toast("All overrides reset successfully!");
         },
         page::DEBUG => debug(),
         key => {
            match split(key) {
               Some((id, page::PREVIEW)) => play(id).await,
               Some((_, page::STOP)) => stop_preview(),
               Some((id, page::UPLOAD)) => upload(id).await,
               Some((id, page::DELETE)) => delete(id),
               _ => {},
            }
         },
      }
   }
}
