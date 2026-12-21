//! The other Discord Phoenix mods Cindercord can take over from: Sunbird,
//! which it is built on and shares its plugins and settings files with, and
//! Equicord 2, which patches Discord's own folder.
//!
//! Equicord 2 adds `version.dll` beside Discord and changes `Discord.exe` in
//! two places, keeping what was there in `equicord-loadcfg.bak` and
//! `equicord-branding.bak`. Both records name the build they belong to, so a
//! Discord that has updated since is left as it is.

use std::{
   fs::{
      self,
      File,
   },
   io::{
      self,
      Read as _,
      Seek as _,
      SeekFrom,
      Write as _,
   },
   path::{
      Path,
      PathBuf,
   },
};

pub const SUNBIRD: &str = "Sunbird";
pub const SUNBIRD_LAUNCHER: &str = "sunbird.exe";

const HOOK: &str = "version.dll";
const FLAGS_RECORD: &str = "equicord-loadcfg.bak";
const BRANDING_RECORD: &str = "equicord-branding.bak";
/// `LOAD_LIBRARY_SEARCH_APPLICATION_DIR`, which Equicord 2 adds to Discord's
/// `DependentLoadFlags` so Windows loads its `version.dll`.
const SEARCH_APP_FOLDER: u16 = 0x200;

/// What is worth keeping from Sunbird's home. Caches, tokens and the crash
/// count stay behind.
const KEPT: [&str; 6] = [
   "plugins",
   "plugins.json",
   "themes",
   "themes.json",
   "storage",
   "launcher.conf",
];

/// The other mods on this PC.
#[derive(Default)]
pub struct Others {
   /// Sunbird's own folder.
   pub sunbird:  Option<PathBuf>,
   /// The Discord folders Equicord 2 patched.
   pub equicord: Vec<PathBuf>,
}

impl Others {
   pub fn find(local: &Path) -> Self {
      let sunbird = local.join(SUNBIRD);
      Self {
         sunbird:  sunbird.join(SUNBIRD_LAUNCHER).is_file().then_some(sunbird),
         equicord: crate::discord::installs(local)
            .into_iter()
            .filter(|app| has_equicord(app))
            .collect(),
      }
   }

   pub const fn is_empty(&self) -> bool {
      self.sunbird.is_none() && self.equicord.is_empty()
   }

   /// What they are called, for asking about them.
   pub const fn names(&self) -> &'static str {
      match (self.sunbird.is_some(), !self.equicord.is_empty()) {
         (true, true) => "Sunbird and Equicord 2",
         (true, false) => SUNBIRD,
         _ => "Equicord 2",
      }
   }
}

/// Whether Equicord 2 is what loads into the Discord in `app`. Another mod's
/// `version.dll` is not ours to touch.
fn has_equicord(app: &Path) -> bool {
   const NAME: &[u8] = b"equicord";
   let Ok(hook) = fs::read(app.join(HOOK)) else {
      return false;
   };
   app.join(FLAGS_RECORD).is_file()
      || hook
         .windows(NAME.len())
         .any(|window| window.eq_ignore_ascii_case(NAME))
}

/// Takes Equicord 2 out of `app`, whose Discord `exe` must be closed, and
/// puts back the bytes it changed.
pub fn remove_equicord(app: &Path, exe: &Path) -> io::Result<()> {
   if let Ok(record) = fs::read(app.join(BRANDING_RECORD)) {
      restore_branding(exe, &record)?;
   }
   for name in [HOOK, "version.dll.new"] {
      remove(&app.join(name))?;
   }
   if let Ok(record) = fs::read_to_string(app.join(FLAGS_RECORD)) {
      restore_flags(exe, &record)?;
   }
   for name in [BRANDING_RECORD, FLAGS_RECORD] {
      remove(&app.join(name))?;
   }
   Ok(())
}

fn remove(path: &Path) -> io::Result<()> {
   match fs::remove_file(path) {
      Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err),
      _ => Ok(()),
   }
}

/// The build time in `exe`'s header, which tells builds apart. `None` when it
/// is not a Windows program.
fn stamp(exe: &mut File) -> io::Result<Option<u32>> {
   let Some(header) = read_at::<4>(exe, 0x3C)? else {
      return Ok(None);
   };
   let header = u64::from(u32::from_le_bytes(header));
   let Some(bytes) = read_at::<12>(exe, header)? else {
      return Ok(None);
   };
   let [b'P', b'E', 0, 0, _, _, _, _, stamp @ ..] = bytes else {
      return Ok(None);
   };
   Ok(Some(u32::from_le_bytes(stamp)))
}

/// `N` bytes of `file` at `at`, or `None` past its end.
fn read_at<const N: usize>(file: &mut File, at: u64) -> io::Result<Option<[u8; N]>> {
   let mut bytes = [0; N];
   file.seek(SeekFrom::Start(at))?;
   match file.read_exact(&mut bytes) {
      Ok(()) => Ok(Some(bytes)),
      Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => Ok(None),
      Err(err) => Err(err),
   }
}

fn open(exe: &Path) -> io::Result<File> {
   File::options().read(true).write(true).open(exe)
}

/// Puts back the import flags in `record`: the file offset, the flags that
/// were there and, in newer records, the build they belong to.
fn restore_flags(exe: &Path, record: &str) -> io::Result<()> {
   let mut fields = record.split_ascii_whitespace();
   let (Some(at), Some(flags)) = (
      fields.next().and_then(|field| field.parse::<u64>().ok()),
      fields.next().and_then(|field| field.parse::<u16>().ok()),
   ) else {
      return Ok(());
   };
   let build = fields.next().and_then(|field| field.parse::<u32>().ok());
   if flags & SEARCH_APP_FOLDER != 0 {
      return Ok(());
   }
   let mut exe = open(exe)?;
   let current = stamp(&mut exe)?;
   if current.is_none() || build.is_some() && build != current {
      return Ok(());
   }
   if read_at::<2>(&mut exe, at)?.map(u16::from_le_bytes) == Some(flags | SEARCH_APP_FOLDER) {
      exe.seek(SeekFrom::Start(at))?;
      exe.write_all(&flags.to_le_bytes())?;
   }
   Ok(())
}

/// Puts back the icon and name resources in `record`: `EQB1`, the build,
/// their file offset and size, the bytes that were there and the ones
/// Equicord 2 wrote. Bytes matching neither belong to someone else, and
/// nothing is written then.
fn restore_branding(exe: &Path, record: &[u8]) -> io::Result<()> {
   let Some((
      [
         b'E', b'Q', b'B', b'1',
         b0, b1, b2, b3,
         a0, a1, a2, a3, a4, a5, a6, a7,
         s0, s1, s2, s3,
      ],
      bytes,
   )) = record.split_first_chunk::<20>()
   else {
      return Ok(());
   };
   let build = u32::from_le_bytes([*b0, *b1, *b2, *b3]);
   let at = u64::from_le_bytes([*a0, *a1, *a2, *a3, *a4, *a5, *a6, *a7]);
   let size = u32::from_le_bytes([*s0, *s1, *s2, *s3]) as usize;
   if size == 0 || size.checked_mul(2) != Some(bytes.len()) {
      return Ok(());
   }
   let (original, branded) = bytes.split_at(size);
   let mut exe = open(exe)?;
   if stamp(&mut exe)? != Some(build) || exe.metadata()?.len() < at.saturating_add(size as u64) {
      return Ok(());
   }
   let mut current = vec![0; size];
   exe.seek(SeekFrom::Start(at))?;
   exe.read_exact(&mut current)?;
   if current
      .iter()
      .zip(original.iter().zip(branded))
      .all(|(byte, (original, branded))| byte == original || byte == branded)
   {
      exe.seek(SeekFrom::Start(at))?;
      exe.write_all(original)?;
   }
   Ok(())
}

/// Copies the plugins, themes and settings in Sunbird's home `from` to
/// Cindercord's home `to`. What Cindercord already has stays, and so does
/// Sunbird's copy.
pub fn carry(from: &Path, to: &Path) -> io::Result<()> {
   for name in KEPT {
      let (from, to) = (from.join(name), to.join(name));
      if name == "launcher.conf" {
         // Sunbird's channels aren't Cindercord's.
         if let Ok(conf) = fs::read_to_string(&from)
            && !to.exists()
         {
            let conf: String = conf
               .lines()
               .filter(|line| !line.trim_start().starts_with("channel"))
               .flat_map(|line| [line, "\n"])
               .collect();
            fs::create_dir_all(to.parent().unwrap_or(&to))?;
            fs::write(&to, conf)?;
         }
      } else if from.exists() {
         copy_missing(&from, &to)?;
      }
   }
   Ok(())
}

/// Copies `from` to `to`, a file or a folder and what is in it, leaving every
/// file already there. Links are not followed out of the folder.
fn copy_missing(from: &Path, to: &Path) -> io::Result<()> {
   let kind = fs::symlink_metadata(from)?.file_type();
   if kind.is_dir() {
      fs::create_dir_all(to)?;
      for entry in fs::read_dir(from)? {
         let entry = entry?;
         copy_missing(&entry.path(), &to.join(entry.file_name()))?;
      }
   } else if kind.is_file() && !to.exists() {
      if let Some(parent) = to.parent() {
         fs::create_dir_all(parent)?;
      }
      fs::copy(from, to)?;
   }
   Ok(())
}

#[cfg(test)]
mod tests {
   use std::{
      fs,
      path::{
         Path,
         PathBuf,
      },
   };

   const STAMP: u32 = 0x6543_2100;
   const FLAGS_AT: usize = 0x100;
   const ICON_AT: usize = 0x120;

   fn folder(name: &str) -> PathBuf {
      let dir = std::env::temp_dir().join(format!("cc-others-{name}-{}", std::process::id()));
      let _ = fs::remove_dir_all(&dir);
      fs::create_dir_all(&dir).unwrap();
      dir
   }

   /// A program with the import flags and the icon Discord ships.
   fn program() -> Vec<u8> {
      let mut bytes = vec![0; 0x140];
      bytes[..2].copy_from_slice(b"MZ");
      bytes[0x3C] = 0x80;
      bytes[0x80..0x84].copy_from_slice(b"PE\0\0");
      bytes[0x88..0x8C].copy_from_slice(&STAMP.to_le_bytes());
      bytes[FLAGS_AT..FLAGS_AT + 2].copy_from_slice(&0x800_u16.to_le_bytes());
      bytes[ICON_AT..ICON_AT + 4].copy_from_slice(b"icon");
      bytes
   }

   fn branding(stamp: u32) -> Vec<u8> {
      let mut record = b"EQB1".to_vec();
      record.extend(stamp.to_le_bytes());
      record.extend((ICON_AT as u64).to_le_bytes());
      record.extend(4_u32.to_le_bytes());
      record.extend(b"iconEQUI");
      record
   }

   /// A Discord patched the way Equicord 2 does it, by a build stamped
   /// `stamp`.
   fn patched(local: &Path, stamp: u32) -> (PathBuf, Vec<u8>) {
      let app = local.join(r"DiscordPhoenix\app");
      fs::create_dir_all(&app).unwrap();
      fs::write(app.join("discord_media.exe"), b"").unwrap();
      let mut exe = program();
      exe[FLAGS_AT..FLAGS_AT + 2].copy_from_slice(&0xA00_u16.to_le_bytes());
      exe[ICON_AT..ICON_AT + 4].copy_from_slice(b"EQUI");
      fs::write(app.join("Discord.exe"), &exe).unwrap();
      fs::write(app.join("version.dll"), b"MZ .. Equicord .. ").unwrap();
      fs::write(
         app.join("equicord-loadcfg.bak"),
         format!("{FLAGS_AT} {} {stamp}", 0x800),
      )
      .unwrap();
      fs::write(app.join("equicord-branding.bak"), branding(stamp)).unwrap();
      (app, exe)
   }

   #[test]
   fn puts_discord_back_as_it_was() {
      let local = folder("restore");
      let (app, _) = patched(&local, STAMP);
      assert_eq!(super::Others::find(&local).equicord, std::slice::from_ref(&app));
      super::remove_equicord(&app, &app.join("Discord.exe")).unwrap();
      assert_eq!(fs::read(app.join("Discord.exe")).unwrap(), program());
      let mut left: Vec<_> = fs::read_dir(&app)
         .unwrap()
         .map(|entry| entry.unwrap().file_name())
         .collect();
      left.sort();
      assert_eq!(left, ["Discord.exe", "discord_media.exe"]);
      assert!(super::Others::find(&local).is_empty());
      fs::remove_dir_all(&local).unwrap();
   }

   #[test]
   fn leaves_a_discord_updated_since_alone() {
      let local = folder("updated");
      let (app, exe) = patched(&local, STAMP + 1);
      super::remove_equicord(&app, &app.join("Discord.exe")).unwrap();
      assert_eq!(fs::read(app.join("Discord.exe")).unwrap(), exe);
      assert!(!app.join("version.dll").exists());
      fs::remove_dir_all(&local).unwrap();
   }

   #[test]
   fn writes_nothing_over_bytes_it_does_not_know() {
      let local = folder("foreign");
      let (app, mut exe) = patched(&local, STAMP);
      exe[ICON_AT] = b'x';
      exe[FLAGS_AT] = 1;
      let path = app.join("Discord.exe");
      fs::write(&path, &exe).unwrap();
      super::restore_branding(&path, &branding(STAMP)).unwrap();
      super::restore_flags(&path, &format!("{FLAGS_AT} {} {STAMP}", 0x800)).unwrap();
      for broken in ["", "x 1", "99999999 2048", "256 2560"] {
         super::restore_flags(&path, broken).unwrap();
      }
      for broken in [&b""[..], b"EQB1", &branding(STAMP)[..24]] {
         super::restore_branding(&path, broken).unwrap();
      }
      assert_eq!(fs::read(&path).unwrap(), exe);
      fs::remove_dir_all(&local).unwrap();
   }

   #[test]
   fn tells_the_mods_apart() {
      let local = folder("find");
      let app = local.join(r"DiscordPhoenix\app");
      fs::create_dir_all(&app).unwrap();
      fs::create_dir_all(local.join(r"Sunbird\discord")).unwrap();
      for name in ["Discord.exe", "discord_media.exe", "equicord-branding.bak"] {
         fs::write(app.join(name), b"").unwrap();
      }
      assert!(super::Others::find(&local).is_empty());
      fs::write(app.join("version.dll"), b"some other mod").unwrap();
      assert!(super::Others::find(&local).is_empty());
      fs::write(local.join(r"Sunbird\sunbird.exe"), b"").unwrap();
      assert_eq!(super::Others::find(&local).names(), "Sunbird");
      fs::write(app.join("version.dll"), b"EQUICORD").unwrap();
      assert_eq!(super::Others::find(&local).names(), "Sunbird and Equicord 2");
      fs::remove_dir_all(&local).unwrap();
   }

   #[test]
   fn carries_settings_over_without_overwriting() {
      let local = folder("carry");
      let (from, to) = (local.join("sunbird"), local.join("cindercord"));
      fs::create_dir_all(from.join(r"storage\one")).unwrap();
      fs::create_dir_all(from.join("plugins")).unwrap();
      fs::create_dir_all(to.join("plugins")).unwrap();
      fs::write(from.join(r"storage\one\data"), b"kept").unwrap();
      fs::write(from.join(r"plugins\a.wasm"), b"theirs").unwrap();
      fs::write(from.join(r"plugins\b.wasm"), b"theirs").unwrap();
      fs::write(to.join(r"plugins\a.wasm"), b"ours").unwrap();
      fs::write(from.join("debug-shell-token"), b"secret").unwrap();
      fs::write(from.join("launcher.conf"), "onboarded=true\r\nchannel=prerelease\n").unwrap();
      super::carry(&from, &to).unwrap();
      assert_eq!(fs::read(to.join(r"storage\one\data")).unwrap(), b"kept");
      assert_eq!(fs::read(to.join(r"plugins\a.wasm")).unwrap(), b"ours");
      assert_eq!(fs::read(to.join(r"plugins\b.wasm")).unwrap(), b"theirs");
      assert_eq!(fs::read_to_string(to.join("launcher.conf")).unwrap(), "onboarded=true\n");
      assert!(!to.join("debug-shell-token").exists());
      assert!(from.join(r"plugins\a.wasm").exists());
      super::carry(&local.join("missing"), &to).unwrap();
      fs::remove_dir_all(&local).unwrap();
   }
}
