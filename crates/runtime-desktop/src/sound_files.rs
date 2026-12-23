//! The sound files a plugin keeps through the `sounds` interface.
//!
//! Each is a copy in the plugin's own folder. Its file name is its id: the
//! moment it was added, then the name the user knows it by.

use std::{
   fs,
   io::Read as _,
   path::{
      Component,
      Path,
      PathBuf,
   },
   sync::{
      Mutex,
      PoisonError,
   },
   time::{
      SystemTime,
      UNIX_EPOCH,
   },
};

use phoenix_runtime::{
   SoundFile,
   UiRefusal,
};
use phoenix_ui_desktop::Pick;

use crate::sound_clip;

const MAX_BYTES: u64 = 10 << 20;

/// Leaves room for the stamp within the 255 bytes a file name may have.
const MAX_NAME: usize = 200;

pub fn list(plugin: &str) -> Option<Vec<SoundFile>> {
   list_in(&folder(plugin)?)
}

fn list_in(folder: &Path) -> Option<Vec<SoundFile>> {
   let entries = match fs::read_dir(folder) {
      Ok(entries) => entries,
      Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Some(Vec::new()),
      Err(err) => {
         log::warn!("sound files: {err}");
         return None;
      },
   };
   let files = entries
      .filter_map(|entry| entry.and_then(|entry| listed(&entry)).transpose())
      .collect::<std::io::Result<Vec<_>>>();
   let mut files = match files {
      Ok(files) => files,
      Err(err) => {
         log::warn!("sound files: {err}");
         return None;
      },
   };
   files.sort_by(|one, other| one.id.cmp(&other.id));
   Some(files)
}

/// The kept file `entry` is, `None` for anything else in the folder.
fn listed(entry: &fs::DirEntry) -> std::io::Result<Option<SoundFile>> {
   let Ok(id) = entry.file_name().into_string() else {
      return Ok(None);
   };
   let Some(name) = name_of(&id).map(str::to_owned) else {
      return Ok(None);
   };
   Ok(entry
      .file_type()?
      .is_file()
      .then_some(SoundFile { id, name }))
}

/// Asks for a file, and keeps a copy when it holds a sound.
pub fn add(plugin: &str) -> Result<Option<SoundFile>, UiRefusal> {
   let pick = Pick {
      title:      "Choose a Sound",
      label:      "Sounds",
      extensions: &["mp3", "wav", "ogg", "m4a", "flac", "aac", "webm", "mp4"],
   };
   let Some(picked) = phoenix_ui_desktop::pick_path(&pick) else {
      return Ok(None);
   };
   let bytes = read(&picked).ok_or(UiRefusal::Failed)?;
   let name = picked
      .file_name()
      .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
   keep_sound(plugin, &name, &bytes).map(Some)
}

/// Keeps `bytes` as `name` when they hold a sound.
pub fn keep_sound(plugin: &str, name: &str, bytes: &[u8]) -> Result<SoundFile, UiRefusal> {
   if bytes.len() as u64 > MAX_BYTES || sound_clip::wav(bytes, 100).is_none() {
      return Err(UiRefusal::Failed);
   }
   store(plugin, name, bytes)
}

/// Keeps `bytes` as a file the user knows as `name`.
pub fn store(plugin: &str, name: &str, bytes: &[u8]) -> Result<SoundFile, UiRefusal> {
   let folder = folder(plugin).ok_or(UiRefusal::Failed)?;
   keep(&folder, name, bytes).map_err(|err| {
      log::warn!("sound files: keeping a file: {err}");
      UiRefusal::Failed
   })
}

/// The moment as milliseconds, later than every one given before, so no two
/// files share an id.
fn stamp() -> u64 {
   static LAST: Mutex<u64> = Mutex::new(0);
   let now = SystemTime::now()
      .duration_since(UNIX_EPOCH)
      .unwrap_or_default()
      .as_millis();
   let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
   *last = u64::try_from(now).unwrap_or_default().max(*last + 1);
   *last
}

fn keep(folder: &Path, name: &str, bytes: &[u8]) -> std::io::Result<SoundFile> {
   let stamp = stamp();
   let name = cut(name);
   let id = format!("{stamp:013} {name}");
   fs::create_dir_all(folder)?;
   // The dot keeps an unfinished copy out of the list.
   let pending = folder.join(format!(".{stamp}"));
   let kept = fs::write(&pending, bytes).and_then(|()| fs::rename(&pending, folder.join(&id)));
   if let Err(err) = kept {
      let _ = fs::remove_file(&pending);
      return Err(err);
   }
   Ok(SoundFile {
      id,
      name: name.to_owned(),
   })
}

pub fn delete(plugin: &str, id: &str) -> Option<()> {
   let path = path(&folder(plugin)?, id)?;
   fs::remove_file(path)
      .map_err(|err| log::warn!("sound files: deleting a file: {err}"))
      .ok()
}

pub fn bytes(plugin: &str, id: &str) -> Option<Vec<u8>> {
   read(&path(&folder(plugin)?, id)?)
}

fn folder(plugin: &str) -> Option<PathBuf> {
   let sounds = phoenix_runtime::state()?.home.join("sounds").join("files");
   inside(&sounds, plugin)
}

fn path(folder: &Path, id: &str) -> Option<PathBuf> {
   name_of(id)?;
   inside(folder, id)
}

/// `folder`'s own child `name`, never a path that leads anywhere else.
fn inside(folder: &Path, name: &str) -> Option<PathBuf> {
   let mut parts = Path::new(name).components();
   match (parts.next(), parts.next()) {
      (Some(Component::Normal(part)), None) if part == name => Some(folder.join(name)),
      _ => None,
   }
}

fn name_of(id: &str) -> Option<&str> {
   let (stamp, name) = id.split_once(' ')?;
   let stamped = !stamp.is_empty() && stamp.bytes().all(|digit| digit.is_ascii_digit());
   (stamped && !name.is_empty()).then_some(name)
}

/// `name` within [`MAX_NAME`] bytes.
fn cut(name: &str) -> &str {
   let name = if name.is_empty() { "sound" } else { name };
   let end = name
      .char_indices()
      .map(|(at, letter)| at + letter.len_utf8())
      .take_while(|&end| end <= MAX_NAME)
      .last()
      .unwrap_or_default();
   &name[..end]
}

fn read(path: &Path) -> Option<Vec<u8>> {
   let file = fs::File::open(path).ok()?;
   if !file.metadata().ok()?.is_file() {
      return None;
   }
   let mut bytes = Vec::new();
   file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
   (bytes.len() as u64 <= MAX_BYTES).then_some(bytes)
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn an_id_never_leaves_its_folder() {
      let folder = Path::new("files");
      for id in [
         "", "1 ", "a.mp3", "1 ../a", "1 a/b", "../1 a", "/1 a", "x1 a",
      ] {
         assert_eq!(path(folder, id), None, "{id}");
      }
      assert_eq!(path(folder, "1 a b.mp3"), Some(folder.join("1 a b.mp3")));
   }

   #[test]
   fn a_kept_file_is_listed_by_its_name() {
      let folder = std::env::temp_dir().join(format!("sound-files-{}", std::process::id()));
      let _ = fs::remove_dir_all(&folder);
      let kept = keep(&folder, "ding dong.mp3", b"sound").unwrap();
      assert_eq!(kept.name, "ding dong.mp3");
      fs::write(folder.join(".pending"), b"").unwrap();
      let again = keep(&folder, "ding dong.mp3", b"other").unwrap();
      assert_ne!(again.id, kept.id);
      assert_eq!(list_in(&folder), Some(vec![kept, again]));
      assert_eq!(list_in(&folder.join("none")), Some(Vec::new()));
      fs::remove_dir_all(&folder).unwrap();
   }

   #[test]
   fn a_long_name_is_cut_between_letters() {
      let name = "\u{e9}".repeat(150);
      assert_eq!(cut(&name).len(), MAX_NAME);
      assert_eq!(cut(""), "sound");
   }
}
