//! `dropped-files`: what the user drops on or pastes into a chat, offered to
//! plugins before the client stages it.
//!
//! Only this host holds paths: a plugin names a file by its place in the batch
//! and a path its listing answered.

use std::{
   collections::BTreeMap,
   fs::{
      self,
      File,
   },
   io::{
      Read as _,
      Seek as _,
      SeekFrom,
      Write as _,
   },
   path::{
      Path,
      PathBuf,
   },
   sync::{
      Arc,
      Mutex,
      OnceLock,
      Weak,
      atomic::{
         AtomicBool,
         AtomicU64,
         Ordering,
      },
   },
};

use wasmtime::component::{
   Accessor,
   HasSelf,
   Resource,
};

use crate::wasm::{
   Guest,
   bindings::sunbird::plugin::{
      dropped_files::{
         self,
         FolderFile,
         OfferedFile,
         Origin,
         StagedFile,
      },
      ui,
   },
   files,
   imports::{
      next_id,
      owner,
      refusal,
   },
   lock,
   session::{
      Session,
      off_thread,
   },
};

/// The most files one folder is listed with, all a zip holds without its
/// 64-bit form.
const MAX_FILES: usize = 0xFFFF;
/// The most one `read` answers.
const MAX_READ: u64 = 4 << 20;

struct Hook {
   id:      u64,
   session: Weak<Session>,
}

static HOOKS: Mutex<Vec<Hook>> = Mutex::new(Vec::new());

pub struct DropHook(u64);

impl Drop for DropHook {
   fn drop(&mut self) {
      lock(&HOOKS).retain(|hook| hook.id != self.0);
   }
}

/// A folder dropped, which its files are read from and nothing else, whatever
/// became of the names in it since.
#[cfg(unix)]
struct Folder(File);

#[cfg(unix)]
impl Folder {
   fn open(path: &Path) -> std::io::Result<Self> {
      File::open(path).map(Self)
   }

   /// Opens the file at `inside` one folder at a time, none of them a link.
   fn file(&self, inside: &Path) -> std::io::Result<File> {
      use std::{
         ffi::CString,
         os::{
            fd::{
               AsRawFd as _,
               FromRawFd as _,
            },
            unix::ffi::OsStrExt as _,
         },
      };

      let mut at = None::<File>;
      let mut parts = inside.iter().peekable();
      while let Some(part) = parts.next() {
         let name = CString::new(part.as_bytes())?;
         // A pipe put there would hold up an open that blocks.
         let kind = if parts.peek().is_some() { libc::O_DIRECTORY } else { libc::O_NONBLOCK };
         let dir = at.as_ref().unwrap_or(&self.0).as_raw_fd();
         // SAFETY: an open folder and a NUL-terminated name.
         let fd = unsafe {
            libc::openat(
               dir,
               name.as_ptr(),
               libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | kind,
            )
         };
         if fd < 0 {
            return Err(std::io::Error::last_os_error());
         }
         // SAFETY: just opened, and nothing else has it.
         at = Some(unsafe { File::from_raw_fd(fd) });
      }
      at.ok_or_else(|| std::io::ErrorKind::InvalidInput.into())
   }
}

/// A folder dropped, which its files are read from and nothing else, whatever
/// became of the names in it since.
#[cfg(windows)]
struct Folder {
   path: PathBuf,
   /// Where it is without any link.
   real: Vec<u16>,
}

#[cfg(windows)]
impl Folder {
   fn open(path: &Path) -> std::io::Result<Self> {
      use std::os::windows::fs::OpenOptionsExt as _;

      /// Opens a folder too.
      const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
      let folder = File::options()
         .access_mode(0)
         .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
         .open(path)?;
      Ok(Self {
         path: path.to_owned(),
         real: real_path(&folder)?,
      })
   }

   /// Opens the file at `inside` and then sees that it is there, and not where
   /// a link leads.
   fn file(&self, inside: &Path) -> std::io::Result<File> {
      use std::os::windows::ffi::OsStrExt as _;

      let file = File::open(self.path.join(inside))?;
      let mut wanted = self.real.clone();
      for part in inside {
         wanted.push(u16::from(b'\\'));
         wanted.extend(part.encode_wide());
      }
      if real_path(&file)? != wanted {
         return Err(std::io::Error::other("a link leads out of the folder"));
      }
      Ok(file)
   }
}

/// Where the open `file` is, with its volume and without any link.
#[cfg(windows)]
fn real_path(file: &File) -> std::io::Result<Vec<u16>> {
   use std::{
      ffi::c_void,
      os::windows::io::AsRawHandle as _,
   };

   #[link(name = "kernel32")]
   unsafe extern "system" {
      fn GetFinalPathNameByHandleW(
         file: *mut c_void,
         path: *mut u16,
         len: u32,
         flags: u32,
      ) -> u32;
   }
   /// `VOLUME_NAME_NT`, which a volume without a letter has too, and
   /// `FILE_NAME_OPENED`, which asks nothing of the folders above.
   const FLAGS: u32 = 0x2 | 0x8;

   let mut path = vec![0; 512];
   loop {
      let room = u32::try_from(path.len()).map_err(std::io::Error::other)?;
      // SAFETY: an open handle and a buffer of `room` units.
      let len =
         unsafe { GetFinalPathNameByHandleW(file.as_raw_handle(), path.as_mut_ptr(), room, FLAGS) };
      if len == 0 {
         return Err(std::io::Error::last_os_error());
      }
      // The length alone, or the room it takes when it did not fit.
      let fits = len < room;
      path.resize(len as usize, 0);
      if fits {
         return Ok(path);
      }
   }
}

/// One file or folder of a drop.
struct Root {
   path:   PathBuf,
   file:   OfferedFile,
   folder: Option<Folder>,
}

/// The files of one drop or paste.
struct Offer {
   channel: u64,
   pasted:  bool,
   /// Where the folders of every process are, and this drop's in its own.
   rooms:   PathBuf,
   number:  u64,
   roots:   Vec<Root>,
   /// What was listed of each folder, by its path from there: the only files
   /// in it that are read.
   listed:  Mutex<BTreeMap<u32, BTreeMap<String, PathBuf>>>,
   created: Mutex<Vec<(PathBuf, File)>>,
   /// Whether the plugin kept the files from the client.
   taken:   AtomicBool,
   staged:  AtomicBool,
}

pub struct Batch(Arc<Offer>);

/// Where created files are kept until the next start.
fn rooms(home: &Path) -> PathBuf {
   home.join("cache").join("dropped")
}

/// Locked by the process whose folder it is in while that runs.
const IN_USE: &str = "in use";

/// This process's own folder in `rooms`, made at its first use.
fn own_room(rooms: &Path) -> std::io::Result<PathBuf> {
   static LOCK: OnceLock<File> = OnceLock::new();
   let room = rooms.join(std::process::id().to_string());
   if LOCK.get().is_none() {
      fs::create_dir_all(&room)?;
      let file = File::create(room.join(IN_USE))?;
      // A second one that lost a race here goes on under the first's.
      if file.try_lock().is_ok() {
         let _ = LOCK.set(file);
      }
   }
   Ok(room)
}

/// Deletes what earlier runs created, but not what another Discord that still
/// runs did, which may yet have to upload it.
pub(crate) fn clean(home: &Path) {
   for room in fs::read_dir(rooms(home)).into_iter().flatten().flatten() {
      let room = room.path();
      if File::open(room.join(IN_USE)).is_ok_and(|file| file.try_lock().is_err()) {
         continue;
      }
      if let Err(err) = fs::remove_dir_all(&room) {
         log::warn!("dropped files: {}: {err}", room.display());
      }
   }
}

impl Offer {
   fn new(channel: u64, pasted: bool, paths: &[PathBuf], home: &Path) -> Option<Self> {
      static NEXT: AtomicU64 = AtomicU64::new(0);
      let roots = paths
         .iter()
         .map(|path| {
            let meta = fs::metadata(path).ok()?;
            let name = path.file_name()?.to_str()?.to_owned();
            Some(Root {
               path:   path.clone(),
               file:   OfferedFile {
                  name,
                  folder: meta.is_dir(),
                  size: if meta.is_dir() { 0 } else { meta.len() },
               },
               folder: meta.is_dir().then(|| Folder::open(path).ok()).flatten(),
            })
         })
         .collect::<Option<Vec<_>>>()?;
      Some(Self {
         channel,
         pasted,
         rooms: rooms(home),
         number: NEXT.fetch_add(1, Ordering::Relaxed),
         roots,
         listed: Mutex::default(),
         created: Mutex::default(),
         taken: AtomicBool::new(false),
         staged: AtomicBool::new(false),
      })
   }

   fn root(&self, index: u32) -> Result<&Root, String> {
      self
         .roots
         .get(index as usize)
         .ok_or_else(|| format!("no file {index} in this drop"))
   }

   fn folder_files(&self, index: u32) -> Result<Vec<FolderFile>, String> {
      let root = self.root(index)?;
      if !root.file.folder {
         return Err(format!("{} is no folder", root.file.name));
      }
      let mut files = Vec::new();
      walk(&root.path, "", &mut files).map_err(|err| err.to_string())?;
      let out = files
         .iter()
         .map(|(path, _, size)| {
            FolderFile {
               path: path.clone(),
               size: *size,
            }
         })
         .collect();
      lock(&self.listed).insert(
         index,
         files
            .into_iter()
            .filter_map(|(name, path, _)| {
               Some((name, path.strip_prefix(&root.path).ok()?.to_owned()))
            })
            .collect(),
      );
      Ok(out)
   }

   fn read(&self, index: u32, path: &str, offset: u64, length: u32) -> Result<Vec<u8>, String> {
      let root = self.root(index)?;
      let file = if root.file.folder {
         let inside = lock(&self.listed)
            .get(&index)
            .and_then(|files| files.get(path))
            .cloned()
            .ok_or_else(|| format!("{path} was not listed"))?;
         let folder = root
            .folder
            .as_ref()
            .ok_or_else(|| format!("{} can't be opened", root.file.name))?;
         let file = folder.file(&inside).map_err(|err| format!("{path}: {err}"))?;
         if !file.metadata().is_ok_and(|meta| meta.is_file()) {
            return Err(format!("{path} is no file any more"));
         }
         Ok(file)
      } else if path.is_empty() {
         File::open(&root.path)
      } else {
         return Err(format!("{} is no folder", root.file.name));
      };
      let mut bytes = Vec::new();
      file
         .and_then(|mut file| {
            file.seek(SeekFrom::Start(offset))?;
            file.take(u64::from(length).min(MAX_READ)).read_to_end(&mut bytes)
         })
         .map_err(|err| err.to_string())?;
      Ok(bytes)
   }

   fn create(&self, name: &str) -> Result<u32, String> {
      let dot = if name.starts_with('.') { "." } else { "" };
      let name = files::filename(name).map_err(|_| "not a file name".to_owned())?;
      let name = format!("{dot}{name}");
      let mut created = lock(&self.created);
      // A folder of its own keeps two files of one name apart.
      let dir = own_room(&self.rooms)
         .map_err(|err| err.to_string())?
         .join(self.number.to_string())
         .join(created.len().to_string());
      fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
      let path = dir.join(name);
      let file = File::create_new(&path).map_err(|err| err.to_string())?;
      created.push((path, file));
      u32::try_from(created.len() - 1).map_err(|err| err.to_string())
   }

   fn write(&self, created: u32, chunk: &[u8]) -> Result<(), String> {
      let mut files = lock(&self.created);
      let (_, file) = files
         .get_mut(created as usize)
         .ok_or_else(|| format!("no created file {created}"))?;
      if self.staged.load(Ordering::Acquire) {
         return Err("Discord has the files already".to_owned());
      }
      let written = file.write_all(chunk).map_err(|err| err.to_string());
      // Held through the write, so none is staged half written.
      drop(files);
      written
   }

   fn stage(&self, files: &[StagedFile]) -> Result<(), String> {
      let paths = {
         let created = lock(&self.created);
         let paths = files
            .iter()
            .map(|file| {
               match *file {
                  StagedFile::Original(index) => self.root(index).map(|root| root.path.clone()),
                  StagedFile::Created(index) => {
                     created
                        .get(index as usize)
                        .map(|(path, _)| path.clone())
                        .ok_or_else(|| format!("no created file {index}"))
                  },
               }
            })
            .collect::<Result<Vec<_>, _>>()?;
         if self.staged.swap(true, Ordering::AcqRel) {
            return Err("Discord has the files already".to_owned());
         }
         paths
      };
      self.hand_over(paths)
   }

   fn hand_over(&self, paths: Vec<PathBuf>) -> Result<(), String> {
      if paths.is_empty() {
         return Ok(());
      }
      crate::platform()
         .ok_or("no client yet")?
         .stage_files(self.channel, self.pasted, paths)
         .map_err(|err| refusal(err).to_string())
   }
}

/// Adds a new file `name` holding `bytes` to `channel`'s upload tray.
pub fn stage(channel: u64, name: &str, bytes: &[u8]) -> Result<(), String> {
   let home = &crate::state().ok_or("no client yet")?.home;
   let offer = Offer::new(channel, false, &[], home).ok_or("no files here")?;
   let file = offer.create(name)?;
   offer.write(file, bytes)?;
   // Nothing else opens the file while the client reads it.
   lock(&offer.created)
      .iter()
      .try_for_each(|(_, file)| file.sync_all())
      .map_err(|err| err.to_string())?;
   offer.stage(&[StagedFile::Created(file)])
}

impl Drop for Offer {
   /// Gives the client the files a plugin kept and never staged.
   fn drop(&mut self) {
      if *self.taken.get_mut() && !*self.staged.get_mut() {
         let paths = self.roots.iter().map(|root| root.path.clone()).collect();
         if let Err(err) = self.hand_over(paths) {
            log::warn!("dropped files: handing them back: {err}");
         }
      }
   }
}

/// The files in `dir`, each folder's by name, as `(path in the root, path,
/// size)`. Links are neither files nor folders to `read_dir`.
fn walk(dir: &Path, prefix: &str, files: &mut Vec<(String, PathBuf, u64)>) -> std::io::Result<()> {
   let mut entries = fs::read_dir(dir)?.collect::<Result<Vec<_>, _>>()?;
   entries.sort_by_key(fs::DirEntry::file_name);
   for entry in entries {
      let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
      let kind = entry.file_type()?;
      if kind.is_dir() {
         walk(&entry.path(), &format!("{name}/"), files)?;
      } else if kind.is_file() {
         if files.len() == MAX_FILES {
            return Err(std::io::Error::other(format!(
               "over {MAX_FILES} files in the folder"
            )));
         }
         files.push((name, entry.path(), entry.metadata()?.len()));
      }
   }
   Ok(())
}

/// Whether any plugin wants dropped files.
#[must_use]
pub fn wanted() -> bool {
   !lock(&HOOKS).is_empty()
}

/// Offers `paths`, dropped on or pasted into `channel`, to each plugin in
/// turn. Whether one took them, so the client must leave them.
#[must_use]
pub fn offer(channel: u64, pasted: bool, paths: &[PathBuf]) -> bool {
   let sessions = lock(&HOOKS)
      .iter()
      .filter_map(|hook| hook.session.upgrade())
      .collect::<Vec<_>>();
   let Some(home) = crate::state().map(|state| state.home.clone()) else {
      return false;
   };
   sessions.iter().any(|session| {
      let Some(offer) = Offer::new(channel, pasted, paths, &home).map(Arc::new) else {
         return false;
      };
      let given = Batch(Arc::clone(&offer));
      let taken = session
         .blocking("dropped files", async |accessor, exports| {
            let Some(handler) = exports.dropped_files.as_ref() else {
               return Ok(false);
            };
            let batch = accessor.with(|mut access| access.get().table.push(given))?;
            let taken = handler.call_offered(accessor, batch).await?;
            // Before the store is let go, where what the plugin queued may
            // stage the files at once.
            offer.taken.store(taken, Ordering::Release);
            Ok(taken)
         })
         .unwrap_or(false);
      offer.taken.store(taken, Ordering::Release);
      taken
   })
}

impl dropped_files::Host for Guest {
   fn hook_drops(&mut self) -> Result<Resource<DropHook>, ui::UiError> {
      crate::platform()
         .ok_or(ui::UiError::NotOnThisPlatform)?
         .takes_dropped_files()
         .map_err(refusal)?;
      let id = next_id();
      lock(&HOOKS).push(Hook {
         id,
         session: self.session.clone(),
      });
      self.table.push(DropHook(id)).map_err(|_| ui::UiError::Failed)
   }
}

impl dropped_files::HostDropHook for Guest {
   fn drop(&mut self, hook: Resource<DropHook>) -> wasmtime::Result<()> {
      self.table.delete(hook)?;
      Ok(())
   }
}

const GONE: &str = "the files are gone";

impl Guest {
   fn batch(&self, batch: &Resource<Batch>) -> Result<Arc<Offer>, String> {
      self
         .table
         .get(batch)
         .map(|batch| Arc::clone(&batch.0))
         .map_err(|_| GONE.to_owned())
   }
}

impl dropped_files::HostBatch for Guest {
   fn origin(&mut self, batch: Resource<Batch>) -> Origin {
      if self.batch(&batch).is_ok_and(|offer| offer.pasted) {
         Origin::Paste
      } else {
         Origin::Drop
      }
   }

   fn channel(&mut self, batch: Resource<Batch>) -> u64 {
      self.batch(&batch).map_or(0, |offer| offer.channel)
   }

   fn offered(&mut self, batch: Resource<Batch>) -> Vec<OfferedFile> {
      self
         .batch(&batch)
         .map_or_else(|_| Vec::new(), |offer| {
            offer.roots.iter().map(|root| root.file.clone()).collect()
         })
   }

   fn stage(&mut self, batch: Resource<Batch>, files: Vec<StagedFile>) -> Result<(), String> {
      let offer = self.batch(&batch)?;
      if !offer.taken.load(Ordering::Acquire) {
         return Err("Discord has the files already".to_owned());
      }
      offer.stage(&files)
   }

   fn drop(&mut self, batch: Resource<Batch>) -> wasmtime::Result<()> {
      self.table.delete(batch)?;
      Ok(())
   }
}

/// Runs `work` on `batch` off the plugin's thread.
async fn on<T: Send, R: Send + 'static>(
   accessor: &Accessor<T, HasSelf<Guest>>,
   batch: &Resource<Batch>,
   work: impl FnOnce(&Offer) -> Result<R, String> + Send + 'static,
) -> Result<R, String> {
   let offer = accessor.with(|mut access| access.get().batch(batch))?;
   off_thread(&owner(accessor), move || work(&offer))
      .await
      .ok_or_else(|| "no thread".to_owned())?
}

impl<T: Send> dropped_files::HostBatchWithStore<T> for HasSelf<Guest> {
   async fn folder_files(
      accessor: &Accessor<T, Self>,
      batch: Resource<Batch>,
      index: u32,
   ) -> Result<Vec<FolderFile>, String> {
      on(accessor, &batch, move |offer| offer.folder_files(index)).await
   }

   async fn read(
      accessor: &Accessor<T, Self>,
      batch: Resource<Batch>,
      index: u32,
      path: String,
      offset: u64,
      length: u32,
   ) -> Result<Vec<u8>, String> {
      on(accessor, &batch, move |offer| {
         offer.read(index, &path, offset, length)
      })
      .await
   }

   async fn create(
      accessor: &Accessor<T, Self>,
      batch: Resource<Batch>,
      name: String,
   ) -> Result<u32, String> {
      on(accessor, &batch, move |offer| offer.create(&name)).await
   }

   async fn write(
      accessor: &Accessor<T, Self>,
      batch: Resource<Batch>,
      created: u32,
      chunk: Vec<u8>,
   ) -> Result<(), String> {
      on(accessor, &batch, move |offer| offer.write(created, &chunk)).await
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   /// Makes `link` lead to the folder `to`.
   fn link(to: &Path, link: &Path) {
      #[cfg(unix)]
      std::os::unix::fs::symlink(to, link).unwrap();
      // Unlike a symbolic link, a junction takes no rights to make.
      #[cfg(windows)]
      assert!(
         std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args([link, to])
            .output()
            .unwrap()
            .status
            .success()
      );
   }

   #[test]
   fn a_folder_that_became_a_link_leads_nowhere() {
      let home = std::env::temp_dir().join(format!("sunbird-dropped-link-{}", std::process::id()));
      let _ = fs::remove_dir_all(&home);
      let folder = home.join("folder");
      let other = home.join("other");
      for (dir, text) in [(folder.join("sub"), "mine"), (other.clone(), "secret")] {
         fs::create_dir_all(&dir).unwrap();
         fs::write(dir.join("a.txt"), text).unwrap();
      }
      let offer = Offer::new(7, false, std::slice::from_ref(&folder), &home).unwrap();
      offer.folder_files(0).unwrap();
      assert_eq!(offer.read(0, "sub/a.txt", 0, 9).unwrap(), b"mine");
      fs::rename(folder.join("sub"), folder.join("was")).unwrap();
      link(&other, &folder.join("sub"));
      assert_eq!(fs::read(folder.join("sub").join("a.txt")).unwrap(), b"secret");
      assert!(offer.read(0, "sub/a.txt", 0, 9).is_err());
      drop(offer);

      // One that was a link when it was dropped is the user's choice.
      let through = home.join("through");
      link(&other, &through);
      let offer = Offer::new(7, false, &[through], &home).unwrap();
      offer.folder_files(0).unwrap();
      assert_eq!(offer.read(0, "a.txt", 0, 9).unwrap(), b"secret");
      drop(offer);
      let _ = fs::remove_dir_all(&home);
   }

   #[test]
   fn nothing_is_written_to_a_staged_file() {
      const CHUNK: usize = 8 << 20;
      let home = std::env::temp_dir().join(format!("sunbird-dropped-stage-{}", std::process::id()));
      let _ = fs::remove_dir_all(&home);
      let offer = Offer::new(7, false, &[], &home).unwrap();
      // Not made by `create`, whose folder the first test to use it locks.
      fs::create_dir_all(&home).unwrap();
      let path = home.join("a.zip");
      lock(&offer.created).push((path.clone(), File::create(&path).unwrap()));
      let chunk = vec![1; CHUNK];
      std::thread::scope(|scope| {
         let writer = scope.spawn(|| while offer.write(0, &chunk).is_ok() {});
         while fs::metadata(&path).unwrap().len() < 2 * CHUNK as u64 {
            std::thread::yield_now();
         }
         assert_eq!(offer.stage(&[]), Ok(()));
         let staged = fs::metadata(&path).unwrap().len();
         assert_eq!(staged % CHUNK as u64, 0, "a write was cut in two");
         writer.join().unwrap();
         assert_eq!(fs::metadata(&path).unwrap().len(), staged);
      });
      let _ = fs::remove_dir_all(&home);
   }

   #[test]
   fn only_what_was_dropped_is_read() {
      let home = std::env::temp_dir().join(format!("sunbird-dropped-{}", std::process::id()));
      let _ = fs::remove_dir_all(&home);
      let folder = home.join("in").join("my folder");
      fs::create_dir_all(folder.join("sub")).unwrap();
      fs::write(folder.join("b.txt"), "two").unwrap();
      fs::write(folder.join("sub").join("a.txt"), "three").unwrap();
      fs::write(folder.join("a.txt"), "one").unwrap();
      let secret = home.join("in").join("secret.txt");
      fs::write(&secret, "no").unwrap();
      let file = home.join("in").join("app.exe");
      fs::write(&file, "0123456789").unwrap();

      let offer = Offer::new(7, false, &[folder, file], &home).unwrap();
      assert_eq!(offer.read(0, "a.txt", 0, 9).unwrap_err(), "a.txt was not listed");
      let listed = offer.folder_files(0).unwrap();
      let names = listed.iter().map(|file| (file.path.as_str(), file.size));
      assert_eq!(names.collect::<Vec<_>>(), [
         ("a.txt", 3),
         ("b.txt", 3),
         ("sub/a.txt", 5)
      ]);
      assert_eq!(offer.read(0, "sub/a.txt", 0, 99).unwrap(), b"three");
      assert!(offer.read(0, "../secret.txt", 0, 9).is_err());
      assert!(offer.read(1, "../secret.txt", 0, 9).is_err());
      assert!(offer.read(2, "", 0, 9).is_err());
      assert!(offer.folder_files(1).is_err());
      assert_eq!(offer.read(1, "", 4, 3).unwrap(), b"456");
      assert_eq!(offer.read(1, "", 10, 3).unwrap(), b"");

      // Two files of one name are kept apart.
      assert_eq!(offer.create("a.zip"), Ok(0));
      assert_eq!(offer.create("a.zip"), Ok(1));
      offer.write(0, b"PK").unwrap();
      offer.write(0, b"..").unwrap();
      assert!(offer.write(2, b"").is_err());
      let made = lock(&offer.created)[0].0.clone();
      assert_eq!(made.file_name().unwrap(), "a.zip");
      assert_eq!(fs::read(&made).unwrap(), b"PK..");
      assert_eq!(offer.create("../../up.zip"), Ok(2));
      assert!(lock(&offer.created)[2].0.starts_with(rooms(&home)));

      assert!(offer.stage(&[StagedFile::Created(9)]).is_err());
      assert_eq!(offer.stage(&[]), Ok(()));
      assert!(offer.stage(&[]).is_err());
      drop(offer);
      // This process still runs, so only what another left goes.
      let left = rooms(&home).join("left");
      fs::create_dir_all(left.join("0")).unwrap();
      fs::write(left.join(IN_USE), "").unwrap();
      clean(&home);
      assert!(!left.exists());
      assert!(made.exists());
      let _ = fs::remove_dir_all(&home);
   }
}
