//! `file-picker`, `files` and `apps`.
//!
//! `files` saves into the user's Downloads folder, picks files, holds pictures
//! in memory and writes exports, where only this host holds paths and open
//! files. `file-picker` reads a document picked on a phone. `apps` opens the
//! app links Equicord's `OpenInApp` makes.

use std::{
   fs::{
      self,
      File,
      OpenOptions,
   },
   io::{
      self,
      Read as _,
      Write as _,
   },
   path::{
      Path,
      PathBuf,
   },
   sync::{
      Arc,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
   time::SystemTime,
};

use wasmtime::component::{
   Accessor,
   HasSelf,
   Resource,
};

use crate::wasm::{
   Guest,
   bindings::sunbird::plugin::{
      apps,
      commands,
      file_picker::{
         self,
         PickError,
      },
      files::{
         self,
         FileError as Error,
      },
      ui,
   },
   imports::{
      owner,
      refusal,
   },
   session::off_thread,
};

/// The most `files.save` writes at once.
pub const MAX_SAVE: usize = 100 * 1024 * 1024;
/// Characters a saved name keeps, its extension included.
const MAX_NAME: usize = 180;
/// The highest ` (n)` tried before giving up on a name.
const MAX_COPIES: u32 = 9999;

/// The most `files.show-picture` takes at once.
const MAX_PICTURE: usize = 16 * 1024 * 1024;
/// Characters of a picker's title and of each extension it is given.
const MAX_TITLE: usize = 64;

/// Shared by the phone's picker and save confirmation, and by JS Save As.
static ASKING: AtomicBool = AtomicBool::new(false);

pub(crate) struct Asking;

impl Asking {
   pub(crate) fn start() -> Option<Self> {
      (!ASKING.swap(true, Ordering::AcqRel)).then(|| Self)
   }

   // A plugin can wait behind its own I/O without blocking other plugins' dialogs.
   fn job<T, E>(busy: E, run: impl FnOnce() -> Result<T, E>) -> impl FnOnce() -> Result<T, E> {
      move || {
         let _asking = Self::start().ok_or(busy)?;
         run()
      }
   }
}

impl Drop for Asking {
   fn drop(&mut self) {
      ASKING.store(false, Ordering::Release);
   }
}

/// Phone transfers need copies on both sides of the bridge.
pub const MOBILE_LIMIT: usize = 16 * 1024 * 1024;

#[derive(Clone)]
pub struct Folder(PathBuf);

pub struct Output {
   name: String,
   file: Arc<fs::File>,
}

impl From<std::io::Error> for Error {
   fn from(err: std::io::Error) -> Self {
      match err.kind() {
         std::io::ErrorKind::AlreadyExists => Self::AlreadyExists,
         _ => Self::Disk,
      }
   }
}

fn desktop() -> Result<&'static dyn crate::Platform, Error> {
   crate::platform()
      .filter(|p| matches!(p.host().0, "windows" | "macos" | "linux"))
      .ok_or(Error::NotOnThisPlatform)
}

pub(super) fn filename(suggested: &str) -> Result<String, Error> {
   let mut name = suggested
      .trim_matches([' ', '.'])
      .replace(|c: char| c.is_control() || r#"<>:"/\|?*"#.contains(c), "_");
   if name.is_empty() || name.len() > 240 {
      return Err(Error::InvalidName);
   }
   // Windows treats device names as devices even with an extension.
   let stem = name.split('.').next().unwrap_or_default();
   let stem = stem.trim_end().to_ascii_uppercase();
   if matches!(
      stem.as_str(),
      "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$"
   ) || ["COM", "LPT"].iter().any(|prefix| {
      stem
         .strip_prefix(prefix)
         .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
   }) {
      name.insert(0, '_');
   }
   Ok(name)
}

fn directory(path: &Path) -> Result<(), Error> {
   let meta = fs::symlink_metadata(path)?;
   #[cfg(windows)]
   {
      use std::os::windows::fs::MetadataExt;
      // Junctions, too, can redirect writes out of the export tree.
      if meta.file_attributes() & 0x400 != 0 {
         return Err(Error::Disk);
      }
   }
   meta.is_dir().then_some(()).ok_or(Error::Disk)
}

impl Folder {
   fn new(home: &Path, plugin: &str) -> Result<Self, Error> {
      let root = home.join("exports");
      fs::create_dir_all(&root)?;
      directory(&root)?;
      let stamp = SystemTime::UNIX_EPOCH
         .elapsed()
         .map_err(|_| Error::Disk)?
         .as_nanos();
      let path = root.join(format!("{}-{stamp}", filename(plugin)?));
      let dir = &mut fs::DirBuilder::new();
      #[cfg(unix)]
      std::os::unix::fs::DirBuilderExt::mode(dir, 0o700);
      dir.create(&path)?;
      Ok(Self(path))
   }

   fn checked(&self) -> Result<&Path, Error> {
      directory(self.0.parent().ok_or(Error::Disk)?)?;
      directory(&self.0)?;
      Ok(&self.0)
   }

   fn create(&self, suggested: &str) -> Result<Output, Error> {
      Output::create(&self.checked()?.join(filename(suggested)?))
   }
}

impl Output {
   fn create(path: &Path) -> Result<Self, Error> {
      let name = path.file_name().ok_or(Error::InvalidName)?;
      let mut options = fs::File::options();
      options.write(true).create_new(true);
      #[cfg(unix)]
      std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
      Ok(Self {
         name: name.to_string_lossy().into_owned(),
         file: Arc::new(options.open(path)?),
      })
   }
}

/// Asks where to save `bytes` and writes them to a new file. Returns its name,
/// or `None` when the user cancelled. Blocks.
pub fn save_bytes(suggested: &str, bytes: &[u8]) -> Result<Option<String>, &'static str> {
   let save = || {
      let platform = desktop()?;
      let choice = platform.save_path(&filename(suggested)?);
      let Some(path) = choice.map_err(|_| Error::Dialog)? else {
         return Ok(None);
      };
      if !path.is_absolute() {
         return Err(Error::Dialog);
      }
      let output = Output::create(&path)?;
      if let Err(err) = (&*output.file).write_all(bytes) {
         // Half a file is no use, and would block another try. Windows
         // removes a file only once it is closed.
         drop(output);
         let _ = fs::remove_file(&path);
         return Err(err.into());
      }
      Ok(Some(output.name))
   };
   save().map_err(|err| {
      match err {
         Error::NotOnThisPlatform => "saving files works on desktop only",
         Error::InvalidName => "not a file name",
         Error::AlreadyExists => "a file of that name is there already",
         Error::Disk => "the file could not be written",
         Error::Dialog => "the Save As dialog could not be shown",
      }
   })
}

// Neither line breaks nor directional overrides belong in a confirmation sheet.
fn mobile_name(suggested: &str) -> Result<String, Error> {
   if suggested.contains(|c| matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')) {
      return Err(Error::InvalidName);
   }
   filename(suggested)
}

/// Only the leaf crosses the plugin boundary, even for an unusual document provider.
pub(crate) fn pick(
   plugin: &str,
   active: &dyn Fn() -> bool,
) -> Result<Option<crate::arguments::Attachment>, PickError> {
   let platform = crate::platform().ok_or(PickError::NotOnThisPlatform)?;
   let Some(mut file) = platform.pick_file(plugin, active).map_err(|why| match why {
      crate::UiRefusal::NotOnThisPlatform => PickError::NotOnThisPlatform,
      crate::UiRefusal::NotFoundInThisBuild => PickError::Dialog,
      crate::UiRefusal::Failed => PickError::Unreadable,
   })? else {
      return Ok(None);
   };
   if file.bytes.len() > MOBILE_LIMIT {
      return Err(PickError::Unreadable);
   }
   let leaf = file.filename.rsplit(['/', '\\']).next().unwrap_or_default();
   file.filename = mobile_name(leaf).unwrap_or_else(|_| "file".to_owned());
   Ok(Some(file))
}

/// Android creates a new Downloads entry only after confirmation.
pub(crate) fn download(
   plugin: &str,
   suggested: &str,
   data: &[u8],
   active: &dyn Fn() -> bool,
) -> Result<Option<String>, Error> {
   let platform = crate::platform().ok_or(Error::NotOnThisPlatform)?;
   let name = mobile_name(suggested)?;
   platform.save_download(plugin, &name, data, active).map_err(|why| match why {
      crate::UiRefusal::NotOnThisPlatform => Error::NotOnThisPlatform,
      crate::UiRefusal::NotFoundInThisBuild => Error::Dialog,
      crate::UiRefusal::Failed => Error::Disk,
   })
}

async fn dialog<T, R: Send + 'static, E: Copy + Send + 'static>(
   accessor: &Accessor<T, HasSelf<Guest>>,
   busy: E,
   run: impl FnOnce(&str, &dyn Fn() -> bool) -> Result<R, E> + Send + 'static,
) -> Result<R, E> {
   let session = accessor.with(|mut access| {
      let guest = access.get();
      (!guest.blocking).then(|| guest.session.clone())
   }).ok_or(busy)?;
   let plugin = owner(accessor);
   let name = plugin.name.clone();
   let job = Asking::job(busy, move || {
      run(&name, &|| {
         session.upgrade().is_some_and(|session| {
            session.plugin.upgrade().and_then(|plugin| plugin.session())
               .is_some_and(|current| Arc::ptr_eq(&current, &session))
         })
      })
   });
   off_thread(&plugin, job).await.ok_or(busy)?
}

impl file_picker::Host for Guest {}

impl<T: Send> file_picker::HostWithStore<T> for HasSelf<Guest> {
   async fn pick(accessor: &Accessor<T, Self>) -> Result<Option<commands::File>, PickError> {
      Ok(dialog(accessor, PickError::Dialog, pick).await?.map(Into::into))
   }
}

impl files::Host for Guest {
   fn show_picture(&mut self, bytes: Vec<u8>) -> Result<String, String> {
      if bytes.len() > MAX_PICTURE {
         return Err(format!("{} bytes is over the {MAX_PICTURE} byte limit", bytes.len()));
      }
      if !is_picture(&bytes) {
         return Err("not a PNG, JPEG, GIF, WebP, AVIF or BMP picture".to_owned());
      }
      crate::platform()
         .ok_or_else(|| "no client yet".to_owned())?
         .show_picture(bytes)
         .map_err(|err| refusal(err).to_string())
   }

   fn new_folder(&mut self) -> Result<Resource<Folder>, Error> {
      desktop()?;
      let home = &crate::state().ok_or(Error::Disk)?.home;
      let folder = Folder::new(home, &self.plugin.name)?;
      self.table.push(folder).map_err(|_| Error::Disk)
   }
}

fn is_picture(bytes: &[u8]) -> bool {
   bytes.starts_with(b"\x89PNG\r\n\x1a\n")
      || bytes.starts_with(b"\xff\xd8\xff")
      || bytes.starts_with(b"GIF8")
      || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"))
      || is_bitmap(bytes)
      || is_avif(bytes)
}

/// A Windows bitmap: its own length, then a header of a known size whose
/// pixels start inside it.
fn is_bitmap(bytes: &[u8]) -> bool {
   const HEADERS: [u32; 6] = [12, 40, 52, 56, 108, 124];
   let word = |at: usize| {
      let word = bytes.get(at..at + 4)?;
      Some(u32::from_le_bytes(word.try_into().ok()?))
   };
   bytes.starts_with(b"BM")
      && word(14).is_some_and(|header| HEADERS.contains(&header))
      && word(10).is_some_and(|pixels| (26..bytes.len()).contains(&(pixels as usize)))
}

/// An ISO media file that names AVIF among its brands.
fn is_avif(bytes: &[u8]) -> bool {
   let Some(size) = bytes.get(..4).and_then(|size| <[u8; 4]>::try_from(size).ok()) else {
      return false;
   };
   let end = (u32::from_be_bytes(size) as usize).min(bytes.len()).min(256);
   if bytes.get(4..8) != Some(b"ftyp") || end < 16 {
      return false;
   }
   let is = |brand: &[u8]| matches!(brand, b"avif" | b"avis");
   // The minor version stands between the major brand and the others.
   is(&bytes[8..12]) || bytes[16..end].as_chunks::<4>().0.iter().any(|brand| is(brand))
}

/// The file the user picks, or `None` when they picked nothing.
fn open_file(title: &str, extensions: &[String]) -> Result<Option<files::PickedFile>, String> {
   let safe = |ext: &String| {
      !ext.is_empty() && ext.len() <= MAX_TITLE && ext.chars().all(|ch| ch.is_ascii_alphanumeric())
   };
   if !extensions.iter().all(safe) {
      return Err("an extension is letters and digits without the dot".to_owned());
   }
   let title = title
      .chars()
      .filter(|ch| !ch.is_control())
      .take(MAX_TITLE)
      .collect::<String>();
   let picked = crate::platform()
      .ok_or_else(|| "no client yet".to_owned())?
      .open_file(&title, extensions)
      .map_err(|err| refusal(err).to_string())?;
   let Some(path) = picked else {
      return Ok(None);
   };
   let bytes = read_capped(&path).map_err(|err| err.to_string())?;
   let name = path
      .file_name()
      .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
   Ok(Some(files::PickedFile { name, bytes }))
}

fn read_capped(path: &Path) -> io::Result<Vec<u8>> {
   let mut bytes = Vec::new();
   // One byte past the limit tells a file at it from one over it.
   File::open(path)?
      .take(MAX_SAVE as u64 + 1)
      .read_to_end(&mut bytes)?;
   if bytes.len() > MAX_SAVE {
      return Err(io::Error::other(format!("the file is over the {MAX_SAVE} byte limit")));
   }
   Ok(bytes)
}

/// The most pixels `files.draw-emoji` draws an emoji wide.
const MAX_EMOJI: u32 = 512;
/// Bytes of the longest joined emoji, with room to spare.
const MAX_SEQUENCE: usize = 128;

impl<T: Send> files::HostWithStore<T> for HasSelf<Guest> {
   async fn stage(
      accessor: &Accessor<T, Self>,
      channel: u64,
      name: String,
      bytes: Vec<u8>,
   ) -> Result<(), String> {
      if bytes.len() > MAX_SAVE {
         return Err(format!("{} bytes is over the {MAX_SAVE} byte limit", bytes.len()));
      }
      if channel == 0 {
         return Err("no channel".to_owned());
      }
      off_thread(&owner(accessor), move || crate::wasm::dropped::stage(channel, &name, &bytes))
         .await
         .ok_or_else(|| "no thread".to_owned())?
   }

   async fn draw_emoji(
      accessor: &Accessor<T, Self>,
      emoji: String,
      side: u32,
   ) -> Result<files::EmojiPicture, String> {
      if emoji.len() > MAX_SEQUENCE || !(1..=MAX_EMOJI).contains(&side) {
         return Err("not an emoji this can draw".to_owned());
      }
      let drawn = off_thread(&owner(accessor), move || {
         crate::platform()
            .ok_or_else(|| "no client yet".to_owned())?
            .draw_emoji(&emoji, side)
      })
      .await
      .ok_or_else(|| "no thread".to_owned())??;
      Ok(files::EmojiPicture {
         png:      drawn.png,
         width:    drawn.width,
         baseline: drawn.baseline,
      })
   }

   async fn save(
      accessor: &Accessor<T, Self>,
      name: String,
      bytes: Vec<u8>,
   ) -> Result<String, String> {
      if bytes.len() > MAX_SAVE {
         return Err(format!("{} bytes is over the {MAX_SAVE} byte limit", bytes.len()));
      }
      let plugin = owner(accessor);
      let saved = off_thread(&plugin, move || {
         let dir = downloads().ok_or_else(|| "no Downloads folder".to_owned())?;
         save_into(&dir, &name, &bytes).map_err(|err| err.to_string())
      })
      .await
      .ok_or_else(|| "no thread".to_owned())??;
      log::info!("[{}] saved {}", plugin.name, saved.display());
      Ok(saved.to_string_lossy().into_owned())
   }

   async fn open(
      accessor: &Accessor<T, Self>,
      title: String,
      extensions: Vec<String>,
   ) -> Result<Option<files::PickedFile>, String> {
      let plugin = owner(accessor);
      off_thread(&plugin, move || open_file(&title, &extensions))
         .await
         .ok_or_else(|| "no thread".to_owned())?
   }

   async fn save_to_downloads(
      accessor: &Accessor<T, Self>,
      suggested: String,
      data: Vec<u8>,
   ) -> Result<Option<String>, Error> {
      // Reject before the I/O queue takes ownership of the buffer.
      if data.len() > MOBILE_LIMIT {
         return Err(Error::Disk);
      }
      dialog(accessor, Error::Dialog, move |name, active| {
         download(name, &suggested, &data, active)
      }).await
   }

   async fn save_as(
      accessor: &Accessor<T, Self>,
      suggested: String,
   ) -> Result<Option<Resource<Output>>, Error> {
      if accessor.with(|mut access| access.get().blocking) {
         return Err(Error::Dialog);
      }
      let platform = desktop()?;
      let name = filename(&suggested)?;
      let plugin = owner(accessor);
      let choice = off_thread(&plugin, move || platform.save_path(&name))
         .await
         .and_then(Result::ok)
         .ok_or(Error::Dialog)?;
      let Some(path) = choice else {
         return Ok(None);
      };
      if !path.is_absolute() {
         return Err(Error::Dialog);
      }
      let output = off_thread(&plugin, move || Output::create(&path))
         .await
         .ok_or(Error::Disk)??;
      accessor
         .with(|mut access| access.get().table.push(output))
         .map(Some)
         .map_err(|_| Error::Disk)
   }
}

impl files::HostFolder for Guest {
   fn create(
      &mut self,
      folder: Resource<Folder>,
      suggested: String,
   ) -> Result<Resource<Output>, Error> {
      let folder = self.table.get(&folder).map_err(|_| Error::Disk)?;
      let output = folder.create(&suggested)?;
      self.table.push(output).map_err(|_| Error::Disk)
   }

   fn drop(&mut self, folder: Resource<Folder>) -> wasmtime::Result<()> {
      self.table.delete(folder)?;
      Ok(())
   }
}

impl files::HostFile for Guest {
   fn name(&mut self, file: Resource<Output>) -> String {
      self.table.get(&file).map_or_default(|out| out.name.clone())
   }

   fn drop(&mut self, file: Resource<Output>) -> wasmtime::Result<()> {
      self.table.delete(file)?;
      Ok(())
   }
}

impl<T: Send> files::HostFileWithStore<T> for HasSelf<Guest> {
   async fn write(
      accessor: &Accessor<T, Self>,
      file: Resource<Output>,
      chunk: Vec<u8>,
   ) -> Result<(), Error> {
      let file = accessor
         .with(|mut access| {
            let table = &access.get().table;
            table.get(&file).map(|out| Arc::clone(&out.file))
         })
         .map_err(|_| Error::Disk)?;
      off_thread(&owner(accessor), move || (&*file).write_all(&chunk))
         .await
         .ok_or(Error::Disk)??;
      Ok(())
   }
}

impl<T: Send> files::HostFolderWithStore<T> for HasSelf<Guest> {
   async fn show(accessor: &Accessor<T, Self>, folder: Resource<Folder>) -> Result<(), Error> {
      let folder = accessor
         .with(|mut access| access.get().table.get(&folder).cloned())
         .map_err(|_| Error::Disk)?;
      off_thread(&owner(accessor), move || {
         desktop()?
            .show_folder(folder.checked()?)
            .map_err(|_| Error::Dialog)
      })
      .await
      .ok_or(Error::Disk)?
   }
}

/// `name` as a file name any desktop file system takes: its last path part,
/// without control characters or ones Windows refuses, reserved device names
/// or trailing dots and spaces.
#[must_use]
pub fn sanitize(name: &str) -> String {
   let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
   let cleaned = last
      .chars()
      .map(|ch| {
         if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
            '_'
         } else {
            ch
         }
      })
      .collect::<String>();
   let trimmed = cleaned.trim().trim_end_matches(['.', ' ']);
   let mut name = if trimmed.is_empty() || trimmed.chars().all(|ch| ch == '.') {
      "download".to_owned()
   } else {
      trimmed.to_owned()
   };
   if reserved(name.split('.').next().unwrap_or_default()) {
      name = format!("_{name}");
   }
   if name.chars().count() > MAX_NAME {
      let (stem, extension) = split(&name);
      let keep = MAX_NAME.saturating_sub(extension.chars().count()).max(1);
      name = stem.chars().take(keep).collect::<String>() + extension;
   }
   name
}

/// `name`'s stem and its extension with the dot, which a leading dot alone
/// doesn't start.
fn split(name: &str) -> (&str, &str) {
   match name.rfind('.') {
      Some(at) if at > 0 && at + 1 < name.len() => name.split_at(at),
      _ => (name, ""),
   }
}

/// Windows device names, which no file may be called, whatever follows the
/// first dot.
fn reserved(stem: &str) -> bool {
   let upper = stem.trim_end().to_ascii_uppercase();
   matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
      || ["COM", "LPT"].iter().any(|prefix| {
         upper.strip_prefix(prefix).is_some_and(|digit| {
            digit.len() == 1 && digit.as_bytes()[0].is_ascii_digit() && digit != "0"
         })
      })
}

/// Writes `bytes` into `dir` under `name` sanitized, adding ` (1)`, ` (2)` and
/// so on to a taken name, and returns the path written.
pub fn save_into(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<PathBuf> {
   std::fs::create_dir_all(dir)?;
   let name = sanitize(name);
   let (stem, extension) = split(&name);
   for copy in 0..=MAX_COPIES {
      let candidate = if copy == 0 {
         name.clone()
      } else {
         format!("{stem} ({copy}){extension}")
      };
      let path = dir.join(candidate);
      // `create_new` fails on a taken name, so a file written meanwhile is
      // never overwritten.
      let mut file = match OpenOptions::new().write(true).create_new(true).open(&path) {
         Ok(file) => file,
         Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
         Err(err) => return Err(err),
      };
      if let Err(err) = file.write_all(bytes).and_then(|()| file.sync_all()) {
         drop(file);
         let _ = std::fs::remove_file(&path);
         return Err(err);
      }
      return Ok(path);
   }
   Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{name} and {MAX_COPIES} copies exist")))
}

/// The user's Downloads folder, as Explorer has it.
#[cfg(windows)]
#[must_use]
pub fn downloads() -> Option<PathBuf> {
   use std::{
      ffi::{
         OsString,
         c_void,
      },
      os::windows::ffi::OsStringExt as _,
      ptr,
   };

   #[repr(C)]
   struct Guid {
      data1: u32,
      data2: u16,
      data3: u16,
      data4: [u8; 8],
   }

   /// `FOLDERID_Downloads`
   static DOWNLOADS: Guid = Guid {
      data1: 0x374D_E290,
      data2: 0x123F,
      data3: 0x4565,
      data4: [0x91, 0x64, 0x39, 0xC4, 0x92, 0x5E, 0x46, 0x7B],
   };

   #[link(name = "shell32")]
   unsafe extern "system" {
      fn SHGetKnownFolderPath(
         id: *const Guid,
         flags: u32,
         token: *mut c_void,
         path: *mut *mut u16,
      ) -> i32;
   }

   #[link(name = "ole32")]
   unsafe extern "system" {
      fn CoTaskMemFree(memory: *mut c_void);
   }

   let mut path = ptr::null_mut::<u16>();
   // SAFETY: `DOWNLOADS` is a valid KNOWNFOLDERID, a null token means the
   // current user, and `path` receives a buffer the call allocates.
   let result =
      unsafe { SHGetKnownFolderPath(&raw const DOWNLOADS, 0, ptr::null_mut(), &raw mut path) };
   let found = (result >= 0 && !path.is_null()).then(|| {
      let mut len = 0;
      // SAFETY: on success `path` is a NUL-terminated UTF-16 string.
      while unsafe { *path.add(len) } != 0 {
         len += 1;
      }
      // SAFETY: the `len` units before the NUL are initialized.
      let units = unsafe { std::slice::from_raw_parts(path, len) };
      PathBuf::from(OsString::from_wide(units))
   });
   // SAFETY: the buffer is the call's to free with `CoTaskMemFree`, even on
   // failure, and freeing null does nothing.
   unsafe { CoTaskMemFree(path.cast()) };
   found
      .filter(|path| path.is_absolute())
      .or_else(|| std::env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join("Downloads")))
}

/// The user's Downloads folder: `XDG_DOWNLOAD_DIR`, else the one
/// `user-dirs.dirs` names, else `~/Downloads`.
#[cfg(not(windows))]
#[must_use]
pub fn downloads() -> Option<PathBuf> {
   let home = std::env::var_os("HOME").map(PathBuf::from)?;
   if let Some(dir) = std::env::var_os("XDG_DOWNLOAD_DIR").map(PathBuf::from)
      && dir.is_absolute()
   {
      return Some(dir);
   }
   let config = std::env::var_os("XDG_CONFIG_HOME")
      .map(PathBuf::from)
      .filter(|dir| dir.is_absolute())
      .unwrap_or_else(|| home.join(".config"));
   let named = std::fs::read_to_string(config.join("user-dirs.dirs"))
      .ok()
      .and_then(|dirs| {
         dirs.lines().find_map(|line| {
            let value = line.trim().strip_prefix("XDG_DOWNLOAD_DIR=")?.trim_matches('"');
            value
               .strip_prefix("$HOME/")
               .map(|rest| home.join(rest))
               .or_else(|| value.starts_with('/').then(|| PathBuf::from(value)))
         })
      });
   Some(named.unwrap_or_else(|| home.join("Downloads")))
}

/// A link start and the test for what follows it.
type AppLink = (&'static str, fn(&str) -> bool);

/// The link starts the apps take, each with what may follow it.
const APP_LINKS: [AppLink; 8] = [
   ("spotify:", path_only),
   ("steam://openurl/https://", steam_page),
   ("steam://friends/status/", steam_status),
   ("com.epicgames.launcher://store/", path_only),
   ("tidal://", path_only),
   ("itunes://music.apple.com/", path_only),
   ("vrcx://", path_only),
   ("tg://resolve?domain=", path_only),
];

/// A rest made only of what an app link's path or query holds.
fn path_only(rest: &str) -> bool {
   !rest.is_empty()
      && rest.chars().all(|ch| {
         ch.is_ascii_alphanumeric() || matches!(ch, '/' | ':' | '-' | '_' | '.' | '%' | '?' | '=' | '&' | '~' | '+')
      })
}

/// A Steam page on the hosts `OpenInApp` hands Steam.
fn steam_page(rest: &str) -> bool {
   let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
   matches!(
      host.to_ascii_lowercase().as_str(),
      "steamcommunity.com" | "store.steampowered.com" | "help.steampowered.com"
   ) && path_only(rest)
}

/// A Steam friends status, one of the four `SteamStatusSync` sets.
fn steam_status(rest: &str) -> bool {
   matches!(rest, "online" | "away" | "invisible" | "offline")
}

/// Whether `url` is one of the app links `apps.open-app-url` opens.
#[must_use]
pub fn app_link(url: &str) -> bool {
   url.len() <= 2048
      && APP_LINKS.iter().any(|(start, rest)| {
         url.get(..start.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(start))
            && url.get(start.len()..).is_some_and(rest)
      })
}

impl apps::Host for Guest {
   fn open_app_url(&mut self, url: String) -> Result<(), ui::UiError> {
      if !app_link(&url) {
         return Err(ui::UiError::Refused);
      }
      crate::platform()
         .ok_or(ui::UiError::NotOnThisPlatform)?
         .open_url(&url)
         .map_err(refusal)
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn knows_bitmaps_and_avif() {
      let bitmap = |header: u32, pixels: u32| {
         let mut bytes = b"BM".to_vec();
         bytes.extend([0; 8]);
         bytes.extend(pixels.to_le_bytes());
         bytes.extend(header.to_le_bytes());
         bytes.resize(70, 0);
         bytes
      };
      assert!(is_picture(&bitmap(40, 54)));
      assert!(is_picture(&bitmap(124, 60)));
      assert!(!is_picture(&bitmap(41, 54)));
      assert!(!is_picture(&bitmap(40, 70)));
      assert!(!is_picture(b"BM"));
      assert!(is_picture(b"\0\0\0\x10ftypavif\0\0\0\0"));
      assert!(is_picture(b"\0\0\0\x18ftypmif1\0\0\0\0mif1avif"));
      assert!(!is_picture(b"\0\0\0\x14ftypmif1\0\0\0\0mif1avif"));
      assert!(!is_picture(b"\0\0\0\x14ftypisom\0\0\0\0mp42"));
      assert!(!is_picture(b"\0\0\0\x10ftyp"));
   }

   #[test]
   fn queued_dialogs_only_hold_the_slot_while_running() {
      let queued = Asking::job((), || {
         assert!(Asking::start().is_none());
         Ok(())
      });
      let first = Asking::start().unwrap();
      let busy = Asking::job((), || Ok(()));
      assert!(busy().is_err());
      drop(first);
      queued().unwrap();
      assert!(Asking::start().is_some());
   }

   #[test]
   fn mobile_filenames_cannot_change_the_prompt() {
      for name in ["file\u{2028}Save", "file\u{202e}gnp.exe", "\u{2067}file"] {
         assert!(matches!(mobile_name(name), Err(Error::InvalidName)));
      }
      assert_eq!(mobile_name("a\nb/c.📎").unwrap(), "a_b_c.📎");
   }

   #[test]
   fn names_lose_paths_and_bad_characters() {
      assert_eq!(sanitize("../../evil.exe"), "evil.exe");
      assert_eq!(sanitize(r"C:\Windows\a:b?.png"), "a_b_.png");
      assert_eq!(sanitize("  trailing. . "), "trailing");
      assert_eq!(sanitize(""), "download");
      assert_eq!(sanitize(".."), "download");
      assert_eq!(sanitize("con.txt"), "_con.txt");
      assert_eq!(sanitize("COM1"), "_COM1");
      assert_eq!(sanitize("com10.txt"), "com10.txt");
      assert_eq!(sanitize("nul.tar.gz"), "_nul.tar.gz");
      assert_eq!(sanitize("a\u{0}b\nc.txt"), "a_b_c.txt");
      let long = format!("{}.png", "x".repeat(400));
      let cut = sanitize(&long);
      assert_eq!(cut.chars().count(), MAX_NAME);
      assert!(std::path::Path::new(&cut).extension().is_some_and(|ext| ext == "png"));
   }

   #[test]
   fn saves_never_overwrite() {
      let dir = std::env::temp_dir().join(format!("sunbird-save-test-{}", std::process::id()));
      let _ = std::fs::remove_dir_all(&dir);
      let first = save_into(&dir, "pic.png", b"one").unwrap();
      let second = save_into(&dir, "pic.png", b"two").unwrap();
      let third = save_into(&dir, "sub/pic.png", b"three").unwrap();
      assert_eq!(first.file_name().unwrap(), "pic.png");
      assert_eq!(second.file_name().unwrap(), "pic (1).png");
      assert_eq!(third.file_name().unwrap(), "pic (2).png");
      assert_eq!(std::fs::read(&first).unwrap(), b"one");
      assert_eq!(std::fs::read(&second).unwrap(), b"two");
      let dotfile = save_into(&dir, ".hidden", b"x").unwrap();
      let again = save_into(&dir, ".hidden", b"y").unwrap();
      assert_eq!(dotfile.file_name().unwrap(), ".hidden");
      assert_eq!(again.file_name().unwrap(), ".hidden (1)");
      let _ = std::fs::remove_dir_all(&dir);
   }

   #[test]
   fn only_app_links_open() {
      assert!(app_link("spotify://track/4uLU6hMCjMI75M1A2tKUQC"));
      assert!(app_link("spotify:user:someone"));
      assert!(app_link("steam://openurl/https://store.steampowered.com/app/620/"));
      assert!(app_link("com.epicgames.launcher://store/p/fortnite"));
      assert!(app_link("tidal://track/12345"));
      assert!(app_link("itunes://music.apple.com/us/album/name/123"));
      assert!(app_link("tg://resolve?domain=durov"));
      for status in ["online", "away", "invisible", "offline"] {
         assert!(app_link(&format!("steam://friends/status/{status}")));
      }
      for rest in ["", "busy", "Online", "online/", "online?a=1", "undefined"] {
         assert!(!app_link(&format!("steam://friends/status/{rest}")));
      }
      assert!(!app_link("steam://friends/add/1"));
      assert!(!app_link("steam://run/730"));
      assert!(!app_link("steam://openurl/https://evil.example/"));
      assert!(!app_link("file:///C:/Windows/System32/calc.exe"));
      assert!(!app_link("ms-settings:"));
      assert!(!app_link("spotify:"));
      assert!(!app_link("spotify:track x"));
      assert!(!app_link("https://open.spotify.com/track/1"));
   }

   #[test]
   fn downloads_is_absolute() {
      if let Some(dir) = downloads() {
         assert!(dir.is_absolute());
      }
   }


   #[test]
   fn suggestions_are_portable_leaf_names() {
      for bad in ["", ".", "..", " ... ", &"x".repeat(256)] {
         assert!(matches!(filename(bad), Err(Error::InvalidName)));
      }
      for (suggestion, clean) in [
         (r"../a\b:c?.png ", "_a_b_c_.png"),
         ("nul .txt", "_nul .txt"),
         ("CoM1.log", "_CoM1.log"),
         ("lpt²", "_lpt²"),
         ("COM12.webm", "COM12.webm"),
         ("chat\0data", "chat_data"),
         ("東京.html", "東京.html"),
      ] {
         assert_eq!(filename(suggestion).unwrap(), clean);
      }
   }

   #[test]
   fn exports_keep_siblings_together_and_never_replace_files() {
      let home = std::env::temp_dir().join(format!("sunbird-exports-{}", std::process::id()));
      fs::create_dir(&home).unwrap();
      let folder = Folder::new(&home, "../plugin").unwrap();
      assert_eq!(folder.0.parent().unwrap(), home.join("exports"));
      let page = folder.create("index.html").unwrap();
      let media = folder.create("a/b.png").unwrap();
      (&*media.file).write_all(b"abc").unwrap();
      (&*page.file).write_all(media.name.as_bytes()).unwrap();
      (&*media.file).write_all(b"def").unwrap();
      drop((page, media));
      assert!(matches!(
         folder.create("a:b.png"),
         Err(Error::AlreadyExists)
      ));
      assert_eq!(fs::read(folder.0.join("a_b.png")).unwrap(), b"abcdef");
      assert_eq!(fs::read(folder.0.join("index.html")).unwrap(), b"a_b.png");
      let next = Folder::new(&home, "../plugin").unwrap();
      next.create("index.html").unwrap();
      #[cfg(unix)]
      {
         std::os::unix::fs::symlink(&home, next.0.join("link")).unwrap();
         assert!(next.create("link").is_err());
         fs::rename(&next.0, home.join("moved")).unwrap();
         std::os::unix::fs::symlink(&home, &next.0).unwrap();
         assert!(next.create("escape").is_err());
         assert!(next.checked().is_err());
      }
      fs::remove_dir_all(home).unwrap();
   }
}
