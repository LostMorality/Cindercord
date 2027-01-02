//! The files on this computer behind the attachments of a message being sent,
//! for the `composer` surface's `sending-files` and `read-file`.
//!
//! The message box forgets its files before the request that posts the message
//! leaves, and that request only names them. So the files put in the tray are
//! noted where the chat pane takes them ([`crate::chat_files`]), with their
//! size, and what the client uploads is noted from its own request for a place
//! to put it, which gives a name and a size. An attachment is one of the files
//! when both agree, or when it is the only one of its size and kind, as one
//! can be given another name. Once a message is sent its files are forgotten. A
//! picture pasted from memory was never a file here, and has none.

use std::{
   collections::VecDeque,
   ffi::OsStr,
   fs::{
      self,
      File,
   },
   io::{
      Read as _,
      Seek as _,
      SeekFrom,
   },
   path::{
      Path,
      PathBuf,
   },
   sync::{
      Mutex,
      MutexGuard,
      PoisonError,
   },
};

use base64::{
   Engine as _,
   prelude::BASE64_STANDARD,
};
use phoenix_runtime::SurfaceError;
use serde::Deserialize;
use serde_json::json;

/// How many files are remembered, the oldest dropped first.
const REMEMBERED: usize = 256;
/// The most one read answers.
const MOST: u64 = 4 << 20;
/// What Discord puts before the name of a spoiler.
const SPOILER: &str = "SPOILER_";
/// What a picture pasted from memory is called, like many a file.
const PASTED: &str = "image";

#[derive(Clone, Debug, PartialEq, Eq)]
struct Staged {
   channel: u64,
   path:    PathBuf,
   size:    u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Uploaded {
   channel: u64,
   name:    String,
   size:    u64,
}

/// A file a plugin was told of, and may read.
struct Given {
   plugin: String,
   id:     u64,
   file:   Staged,
}

#[derive(Default)]
struct Files {
   staged:   VecDeque<Staged>,
   uploaded: VecDeque<Uploaded>,
   given:    VecDeque<Given>,
   last:     u64,
}

static FILES: Mutex<Files> = Mutex::new(Files {
   staged:   VecDeque::new(),
   uploaded: VecDeque::new(),
   given:    VecDeque::new(),
   last:     0,
});

fn files() -> MutexGuard<'static, Files> {
   FILES.lock().unwrap_or_else(PoisonError::into_inner)
}

fn remember<T>(list: &mut VecDeque<T>, item: T) {
   if list.len() >= REMEMBERED {
      list.pop_front();
   }
   list.push_back(item);
}

/// Notes the files `channel`'s tray takes.
pub fn staged(channel: u64, paths: &[PathBuf]) {
   let found = paths
      .iter()
      .filter_map(|path| {
         let about = fs::metadata(path).ok().filter(fs::Metadata::is_file)?;
         Some(Staged {
            channel,
            path: path.clone(),
            size: about.len(),
         })
      })
      .collect::<Vec<_>>();
   let mut files = files();
   for file in found {
      files.staged.retain(|held| held.channel != channel || held.path != file.path);
      remember(&mut files.staged, file);
   }
}

/// Notes what a `POST` to `path` asks a place to upload for.
pub fn uploading(path: &str, body: &[u8]) {
   #[derive(Deserialize)]
   struct Asked {
      files: Vec<Entry>,
   }
   #[derive(Deserialize)]
   struct Entry {
      filename:  String,
      file_size: u64,
   }
   let channel = path
      .split(['?', '#'])
      .next()
      .and_then(|path| path.strip_prefix("/channels/")?.strip_suffix("/attachments"))
      .and_then(|channel| channel.parse().ok());
   let Some(channel) = channel else {
      return;
   };
   let Ok(asked) = serde_json::from_slice::<Asked>(body) else {
      return;
   };
   let mut files = files();
   for entry in asked.files {
      remember(&mut files.uploaded, Uploaded {
         channel,
         name: entry.filename,
         size: entry.file_size,
      });
   }
}

/// Forgets the files of the message `body` that went out to `channel`.
pub fn sent(channel: u64, body: &[u8]) {
   #[derive(Deserialize)]
   struct Sent {
      #[serde(default)]
      attachments: Vec<Entry>,
   }
   #[derive(Deserialize)]
   struct Entry {
      filename: String,
   }
   let mut files = files();
   if !files.uploaded.iter().any(|held| held.channel == channel) {
      return;
   }
   let Ok(sent) = serde_json::from_slice::<Sent>(body) else {
      return;
   };
   let names = sent
      .attachments
      .into_iter()
      .map(|entry| entry.filename)
      .collect::<Vec<_>>();
   files.forget(channel, &names);
}

fn stem(name: &str) -> &str {
   Path::new(name)
      .file_stem()
      .and_then(OsStr::to_str)
      .unwrap_or(name)
}

impl Files {
   /// The size each of `names` was uploaded with to `channel`, the latest
   /// uploads of a name in the order they went out.
   fn sizes(&self, channel: u64, names: &[String]) -> Vec<Option<u64>> {
      names
         .iter()
         .enumerate()
         .map(|(at, name)| {
            let after = names[at..].iter().filter(|other| *other == name).count();
            self
               .uploaded
               .iter()
               .rev()
               .filter(|held| held.channel == channel && held.name == *name)
               .nth(after - 1)
               .map(|held| held.size)
         })
         .collect()
   }

   /// Whether more files here went up to `channel` as `name` than `names` has
   /// of it, as when another message with one is still on its way. Which of
   /// them it is can't be told then.
   fn unsure(&self, channel: u64, names: &[String], name: &str) -> bool {
      let wanted = names.iter().filter(|other| other.as_str() == name).count();
      let plain = name.strip_prefix(SPOILER).unwrap_or(name);
      let staged = self
         .staged
         .iter()
         .filter(|file| {
            let own = file.path.file_name().and_then(OsStr::to_str);
            file.channel == channel && own.is_some_and(|own| stem(own) == stem(plain))
         })
         .collect::<Vec<_>>();
      let mut uploads = 0;
      let mut paths = Vec::new();
      for held in &self.uploaded {
         if held.channel != channel || held.name != name {
            continue;
         }
         let same = staged.iter().any(|file| file.size == held.size);
         let before = paths.len();
         paths.extend(
            staged
               .iter()
               .filter(|file| if same { file.size == held.size } else { file.size > held.size })
               .map(|file| file.path.as_path()),
         );
         uploads += usize::from(paths.len() > before);
      }
      paths.sort_unstable();
      paths.dedup();
      uploads > wanted && paths.len() > wanted
   }

   /// The files behind the attachments `names` of a message to `channel`.
   fn behind(&self, channel: u64, names: &[String]) -> Vec<Option<Staged>> {
      let mut taken = Vec::new();
      names
         .iter()
         .zip(self.sizes(channel, names))
         .map(|(name, size)| {
            let size = size?;
            if self.unsure(channel, names, name) {
               return None;
            }
            let plain = name.strip_prefix(SPOILER).unwrap_or(name);
            let name_of = |file: &Staged| {
               let name = file.path.file_name().and_then(OsStr::to_str);
               name.unwrap_or_default().to_owned()
            };
            let fits = |by: &dyn Fn(&Staged, &str) -> bool| {
               self
                  .staged
                  .iter()
                  .rev()
                  .filter(|file| file.channel == channel && !taken.contains(&file.path))
                  .filter(|file| by(file, &name_of(file)))
                  .cloned()
                  .collect::<Vec<_>>()
            };
            let ends = |name: &str| Path::new(name).extension().map(OsStr::to_owned);
            let mut found = fits(&|file, own| file.size == size && own == plain)
               .into_iter()
               .next();
            if found.is_none() && stem(plain) != PASTED {
               let alike = fits(&|file, own| file.size == size && ends(own) == ends(plain));
               found = match &alike[..] {
                  // Discord makes some pictures and videos smaller first.
                  [] => {
                     fits(&|file, own| file.size > size && stem(own) == stem(plain))
                        .into_iter()
                        .next()
                  },
                  [only] => Some(only.clone()),
                  // Which of them it is can't be told.
                  _ => None,
               };
            }
            if let Some(file) = &found {
               taken.push(file.path.clone());
            }
            found
         })
         .collect()
   }

   /// Forgets the uploads `names` of a message to `channel` and the files
   /// behind them.
   fn forget(&mut self, channel: u64, names: &[String]) {
      let unsure = names
         .iter()
         .filter(|name| self.unsure(channel, names, name))
         .collect::<Vec<_>>();
      // Taking one of them off could leave the other message the wrong one.
      if !unsure.is_empty() {
         self
            .uploaded
            .retain(|held| held.channel != channel || !unsure.contains(&&held.name));
      }
      for file in self.behind(channel, names).into_iter().flatten() {
         self.staged.retain(|held| *held != file);
      }
      for name in names {
         let last = self
            .uploaded
            .iter()
            .rposition(|held| held.channel == channel && held.name == *name);
         if let Some(last) = last {
            self.uploaded.remove(last);
         }
      }
   }
}

/// `[{name, size, file}]` of the message the send hooks run for, `null`
/// outside of one. `file` is what [`read`] takes, `null` for one that is none
/// of the files here.
pub fn sending(plugin: &str, channel: u64) -> String {
   let Some(names) = phoenix_runtime::sending::attachments() else {
      return "null".to_owned();
   };
   let mut files = files();
   let found = files.behind(channel, &names);
   let answer = names
      .into_iter()
      .zip(found)
      .map(|(name, file)| {
         let size = file.as_ref().map(|file| file.size);
         let id = file.map(|file| {
            files.last += 1;
            let id = files.last;
            remember(&mut files.given, Given {
               plugin: plugin.to_owned(),
               id,
               file,
            });
            id.to_string()
         });
         json!({ "name": name, "size": size, "file": id })
      })
      .collect::<Vec<_>>();
   drop(files);
   serde_json::Value::from(answer).to_string()
}

/// Up to `length` bytes from `offset` of file `id`, which [`sending`] gave
/// `plugin`, as a JSON string of base64.
pub fn read(plugin: &str, id: u64, offset: u64, length: u64) -> Result<String, SurfaceError> {
   let file = files()
      .given
      .iter()
      .find(|given| given.id == id && given.plugin == plugin)
      .map(|given| given.file.clone())
      .ok_or(SurfaceError::Invalid)?;
   let bytes = part(&file, offset, length.min(MOST)).map_err(|err| {
      log::warn!("a file being sent can't be read: {err}");
      SurfaceError::Failed
   })?;
   Ok(format!("\"{}\"", BASE64_STANDARD.encode(bytes)))
}

fn part(file: &Staged, offset: u64, length: u64) -> std::io::Result<Vec<u8>> {
   let mut opened = File::open(&file.path)?;
   if opened.metadata()?.len() != file.size {
      return Err(std::io::Error::other("it changed since it was added"));
   }
   opened.seek(SeekFrom::Start(offset))?;
   let mut bytes = Vec::new();
   opened.take(length).read_to_end(&mut bytes)?;
   Ok(bytes)
}

#[cfg(test)]
mod tests {
   use super::*;

   fn files_of(staged: &[(&str, u64)], uploaded: &[(&str, u64)]) -> Files {
      Files {
         staged: staged
            .iter()
            .map(|(path, size)| {
               Staged {
                  channel: 5,
                  path:    PathBuf::from(path),
                  size:    *size,
               }
            })
            .collect(),
         uploaded: uploaded
            .iter()
            .map(|(name, size)| {
               Uploaded {
                  channel: 5,
                  name:    (*name).to_owned(),
                  size:    *size,
               }
            })
            .collect(),
         ..Files::default()
      }
   }

   fn found(files: &Files, channel: u64, names: &[&str]) -> Vec<Option<String>> {
      let names = names.iter().map(|name| (*name).to_owned()).collect::<Vec<_>>();
      files
         .behind(channel, &names)
         .into_iter()
         .map(|file| Some(file?.path.to_str()?.to_owned()))
         .collect()
   }

   #[test]
   fn a_file_is_known_by_its_name_and_size() {
      let files = files_of(&[("d/a.txt", 3), ("e/a.txt", 4), ("d/b.png", 9)], &[
         ("a.txt", 4),
         ("SPOILER_b.png", 9),
      ]);
      assert_eq!(found(&files, 5, &["a.txt", "SPOILER_b.png"]), [
         Some("e/a.txt".to_owned()),
         Some("d/b.png".to_owned()),
      ]);
      assert_eq!(found(&files, 6, &["a.txt"]), [None], "another chat's file");
      assert_eq!(found(&files, 5, &["c.txt"]), [None], "never uploaded");
   }

   #[test]
   fn a_new_name_keeps_the_file_by_its_size() {
      let files = files_of(&[("d/a.txt", 3)], &[("x81.txt", 3), ("x82.txt", 4)]);
      assert_eq!(found(&files, 5, &["x81.txt"]), [Some("d/a.txt".to_owned())]);
      assert_eq!(found(&files, 5, &["x82.txt"]), [None]);
   }

   #[test]
   fn one_of_two_alike_is_not_guessed() {
      let files = files_of(&[("d/a.txt", 3), ("d/b.txt", 3)], &[
         ("x81.txt", 3),
         ("b.txt", 3),
      ]);
      assert_eq!(found(&files, 5, &["x81.txt"]), [None]);
      assert_eq!(found(&files, 5, &["b.txt"]), [Some("d/b.txt".to_owned())]);
   }

   #[test]
   fn a_canceled_file_is_no_picture_from_memory() {
      let files = files_of(&[("d/private.png", 40)], &[("image.png", 40)]);
      assert_eq!(found(&files, 5, &["image.png"]), [None]);
   }

   #[test]
   fn a_file_is_forgotten_once_it_is_sent() {
      let mut files = files_of(&[("d/a.png", 3), ("d/b.png", 4)], &[("a.png", 3)]);
      files.forget(5, &["a.png".to_owned()]);
      assert_eq!(files.staged, files_of(&[("d/b.png", 4)], &[]).staged);
      assert!(files.uploaded.is_empty());
      files.uploaded = files_of(&[], &[("a.png", 3)]).uploaded;
      assert_eq!(found(&files, 5, &["a.png"]), [None]);
   }

   #[test]
   fn a_picture_from_memory_is_no_file() {
      let files = files_of(&[("d/image.png", 90), ("d/clip.mov", 90)], &[
         ("image.png", 40),
         ("clip.mp4", 40),
      ]);
      assert_eq!(found(&files, 5, &["image.png"]), [None]);
      assert_eq!(found(&files, 5, &["clip.mp4"]), [Some("d/clip.mov".to_owned())]);
   }

   #[test]
   fn two_of_one_name_are_two_files() {
      let files = files_of(&[("d/a.txt", 3), ("e/a.txt", 4)], &[
         ("a.txt", 9),
         ("a.txt", 3),
         ("a.txt", 4),
      ]);
      assert_eq!(found(&files, 5, &["a.txt", "a.txt"]), [
         Some("d/a.txt".to_owned()),
         Some("e/a.txt".to_owned()),
      ]);
   }

   #[test]
   fn one_name_in_two_messages_is_not_guessed() {
      let staged = [("d/a.txt", 3), ("e/a.txt", 4)];
      let mut files = files_of(&staged, &[("a.txt", 3), ("a.txt", 4)]);
      assert_eq!(found(&files, 5, &["a.txt"]), [None]);
      files.forget(5, &["a.txt".to_owned()]);
      assert_eq!(files.staged, files_of(&staged, &[]).staged);
      assert_eq!(found(&files, 5, &["a.txt"]), [None], "the other message");
      files.uploaded = files_of(&[], &[("a.txt", 3)]).uploaded;
      assert_eq!(found(&files, 5, &["a.txt"]), [Some("d/a.txt".to_owned())]);
   }

   #[test]
   fn a_file_added_again_after_an_edit_is_known() {
      let files = files_of(&[("d/a.txt", 4)], &[("a.txt", 3), ("a.txt", 4)]);
      assert_eq!(found(&files, 5, &["a.txt"]), [Some("d/a.txt".to_owned())]);
   }
}
