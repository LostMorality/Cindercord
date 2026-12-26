//! The Start Menu and Desktop shortcuts, through the shell's `IShellLinkW`.
//! A hidden PowerShell child is one of the dropper patterns Defender flags.
//!
//! Discord's own shortcuts are pointed at the launcher too. Pinning Discord's
//! window copies its Start Menu shortcut, so once Discord crashed or quit,
//! that pin and the Start Menu entry would start it without Sunbird, at the
//! access gate.

use std::{
   ffi::{
      OsStr,
      OsString,
      c_void,
   },
   fs,
   os::windows::ffi::{
      OsStrExt as _,
      OsStringExt as _,
   },
   path::{
      Path,
      PathBuf,
   },
   ptr,
   slice,
};

#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);

impl Guid {
   #[expect(
      clippy::cast_possible_truncation,
      reason = "splits the u128 into its fields"
   )]
   const fn new(value: u128) -> Self {
      Self(
         (value >> 96) as u32,
         (value >> 80) as u16,
         (value >> 64) as u16,
         (value as u64).to_be_bytes(),
      )
   }
}

const FOLDER_PROGRAMS: Guid = Guid::new(0xA77F_5D77_2E2B_44C3_A6A2_ABA6_0105_4A51);
const FOLDER_DESKTOP: Guid = Guid::new(0xB4BF_CC3A_DB2C_424C_B029_7FE9_9A87_C641);
const FOLDER_USER_PINNED: Guid = Guid::new(0x9E39_95AB_1F9C_4F13_B827_48B2_4B6C_7174);
const SHELL_LINK: Guid = Guid::new(0x0002_1401_0000_0000_C000_0000_0000_0046);
const ISHELL_LINK_W: Guid = Guid::new(0x0002_14F9_0000_0000_C000_0000_0000_0046);
const IPERSIST_FILE: Guid = Guid::new(0x0000_010B_0000_0000_C000_0000_0000_0046);

const MAIN: &str = "Cindercord.lnk";
const SAFE_MODE: &str = "Cindercord (Safe Mode).lnk";
const UNINSTALL: &str = "Uninstall Cindercord.lnk";

const APARTMENT_THREADED: u32 = 2;
const INPROC_SERVER: u32 = 1;
/// `MAX_PATH`, which `GetPath` and `GetIconLocation` truncate to.
const MAX_PATH: u16 = 260;

type SetText = unsafe extern "system" fn(*mut c_void, *const u16) -> i32;

/// `IShellLinkW`'s vtable, with the slots it does not call left as padding.
#[repr(C)]
struct ShellLink {
   query_interface: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32,
   _add_ref:        usize,
   release:         unsafe extern "system" fn(*mut c_void) -> u32,
   get_path:
      unsafe extern "system" fn(*mut c_void, *mut u16, i32, *mut c_void, u32) -> i32,
   _ids:            [usize; 3],
   set_description: SetText,
   _working_dir:    [usize; 3],
   set_arguments:   SetText,
   _hotkey_show:    [usize; 4],
   get_icon:        unsafe extern "system" fn(*mut c_void, *mut u16, i32, *mut i32) -> i32,
   set_icon:        unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32,
   _relative:       [usize; 2],
   set_path:        SetText,
}

/// `IPersistFile`'s vtable up to `Save`.
#[repr(C)]
struct PersistFile {
   _unknown: [usize; 5],
   load:     unsafe extern "system" fn(*mut c_void, *const u16, u32) -> i32,
   save:     unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32,
}

#[link(name = "ole32")]
unsafe extern "system" {
   fn CoInitializeEx(reserved: *mut c_void, model: u32) -> i32;
   fn CoCreateInstance(
      class: *const Guid,
      outer: *mut c_void,
      context: u32,
      interface: *const Guid,
      out: *mut *mut c_void,
   ) -> i32;
   fn CoTaskMemFree(ptr: *mut c_void);
}

#[link(name = "shell32")]
unsafe extern "system" {
   fn SHGetKnownFolderPath(
      folder: *const Guid,
      flags: u32,
      token: *mut c_void,
      path: *mut *mut u16,
   ) -> i32;
}

/// A COM object, released on drop. Every interface's vtable starts with
/// `IUnknown`, so `release` is always the third slot.
struct Com(*mut c_void);

impl Com {
   fn vtable<T>(&self) -> &T {
      // SAFETY: a COM object starts with a pointer to its vtable.
      unsafe { &**self.0.cast::<*const T>() }
   }
}

impl Drop for Com {
   fn drop(&mut self) {
      // SAFETY: the object is live and this guard holds its reference.
      unsafe { (self.vtable::<ShellLink>().release)(self.0) };
   }
}

fn check(result: i32, call: &str) -> misstep::Result<()> {
   if result < 0 {
      misstep::bail!("{call} failed ({result:#x})");
   }
   Ok(())
}

fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
   text.as_ref().encode_wide().chain([0]).collect()
}

/// A known folder's path, which follows a OneDrive-redirected desktop.
fn known_folder(id: &Guid) -> misstep::Result<PathBuf> {
   let mut raw = ptr::null_mut::<u16>();
   // SAFETY: `raw` receives a CoTaskMem string, freed below.
   check(
      unsafe { SHGetKnownFolderPath(id, 0, ptr::null_mut(), &raw mut raw) },
      "SHGetKnownFolderPath",
   )?;
   // SAFETY: the call succeeded, so `raw` is a NUL-terminated string.
   let path = unsafe {
      let mut len = 0;
      while *raw.add(len) != 0 {
         len += 1;
      }
      OsString::from_wide(slice::from_raw_parts(raw, len))
   };
   // SAFETY: allocated by `SHGetKnownFolderPath`.
   unsafe { CoTaskMemFree(raw.cast()) };
   Ok(path.into())
}

/// A new `IShellLinkW` and its `IPersistFile`.
fn new_link() -> misstep::Result<(Com, Com)> {
   let mut raw = ptr::null_mut();
   // SAFETY: COM is initialized on this thread.
   check(
      unsafe {
         CoCreateInstance(
            &SHELL_LINK,
            ptr::null_mut(),
            INPROC_SERVER,
            &ISHELL_LINK_W,
            &raw mut raw,
         )
      },
      "CoCreateInstance",
   )?;
   let link = Com(raw);
   let mut raw = ptr::null_mut();
   // SAFETY: a live `IShellLinkW`.
   check(
      unsafe {
         (link.vtable::<ShellLink>().query_interface)(link.0, &IPERSIST_FILE, &raw mut raw)
      },
      "QueryInterface",
   )?;
   Ok((link, Com(raw)))
}

fn create(
   shortcut: &Path,
   target: &Path,
   args: &str,
   description: &str,
) -> misstep::Result<()> {
   let (link, file) = new_link()?;
   let shell = link.vtable::<ShellLink>();
   let (target, args, description) = (wide(target), wide(args), wide(description));
   // SAFETY: a live `IShellLinkW` and NUL-terminated strings.
   unsafe {
      check((shell.set_path)(link.0, target.as_ptr()), "SetPath")?;
      check((shell.set_arguments)(link.0, args.as_ptr()), "SetArguments")?;
      check(
         (shell.set_description)(link.0, description.as_ptr()),
         "SetDescription",
      )?;
   }
   let shortcut = wide(shortcut);
   // SAFETY: a live `IPersistFile` and a NUL-terminated path.
   check(
      unsafe { (file.vtable::<PersistFile>().save)(file.0, shortcut.as_ptr(), 1) },
      "Save",
   )
}

/// Adds the missing ones of Cindercord's shortcuts: Start Menu and Desktop,
/// and Start Menu ones to uninstall it and for safe mode, which only opens
/// the access gate, for when a plugin or a Discord build the runtime doesn't
/// know yet breaks it.
pub fn add(app: &Path, launcher: &Path) -> misstep::Result<()> {
   let programs = known_folder(&FOLDER_PROGRAMS)?;
   let desktop = known_folder(&FOLDER_DESKTOP)?;
   let links = [
      (programs.join(MAIN), "", "Discord with Cindercord"),
      (desktop.join(MAIN), "", "Discord with Cindercord"),
      (
         programs.join(SAFE_MODE),
         "--no-runtime",
         "Discord with Cindercord's plugins turned off",
      ),
      (programs.join(UNINSTALL), "--uninstall", "Removes Cindercord from this PC"),
   ];
   let icon = crate::discord::client(app).unwrap_or_else(|| app.join("Discord.exe"));
   init_com()?;
   for (lnk, args, description) in &links {
      if !lnk.exists() {
         create(lnk, launcher, args, description)?;
      } else if let Ok(link) = Shortcut::load(lnk)
         && same_path(&link.target, launcher)
         && (same_path(&link.icon, &icon) || !link.icon.as_os_str().is_empty() && !link.icon.exists())
      {
         link.set_icon(launcher)?;
         link.save()?;
      }
   }
   Ok(())
}

/// Removes Cindercord's shortcuts and hands every other one that starts
/// `launcher` to `discord`. Without a Discord left for them, those go too.
pub fn remove(launcher: &Path, discord: Option<&Path>) -> misstep::Result<()> {
   let deleted = delete(&[MAIN, SAFE_MODE, UNINSTALL]);
   hand_over(launcher, discord)?;
   deleted
}

/// Removes Sunbird's shortcuts and points every other one that starts its
/// `old` launcher, such as a taskbar pin, at `launcher`.
pub fn take_over(old: &Path, launcher: &Path) -> misstep::Result<()> {
   let deleted = delete(&["Sunbird.lnk", "Sunbird (access gate only).lnk"]);
   hand_over(old, Some(launcher))?;
   deleted
}

/// Adds a Start Menu and a Desktop shortcut that start Discord itself.
pub fn add_discord(exe: &Path) -> misstep::Result<()> {
   init_com()?;
   for folder in [&FOLDER_PROGRAMS, &FOLDER_DESKTOP] {
      let lnk = known_folder(folder)?.join("Discord.lnk");
      if !lnk.exists() {
         create(&lnk, exe, "", "Discord")?;
      }
   }
   Ok(())
}

/// Deletes the shortcuts called `names` from the Start Menu and the Desktop.
/// Every one is tried before the first failure is told.
fn delete(names: &[&str]) -> misstep::Result<()> {
   let mut result = Ok(());
   for folder in [&FOLDER_PROGRAMS, &FOLDER_DESKTOP] {
      let folder = known_folder(folder)?;
      for name in names {
         if let Err(err) = fs::remove_file(folder.join(name))
            && err.kind() != std::io::ErrorKind::NotFound
         {
            result = result.and(Err(err.into()));
         }
      }
   }
   result
}

/// Points every shortcut that starts `from` at `to`, or deletes it without
/// one. `from` is about to go, so an icon taken from it moves too.
fn hand_over(from: &Path, to: Option<&Path>) -> misstep::Result<()> {
   init_com()?;
   for lnk in links()? {
      // One that can't be read or saved leaves the rest to be moved.
      let Some(shortcut) = Shortcut::load(&lnk)
         .ok()
         .filter(|shortcut| same_path(&shortcut.target, from))
      else {
         continue;
      };
      let Some(to) = to else {
         let _ = fs::remove_file(&lnk);
         continue;
      };
      let icon = shortcut.icon.as_os_str().is_empty()
         || same_path(&shortcut.icon, from)
         || is_chosen_icon(&shortcut.icon);
      let _ = shortcut
         .set_target(to)
         .and_then(|()| if icon { shortcut.set_icon(to) } else { Ok(()) })
         .and_then(|()| shortcut.save());
   }
   Ok(())
}

/// Points Discord's own shortcuts at `launcher`. Runs on every start, since
/// Discord's setup and a new pin write them again.
pub fn route(app: &Path, launcher: &Path) -> misstep::Result<()> {
   init_com()?;
   // Every shortcut in these folders is read, so one that fails to load
   // leaves the rest to be routed.
   for lnk in discord_links()? {
      let _ = retarget(&lnk, |path| crate::discord::is_client(app, path), launcher);
   }
   // A Discord update that renames its executable deletes the old one, which
   // these shortcuts took their icon from.
   if let Some(client) = crate::discord::client(app) {
      for lnk in links()? {
         let icon = if is_own(&lnk) { launcher } else { &client };
         let _ = repair_icon(&lnk, launcher, icon);
      }
   }
   Ok(())
}

fn init_com() -> misstep::Result<()> {
   // SAFETY: the launcher's only thread, which never initializes COM another
   // way. It stays initialized until the process exits, and a second call
   // only counts up.
   check(
      unsafe { CoInitializeEx(ptr::null_mut(), APARTMENT_THREADED) },
      "CoInitializeEx",
   )
}

/// Every shortcut in the Start Menu, on the Desktop and pinned to the taskbar.
fn links() -> misstep::Result<Vec<PathBuf>> {
   let folders = [
      known_folder(&FOLDER_PROGRAMS)?,
      known_folder(&FOLDER_DESKTOP)?,
      known_folder(&FOLDER_USER_PINNED)?.join("TaskBar"),
   ];
   Ok(folders
      .iter()
      .filter_map(|folder| fs::read_dir(folder).ok())
      .flatten()
      .filter_map(Result::ok)
      .map(|entry| entry.path())
      .filter(|path| path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("lnk")))
      .collect())
}

/// Whether `shortcut` is one [`add`] made, or a pin of it.
fn is_own(shortcut: &Path) -> bool {
   shortcut
      .file_name()
      .and_then(OsStr::to_str)
      .is_some_and(|name| name.starts_with("Cindercord"))
}

/// Whether `icon` is the image the App Icon setting drew, `icon-<crc>.ico`
/// (`crates/runtime-desktop/src/app_icon.rs`). It can go with the settings.
fn is_chosen_icon(icon: &Path) -> bool {
   icon
      .file_name()
      .and_then(OsStr::to_str)
      .and_then(|name| name.strip_prefix("icon-")?.strip_suffix(".ico"))
      .is_some_and(|crc| crc.len() == 8 && crc.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Shortcuts that may start Discord. Cindercord's own are left out.
fn discord_links() -> misstep::Result<Vec<PathBuf>> {
   Ok(links()?
      .into_iter()
      .filter(|path| {
         !path
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|name| name.starts_with("Cindercord") || name.starts_with("Sunbird"))
      })
      .collect())
}

fn same_path(left: &Path, right: &Path) -> bool {
   left.as_os_str().eq_ignore_ascii_case(right.as_os_str())
}

/// A saved shortcut, loaded with its target and icon file.
struct Shortcut {
   link:   Com,
   file:   Com,
   target: PathBuf,
   icon:   PathBuf,
}

impl Shortcut {
   fn load(path: &Path) -> misstep::Result<Self> {
      let (link, file) = new_link()?;
      let shell = link.vtable::<ShellLink>();
      let path = wide(path);
      // SAFETY: a live `IPersistFile` and a NUL-terminated path; 0 is
      // STGM_READ.
      check(
         unsafe { (file.vtable::<PersistFile>().load)(file.0, path.as_ptr(), 0) },
         "Load",
      )?;
      let mut target = [0u16; MAX_PATH as usize];
      // SAFETY: a live `IShellLinkW` and a buffer of the length passed.
      check(
         unsafe {
            (shell.get_path)(
               link.0,
               target.as_mut_ptr(),
               i32::from(MAX_PATH),
               ptr::null_mut(),
               0,
            )
         },
         "GetPath",
      )?;
      let mut icon = [0u16; MAX_PATH as usize];
      let mut index = 0;
      // SAFETY: a live `IShellLinkW`, a buffer of the length passed and an
      // index slot.
      check(
         unsafe {
            (shell.get_icon)(
               link.0,
               icon.as_mut_ptr(),
               i32::from(MAX_PATH),
               &raw mut index,
            )
         },
         "GetIconLocation",
      )?;
      Ok(Self {
         target: OsString::from_wide(until_nul(&target)).into(),
         icon: OsString::from_wide(until_nul(&icon)).into(),
         link,
         file,
      })
   }

   fn set_target(&self, target: &Path) -> misstep::Result<()> {
      let target = wide(target);
      // SAFETY: a live `IShellLinkW` and a NUL-terminated string.
      check(
         unsafe { (self.link.vtable::<ShellLink>().set_path)(self.link.0, target.as_ptr()) },
         "SetPath",
      )
   }

   fn set_icon(&self, icon: &Path) -> misstep::Result<()> {
      let icon = wide(icon);
      // SAFETY: a live `IShellLinkW` and a NUL-terminated string.
      check(
         unsafe { (self.link.vtable::<ShellLink>().set_icon)(self.link.0, icon.as_ptr(), 0) },
         "SetIconLocation",
      )
   }

   fn save(&self) -> misstep::Result<()> {
      // SAFETY: a live `IPersistFile`; null saves to the file it loaded.
      check(
         unsafe { (self.file.vtable::<PersistFile>().save)(self.file.0, ptr::null(), 1) },
         "Save",
      )
   }
}

/// Points `shortcut` at `target` when `matches` its target, keeping the icon
/// it showed.
fn retarget(
   shortcut: &Path,
   matches: impl Fn(&Path) -> bool,
   target: &Path,
) -> misstep::Result<()> {
   let shortcut = Shortcut::load(shortcut)?;
   if !matches(&shortcut.target) {
      return Ok(());
   }
   shortcut.set_target(target)?;
   // Without an icon of its own a shortcut shows its target's.
   if shortcut.icon.as_os_str().is_empty() {
      shortcut.set_icon(&shortcut.target)?;
   }
   shortcut.save()
}

/// Points the icon of `shortcut` at `icon` when it starts `launcher` and its
/// icon file is gone.
fn repair_icon(shortcut: &Path, launcher: &Path, icon: &Path) -> misstep::Result<()> {
   let shortcut = Shortcut::load(shortcut)?;
   if !same_path(&shortcut.target, launcher)
      || shortcut.icon.as_os_str().is_empty()
      || shortcut.icon.exists()
   {
      return Ok(());
   }
   shortcut.set_icon(icon)?;
   shortcut.save()
}

fn until_nul(units: &[u16]) -> &[u16] {
   &units[..units.iter().position(|&unit| unit == 0).unwrap_or(units.len())]
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn knows_its_own_shortcuts_and_chosen_icons() {
      for name in [MAIN, SAFE_MODE] {
         assert!(is_own(&Path::new(r"C:\Desktop").join(name)));
      }
      for name in ["Discord.lnk", "Sunbird.lnk", "Discord PTB.lnk"] {
         assert!(!is_own(&Path::new(r"C:\Desktop").join(name)));
      }
      assert!(is_chosen_icon(Path::new(r"C:\home\icon-00c0ffee.ico")));
      for name in ["Discord.exe", "Cindercord.exe", "icon-mine.ico", "icon-00c0ffee.png"] {
         assert!(!is_chosen_icon(&Path::new(r"C:\home").join(name)));
      }
   }
}
