//! The settings page: the original's buttons, search and a card per sound.

use crate::{
   model::{
      CUSTOM,
      DEFAULT,
      Model,
      Override,
      percent,
   },
   sounds::{
      PACKS,
      Sound,
   },
   sunbird::plugin::settings::{
      Choice,
      Field,
      FieldKind,
      Kind,
      Select,
      Slider,
      SwitchSpec,
      Value,
      define_page,
      get,
      set,
   },
};

pub const PACK: &str = "soundpack";
pub const SEARCH: &str = "search";
pub const IMPORT: &str = "import";
pub const EXPORT: &str = "export";
pub const RESET: &str = "reset";
pub const DEBUG: &str = "debug";

/// The part of a sound's keys after its id and a dot.
pub const ON: &str = "on";
pub const VOLUME: &str = "volume";
pub const SOURCE: &str = "source";
pub const FILE: &str = "file";
pub const PREVIEW: &str = "preview";
pub const STOP: &str = "stop";
pub const UPLOAD: &str = "upload";
pub const DELETE: &str = "delete";

fn entry(key: &str, title: &str, description: &str, kind: FieldKind) -> Field {
   Field {
      key: key.to_owned(),
      title: title.to_owned(),
      description: (!description.is_empty()).then(|| description.to_owned()),
      kind,
   }
}

fn notice(key: &str, title: &str) -> Field {
   entry(key, title, "", FieldKind::Notice(false))
}

fn button(key: &str, title: &str, look: &str) -> Field {
   entry(key, title, look, FieldKind::Basic(Kind::Button(None)))
}

fn choice(value: &str, label: &str) -> Choice {
   Choice {
      value: value.to_owned(),
      label: label.to_owned(),
   }
}

fn select(key: &str, title: &str, description: &str, options: Vec<Choice>, default: &str) -> Field {
   entry(
      key,
      title,
      description,
      FieldKind::Basic(Kind::Select(Select {
         options,
         default: default.to_owned(),
      })),
   )
}

/// `call_ringing_beat` as `Call Ringing Beat`.
fn words(name: &str) -> String {
   name
      .split('_')
      .map(|word| {
         let mut chars = word.chars();
         chars.next().map_or_else(String::new, |first| {
            first.to_uppercase().chain(chars).collect()
         })
      })
      .collect::<Vec<_>>()
      .join(" ")
}

/// A card for `sound`. `all` lists the fields that don't show for `now` too.
fn sound_fields(fields: &mut Vec<Field>, model: &Model, sound: &Sound, now: &Override, all: bool) {
   let id = sound.id;
   let key = |part: &str| format!("{id}.{part}");
   fields.extend([
      notice(&format!("card:{id}"), ""),
      entry(
         &key(ON),
         sound.name,
         "",
         FieldKind::Basic(Kind::Switch(SwitchSpec {
            default: false,
            holds:   None,
         })),
      ),
   ]);
   if !now.enabled && !all {
      return;
   }
   let mut sources = vec![choice(DEFAULT, "Default")];
   sources.extend(model.seasonal(sound).map(|name| choice(name, &words(name))));
   sources.push(choice(CUSTOM, "Custom"));
   fields.extend([
      notice(&format!("row:{id}.play"), ""),
      button(&key(PREVIEW), "Preview", "positive medium"),
      button(&key(STOP), "Stop", "critical medium"),
      entry(
         &format!("marks:{id}"),
         "",
         "0,10,20,30,40,50,60,70,80,90,100",
         FieldKind::Notice(false),
      ),
      entry(
         &key(VOLUME),
         "Volume",
         "",
         FieldKind::Slider(Slider {
            default: 100.0,
            min:     0.0,
            max:     100.0,
            step:    1.0,
         }),
      ),
      select(&key(SOURCE), "Sound Source", "", sources, DEFAULT),
   ]);
   if now.source != CUSTOM && !all {
      return;
   }
   let mut files = vec![choice("", "Select a file...")];
   files.extend(model.files.iter().map(|file| choice(&file.id, &file.name)));
   fields.extend([
      select(&key(FILE), "Custom File", "", files, ""),
      notice(&format!("row:{id}.files"), ""),
      button(&key(UPLOAD), "Upload New", "primary medium"),
   ]);
   if !now.file.is_empty() || all {
      fields.push(button(
         &key(DELETE),
         "Delete Selected File",
         "critical medium",
      ));
   }
}

fn define(model: &Model, all: bool) {
   let mut packs = vec![choice("", "Discord Default")];
   packs.extend(PACKS.iter().map(|pack| choice(pack.value, pack.label)));
   let mut fields = vec![
      select(
         PACK,
         "Soundpack",
         "Soundpack to use instead of the one set in Discord.",
         packs,
         "",
      ),
      notice("row:settings", ""),
      button(IMPORT, "Import", "primary medium"),
      button(EXPORT, "Export", "medium"),
      button(RESET, "Reset All", "critical medium"),
      button(DEBUG, "Debug", "overlay medium"),
      entry(
         SEARCH,
         "Search Sounds",
         "Search by name or ID",
         FieldKind::Basic(Kind::Text(String::new())),
      ),
   ];
   let search = model.search.to_lowercase();
   for sound in model.sounds() {
      let found = all
         || sound.name.to_lowercase().contains(&search)
         || sound.id.to_lowercase().contains(&search);
      if found {
         sound_fields(&mut fields, model, sound, &model.get(sound.id), all);
      }
   }
   define_page(&fields);
}

/// Shows the fields that matter for what each sound is set to.
pub fn show(model: &Model) {
   define(model, false);
}

fn text(key: &str) -> String {
   match get(key) {
      Value::Text(text) => text,
      _ => String::new(),
   }
}

/// What `sound` is saved as. Its fields have to be on the page.
fn saved(sound: &Sound) -> Override {
   let key = |part: &str| format!("{}.{part}", sound.id);
   Override {
      enabled: matches!(get(&key(ON)), Value::Switch(true)),
      volume:  match get(&key(VOLUME)) {
         Value::Number(volume) => percent(volume),
         _ => Override::default().volume,
      },
      source:  text(&key(SOURCE)),
      file:    text(&key(FILE)),
   }
}

/// Reads everything saved into `model`, whose names and files are known.
pub fn load(model: &mut Model) {
   // The host only returns saved values for settings already defined.
   define(model, true);
   model.pack = text(PACK);
   model.search = text(SEARCH);
   model.overrides = model
      .sounds()
      .map(|sound| (sound.id, model.settle(sound, saved(sound))))
      .collect();
}

/// Saves what `model` changed without the page, then shows it.
pub fn store(model: &Model) {
   define(model, true);
   for sound in model.sounds() {
      let (now, before) = (model.get(sound.id), saved(sound));
      let key = |part: &str| format!("{}.{part}", sound.id);
      if now.enabled != before.enabled {
         set(&key(ON), &Value::Switch(now.enabled));
      }
      if now.volume != before.volume {
         set(&key(VOLUME), &Value::Number(f64::from(now.volume)));
      }
      if now.source != before.source {
         set(&key(SOURCE), &Value::Text(now.source));
      }
      if now.file != before.file {
         set(&key(FILE), &Value::Text(now.file));
      }
   }
   show(model);
}
