//! `Cindercord.exe`, the Windows launcher, also `phoenix-inject [phoenix.dll]
//! [-- discord args]`.
//!
//! `Discord.exe` resolves its imports from System32 only (`DependentLoadFlags`
//! 0x800), so a DLL planted beside it is never loaded. This starts it
//! suspended and queues `LoadLibraryW(phoenix.dll)` as an APC on its main
//! thread, which runs once the OS loader finishes and before Discord's own
//! code. Quit Discord first: a second instance hands off to the running one
//! and exits.
//!
//! Without a DLL argument it installs itself to `%LOCALAPPDATA%\Cindercord`
//! with Start Menu and Desktop shortcuts, and fetches the newest release's
//! `phoenix.dll` there before each launch, replacing itself first when the
//! release ships a newer launcher. Every download must match the SHA-256 and
//! size `latest.json` lists. Discord's own files stay untouched, so its
//! updates never undo Cindercord.
//!
//! The first run asks one question, then does the rest by itself: it uses a
//! Discord Phoenix it supports, or downloads the build the channel's
//! `discord.json` pins into `%LOCALAPPDATA%\DiscordPhoenix\app`, the official
//! installer's folder, and takes over from Sunbird or Equicord 2 when the user
//! wants that (`others.rs`). Opened again from where it was downloaded, it
//! offers to open, repair or uninstall Cindercord. `--uninstall`, which
//! Windows' Installed apps and a Start Menu shortcut run, removes all of it.
//! `--quiet` answers every question with its first choice, shows nothing and
//! doesn't start Discord.
//!
//! `--channel <stable|prerelease>`, or `SUNBIRD_CHANNEL`, saves the update
//! channel in `launcher.conf` before the download, so an install whose
//! prerelease won't start can go back to stable without Cindercord's settings.
//!
//! `--discord <dir>`, or `SUNBIRD_DISCORD`, starts the Discord Phoenix in
//! `dir` (an install folder holding `app`, or the folder holding the
//! executable). Installing saves it in `discord.txt`, which later starts
//! follow. Without one saved, the launcher looks for Phoenix installs under
//! `%LOCALAPPDATA%` and asks which to use when it finds several.
//!
//! Built on Sunbird (github.com/sunbird-tools/sunbird) and Equicord (github.com/Equicord).
//! `--install-discord` lists the pinned build and the newest on each of
//! Discord's channels, and replaces the Discord in the official installer's
//! folder with the one picked, keeping its data, then exits without starting
//! it.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)] mod channel;
#[cfg(windows)] mod discord;
#[cfg(windows)] mod distro;
#[cfg(windows)] mod http;
#[cfg(windows)] mod install;
#[cfg(any(windows, test))] mod loaders;
#[cfg(windows)] mod manifest;
#[cfg(windows)] mod others;
#[cfg(windows)] mod registry;
#[cfg(windows)] mod shortcuts;
#[cfg(any(windows, test))] mod version_info;

#[cfg(windows)]
fn main() {
   misstep::install_panic_hook();
   if let Err(err) = windows::run() {
      windows::alert(&windows::describe(&err));
      std::process::exit(1);
   }
}

#[cfg(not(windows))]
fn main() {
   eprintln!("phoenix-inject only runs on Windows");
}

#[cfg(windows)]
mod windows {
   use std::{
      env,
      ffi::{
         OsStr,
         OsString,
         c_void,
      },
      fs,
      io,
      os::windows::ffi::{
         OsStrExt,
         OsStringExt,
      },
      path::{
         Path,
         PathBuf,
      },
      process::Command,
      ptr,
      sync::atomic::{
         AtomicBool,
         Ordering,
      },
      thread,
      time::Duration,
   };

   use misstep::{
      OptionExt,
      ResultExt,
   };

   use crate::{
      loaders::Package,
      manifest::{
         Expected,
         Manifest,
      },
      others::Others,
      registry,
   };

   type Handle = *mut c_void;

   #[repr(C)]
   struct ProcessInformation {
      process:    Handle,
      thread:     Handle,
      process_id: u32,
      thread_id:  u32,
   }

   const PRODUCT: &str = "Cindercord";
   const LAUNCHER: &str = "Cindercord.exe";
   const LAUNCHER_ASSET: &str = if cfg!(target_arch = "aarch64") {
      "Cindercord-windows-aarch64.exe"
   } else {
      "Cindercord-windows-x86_64.exe"
   };
   /// The GitHub repository releases are published in.
   const REPO: &str = "https://github.com/LostMorality/Cindercord";
   /// The release feed. GitHub answers with a redirect to its asset host.
   const FEED: &str = "https://github.com/LostMorality/Cindercord/releases/latest/download";
   const MANIFEST: &str = "latest.json";
   const LOADER_ASSET: &str = if cfg!(target_arch = "aarch64") {
      "phoenix-windows-aarch64.dll"
   } else {
      "phoenix-windows-x86_64.dll"
   };
   /// This loader's key in `version.json`'s `discord_loaders`.
   const PLATFORM: &str = if cfg!(target_arch = "aarch64") {
      "windows-aarch64"
   } else {
      "windows-x86_64"
   };

   const CREATE_SUSPENDED: u32 = 0x4;
   const MEM_COMMIT_RESERVE: u32 = 0x3000;
   const PAGE_READWRITE: u32 = 0x4;

   #[link(name = "kernel32")]
   unsafe extern "system" {
      fn CreateProcessW(
         application: *const u16,
         command_line: *mut u16,
         process_attributes: *const c_void,
         thread_attributes: *const c_void,
         inherit_handles: i32,
         flags: u32,
         environment: *const c_void,
         directory: *const u16,
         startup: *const c_void,
         info: *mut ProcessInformation,
      ) -> i32;
      fn VirtualAllocEx(
         process: Handle,
         address: *const c_void,
         size: usize,
         kind: u32,
         protect: u32,
      ) -> *mut c_void;
      fn WriteProcessMemory(
         process: Handle,
         address: *mut c_void,
         buffer: *const c_void,
         size: usize,
         written: *mut usize,
      ) -> i32;
      fn GetModuleHandleW(name: *const u16) -> Handle;
      fn GetProcAddress(module: Handle, name: *const u8) -> *mut c_void;
      fn LoadLibraryW(name: *const u16) -> Handle;
      fn QueueUserAPC(function: *mut c_void, thread: Handle, data: usize) -> u32;
      fn ResumeThread(thread: Handle) -> u32;
      fn CreateMutexW(attributes: *const c_void, initial_owner: i32, name: *const u16) -> Handle;
      fn ReleaseMutex(mutex: Handle) -> i32;
      fn TerminateProcess(process: Handle, code: u32) -> i32;
      fn CloseHandle(handle: Handle) -> i32;
      fn CreateToolhelp32Snapshot(flags: u32, process_id: u32) -> Handle;
      fn Process32FirstW(snapshot: Handle, entry: *mut c_void) -> i32;
      fn Process32NextW(snapshot: Handle, entry: *mut c_void) -> i32;
      fn Module32FirstW(snapshot: Handle, entry: *mut c_void) -> i32;
      fn Module32NextW(snapshot: Handle, entry: *mut c_void) -> i32;
      fn OpenProcess(access: u32, inherit: i32, process_id: u32) -> Handle;
      fn QueryFullProcessImageNameW(
         process: Handle,
         flags: u32,
         name: *mut u16,
         size: *mut u32,
      ) -> i32;
      fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;
   }

   #[link(name = "user32")]
   unsafe extern "system" {
      fn LoadIconW(instance: Handle, name: *const u16) -> Handle;
      fn MessageBoxW(window: Handle, text: *const u16, caption: *const u16, kind: u32) -> i32;
      fn SendMessageW(window: Handle, message: u32, wparam: usize, lparam: isize) -> isize;
   }

   /// Where `latest.json` and the release assets are, side by side.
   /// `SUNBIRD_SITE` points it at a local server for testing; anything else
   /// must be https, since what it serves is loaded into Discord.
   fn site() -> misstep::Result<String> {
      let site = env::var("SUNBIRD_SITE").unwrap_or_else(|_| FEED.to_owned());
      if !site_allowed(&site) {
         misstep::bail!("SUNBIRD_SITE must be https:// or a localhost server, not {site}");
      }
      Ok(site.trim_end_matches('/').to_owned())
   }

   fn site_allowed(site: &str) -> bool {
      let Some((scheme, rest)) = site.split_once("://") else {
         return false;
      };
      let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
      // Userinfo ("localhost:80@evil.example") would let a remote host pass as local.
      if authority.is_empty()
         || authority.contains(['@', '\\'])
         || authority.chars().any(|c| c.is_whitespace() || c.is_control())
      {
         return false;
      }
      match scheme {
         "https" => true,
         "http" => {
            let (host, port) = match authority.rsplit_once(':') {
               Some((host, port)) => (host, Some(port)),
               None => (authority, None),
            };
            port.is_none_or(|port| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()))
               && (host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1")
         }
         _ => false,
      }
   }

   /// Set by `--quiet`: no dialog opens, every question takes its first
   /// answer, and Discord is not started.
   static QUIET: AtomicBool = AtomicBool::new(false);

   fn quiet() -> bool {
      QUIET.load(Ordering::Relaxed)
   }

   pub fn alert(text: &str) {
      if quiet() {
         eprintln!("{text}");
      }
      message(text, 0x10);
   }

   fn inform(text: &str) {
      message(text, 0x40);
   }

   fn ask(text: &str) -> bool {
      // MB_YESNO | MB_ICONQUESTION, IDYES.
      message(text, 0x24) == 6
   }

   fn message(text: &str, kind: u32) -> i32 {
      if quiet() {
         return 6;
      }
      let title = wide(PRODUCT);
      if let Some(show) = task_dialog() {
         let (headline, detail) = text.split_once("\n\n").unwrap_or((text, ""));
         let (headline, detail) = (wide(headline), wide(detail));
         let config = TaskConfig {
            // TDCBF_YES_BUTTON | TDCBF_NO_BUTTON, or TDCBF_OK_BUTTON.
            common_buttons: if kind == 0x24 { 6 } else { 1 },
            ..task_config(&title, &headline, &detail)
         };
         let mut chosen = 0;
         // SAFETY: the config and its strings outlive this synchronous dialog.
         let result =
            unsafe { show(&raw const config, &raw mut chosen, ptr::null_mut(), ptr::null_mut()) };
         if result >= 0 {
            return chosen;
         }
      }
      // SAFETY: both strings are NUL-terminated and outlive the call.
      unsafe { MessageBoxW(ptr::null_mut(), wide(text).as_ptr(), title.as_ptr(), kind) }
   }

   /// `err` for a person: its outermost context, a sentence saying what
   /// happened and what to do, then the rest as details for a bug report.
   pub fn describe(err: &misstep::Report) -> String {
      let mut contexts = err.contexts().iter().rev();
      let Some(headline) = contexts.next() else {
         return err.to_string();
      };
      let details = contexts
         .map(ToString::to_string)
         .chain(err.chain().map(ToString::to_string))
         .collect::<Vec<_>>()
         .join(": ");
      format!("{headline}\n\nDetails: {details}")
   }

   const SNAPSHOT_PROCESSES: u32 = 0x2;
   const SNAPSHOT_MODULES: u32 = 0x8 | 0x10;
   /// `TERMINATE | QUERY_LIMITED_INFORMATION | SYNCHRONIZE`.
   const PROCESS_ACCESS: u32 = 0x0010_1001;

   /// The UTF-16 text in `entry` from byte `at`, up to its NUL.
   fn entry_text(entry: &[u8], at: usize) -> OsString {
      let units: Vec<u16> = entry[at..]
         .as_chunks::<2>()
         .0
         .iter()
         .map(|pair| u16::from_le_bytes(*pair))
         .take_while(|&unit| unit != 0)
         .collect();
      OsString::from_wide(&units)
   }

   /// Every running process of `exe`, opened to end it: Discord's main
   /// process and its helpers. In a channel install that includes an older
   /// build still running, which a second start would hand off to. When
   /// replacing an install, include its helpers but stay inside that folder.
   fn running(exe: &Path, replacing: bool) -> Vec<(Handle, u32)> {
      let name = exe.file_name().unwrap_or_default();
      let want = exe.as_os_str().to_string_lossy().to_lowercase();
      let channel = |exe: &Path| {
         let root = crate::channel::root(exe.parent()?)?;
         Some(root.as_os_str().to_string_lossy().to_lowercase())
      };
      let want_channel = channel(exe);
      // SAFETY: a process snapshot of the whole system.
      let snapshot = unsafe { CreateToolhelp32Snapshot(SNAPSHOT_PROCESSES, 0) };
      if snapshot as isize == -1 {
         return Vec::new();
      }
      // `PROCESSENTRY32W`: its size first, the pid at 8, the file name at 44.
      let mut entry = [0u64; 71];
      entry[0] = 568;
      let mut found = Vec::new();
      // SAFETY: `entry` is a 568-byte `PROCESSENTRY32W` with its size set.
      let mut more = unsafe { Process32FirstW(snapshot, entry.as_mut_ptr().cast()) } != 0;
      while more {
         let bytes: &[u8] = as_bytes(&entry);
         let pid = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
         let image = entry_text(bytes, 44);
         if image.eq_ignore_ascii_case(name) || replacing && discord_helper(&image) {
            // SAFETY: opens by pid, checked for null below.
            let process = unsafe { OpenProcess(PROCESS_ACCESS, 0, pid) };
            if !process.is_null() {
               let mut path = [0u16; 1024];
               let mut len = u32::try_from(path.len()).unwrap_or(1024);
               // SAFETY: `path` holds `len` units.
               let named = unsafe {
                  QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &raw mut len)
               } != 0;
               let path = String::from_utf16_lossy(&path[..len as usize]).to_lowercase();
               let same = if replacing {
                  Path::new(&path).parent() == Path::new(&want).parent()
               } else {
                  path == want || want_channel.is_some() && channel(Path::new(&path)) == want_channel
               };
               if named && same {
                  found.push((process, pid));
               } else {
                  // SAFETY: opened above, closed once.
                  unsafe { CloseHandle(process) };
               }
            }
         }
         // SAFETY: as above.
         more = unsafe { Process32NextW(snapshot, entry.as_mut_ptr().cast()) } != 0;
      }
      // SAFETY: the snapshot is closed once.
      unsafe { CloseHandle(snapshot) };
      found
   }

   fn discord_helper(image: &OsStr) -> bool {
      let name = image.to_string_lossy().to_ascii_lowercase();
      matches!(
         name.as_str(),
         "discord_media.exe"
            | "discordhookhelper.exe"
            | "discordhookhelper64.exe"
            | "discordsystemhelper.exe"
            | "discord phoenix crash handler.exe"
            | "video-codec-probe.exe"
      ) || name.starts_with("discord") && name.ends_with(" helper (crash handler).exe")
   }

   const WAIT_TIMEOUT: u32 = 258;

   fn wait_process(process: Handle, millis: u32) -> io::Result<()> {
      // SAFETY: the caller keeps a process handle with SYNCHRONIZE open.
      match unsafe { WaitForSingleObject(process, millis) } {
         0 => Ok(()),
         WAIT_TIMEOUT => Err(io::ErrorKind::TimedOut.into()),
         _ => Err(io::Error::last_os_error()),
      }
   }

   fn stop_process(process: Handle, code: u32) -> io::Result<()> {
      // SAFETY: the launcher owns a process handle with TERMINATE and SYNCHRONIZE.
      if unsafe { TerminateProcess(process, code) } == 0 {
         // A helper can exit between the snapshot and TerminateProcess.
         let err = io::Error::last_os_error();
         return wait_process(process, 0).map_err(|_| err);
      }
      wait_process(process, 5000)
   }

   fn finish_processes(open: Vec<(Handle, u32)>, terminate: bool) -> misstep::Result<()> {
      let mut result = Ok(());
      for (process, _) in open {
         if terminate {
            let stopped = stop_process(process, 0);
            result = result.and(stopped);
         }
         // SAFETY: opened by `running`, closed once.
         unsafe { CloseHandle(process) };
      }
      result.context("Cindercord couldn't close Discord. Quit Discord and try again.")?;
      Ok(())
   }

   /// Whether process `pid` has the module at `dll` loaded. Compares whole
   /// paths, since Sunbird also injects a file named phoenix.dll.
   fn has_module(pid: u32, dll: &Path) -> bool {
      let Some(name) = dll.file_name() else {
         return false;
      };
      let want = comparable(dll);
      // SAFETY: a module snapshot of one process.
      let snapshot = unsafe { CreateToolhelp32Snapshot(SNAPSHOT_MODULES, pid) };
      if snapshot as isize == -1 {
         return false;
      }
      // `MODULEENTRY32W`: its size first, the module name at 48, its full
      // path at 0x230.
      let mut entry = [0u64; 135];
      entry[0] = 1080;
      let mut found = false;
      // SAFETY: `entry` is a 1080-byte `MODULEENTRY32W` with its size set.
      let mut more = unsafe { Module32FirstW(snapshot, entry.as_mut_ptr().cast()) } != 0;
      while more && !found {
         let bytes = as_bytes(&entry);
         found = entry_text(bytes, 48).eq_ignore_ascii_case(name)
            && comparable(Path::new(&entry_text(bytes, 0x230))) == want;
         // SAFETY: as above.
         more = unsafe { Module32NextW(snapshot, entry.as_mut_ptr().cast()) } != 0;
      }
      // SAFETY: the snapshot is closed once.
      unsafe { CloseHandle(snapshot) };
      found
   }

   /// `path` resolved and lowercased, without the `\\?\` prefix
   /// `canonicalize` adds, so two spellings of one file compare equal.
   fn comparable(path: &Path) -> String {
      let resolved = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
      let text = resolved.to_string_lossy().to_lowercase();
      text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
   }

   const fn as_bytes(words: &[u64]) -> &[u8] {
      // SAFETY: any `u64`s are valid bytes, and the length covers them.
      unsafe { std::slice::from_raw_parts(words.as_ptr().cast(), size_of_val(words)) }
   }

   fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
      text.as_ref().encode_wide().chain([0]).collect()
   }

   fn append_quoted(command: &mut Vec<u16>, arg: &OsStr) {
      const QUOTE: u16 = b'"' as u16;
      const SLASH: u16 = b'\\' as u16;
      command.push(QUOTE);
      let mut slashes = 0;
      for unit in arg.encode_wide() {
         if unit == SLASH {
            slashes += 1;
            continue;
         }
         // Windows treats backslashes before a quote as escapes.
         let count = if unit == QUOTE {
            slashes * 2 + 1
         } else {
            slashes
         };
         command.extend(std::iter::repeat_n(SLASH, count));
         command.push(unit);
         slashes = 0;
      }
      command.extend(std::iter::repeat_n(SLASH, slashes * 2));
      command.push(QUOTE);
   }

   fn check(ok: bool) -> io::Result<()> {
      if ok {
         Ok(())
      } else {
         Err(io::Error::last_os_error())
      }
   }

   /// An in-app restart may have exited before the launcher opens its handle.
   fn wait_for_exit(pid: u32, timeout: Duration) -> io::Result<()> {
      const SYNCHRONIZE: u32 = 0x0010_0000;
      const ERROR_INVALID_PARAMETER: i32 = 87;
      // SAFETY: opens by pid, checked for null below.
      let process = unsafe { OpenProcess(SYNCHRONIZE, 0, pid) };
      if process.is_null() {
         let err = io::Error::last_os_error();
         return if err.raw_os_error() == Some(ERROR_INVALID_PARAMETER) {
            Ok(())
         } else {
            Err(err)
         };
      }
      let millis = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX - 1);
      let result = wait_process(process, millis);
      // SAFETY: OpenProcess returned this handle and we close it once.
      unsafe { CloseHandle(process) };
      result
   }

   /// Only one launcher may replace the files in this session at a time.
   struct LaunchLock(Handle);

   impl LaunchLock {
      fn acquire() -> misstep::Result<Self> {
         // SAFETY: default security and a NUL-terminated session-local name.
         let mutex =
            unsafe { CreateMutexW(ptr::null(), 0, wide(r"Local\CindercordLauncher").as_ptr()) };
         check(!mutex.is_null())?;
         // SAFETY: the mutex remains open until the wait completes.
         match unsafe { WaitForSingleObject(mutex, 30_000) } {
            // WAIT_ABANDONED also grants ownership.
            0 | 0x80 => Ok(Self(mutex)),
            status => {
               let err = io::Error::last_os_error();
               // SAFETY: the wait did not take ownership.
               unsafe { CloseHandle(mutex) };
               if status == WAIT_TIMEOUT {
                  misstep::bail!(
                     "Another Cindercord launch is still running. Try again after it finishes."
                  );
               }
               Err(err.into())
            },
         }
      }
   }

   impl Drop for LaunchLock {
      fn drop(&mut self) {
         // SAFETY: the launcher holds this mutex on the acquiring thread.
         unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
         }
      }
   }

   /// Set for the launcher a self-update starts, so it doesn't update again.
   const SELF_UPDATED: &str = "SUNBIRD_SELF_UPDATED";
   /// Picks the update channel like `--channel`.
   const CHANNEL_VAR: &str = "SUNBIRD_CHANNEL";
   /// Picks the Discord install like `--discord`. Discord inherits it, so
   /// every restart through the launcher starts the same install.
   const DISCORD_VAR: &str = "SUNBIRD_DISCORD";

   /// Where the launcher takes Cindercord from, as `crates/runtime/src/update.rs`
   /// names them in `launcher.conf`.
   #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
   enum Channel {
      #[default]
      Stable,
      Prerelease,
   }

   impl Channel {
      fn parse(name: &str) -> Option<Self> {
         match name.trim() {
            "stable" => Some(Self::Stable),
            "prerelease" => Some(Self::Prerelease),
            _ => None,
         }
      }

      const fn name(self) -> &'static str {
         match self {
            Self::Stable => "stable",
            Self::Prerelease => "prerelease",
         }
      }

      /// Where this channel's `latest.json` and assets are. GitHub's
      /// `latest` skips prereleases, so on the release feed they come from
      /// the rolling `prerelease` tag; a test site keeps them under
      /// `prerelease/`.
      fn base(self, site: &str) -> String {
         match self {
            Self::Stable => site.to_owned(),
            Self::Prerelease if site == FEED => format!("{REPO}/releases/download/prerelease"),
            Self::Prerelease => format!("{site}/prerelease"),
         }
      }

      /// The channel loader `version` was published on: prerelease builds
      /// carry `-pre.<run>`.
      fn of_version(version: &str) -> Self {
         if version.contains("-pre.") {
            Self::Prerelease
         } else {
            Self::Stable
         }
      }

      /// The last `channel=` line of `conf`; a missing or unknown one is
      /// stable.
      fn from_conf(conf: &str) -> Self {
         conf
            .lines()
            .rev()
            .find_map(|line| {
               let (key, value) = line.split_once('=')?;
               (key.trim() == "channel").then_some(value)
            })
            .and_then(Self::parse)
            .unwrap_or_default()
      }
   }

   #[derive(Default)]
   struct LaunchArgs {
      pid:             Option<u32>,
      channel:         Option<Channel>,
      app:             Option<PathBuf>,
      dll:             Option<OsString>,
      no_runtime:      bool,
      uninstall:       bool,
      install_discord: bool,
      forwarded:       Vec<OsString>,
   }

   /// The first Discord argument or `--` ends the launcher's options.
   fn parse_args(mut args: impl Iterator<Item = OsString>) -> misstep::Result<LaunchArgs> {
      let mut launch = LaunchArgs::default();
      while let Some(arg) = args.next() {
         match arg.to_str() {
            Some("--") => break,
            Some("--wait-pid") => {
               let pid = args
                  .next()
                  .and_then(|s| s.to_str()?.parse().ok())
                  .filter(|&pid| pid != 0)
                  .context("--wait-pid needs a process id")?;
               launch.pid = Some(pid);
            },
            Some("--channel") => {
               let name = args
                  .next()
                  .context("--channel needs stable or prerelease")?;
               launch.channel = Some(
                  Channel::parse(&name.to_string_lossy())
                     .context("Use stable or prerelease for --channel.")?,
               );
            },
            Some("--discord") => {
               let dir = args
                  .next()
                  .filter(|dir| !dir.is_empty())
                  .context("--discord needs the folder Discord Phoenix is installed in")?;
               // A restart runs from Discord's folder.
               launch.app = Some(std::path::absolute(dir)?);
            },
            Some("--uninstall") => launch.uninstall = true,
            Some("--install-discord") => launch.install_discord = true,
            Some("--no-runtime" | "--gate-only") => launch.no_runtime = true,
            _ if launch.dll.is_none()
               && Path::new(&arg)
                  .extension()
                  .is_some_and(|ext| ext.eq_ignore_ascii_case("dll")) =>
            {
               launch.dll = Some(arg);
            },
            _ => {
               launch.forwarded.push(arg);
               break;
            },
         }
      }
      launch.forwarded.extend(args);
      if launch.uninstall && launch.install_discord {
         misstep::bail!("Choose either --uninstall or --install-discord.");
      }
      Ok(launch)
   }

   /// Tells a newer launcher that the user agreed to replace the other mods.
   const REPLACE_VAR: &str = "CINDERCORD_REPLACE";

   /// Left in Cindercord's home when it downloaded Discord Phoenix onto a PC
   /// that had none, so uninstalling takes that away too.
   const PLACED_FILE: &str = "placed-discord.txt";

   /// Where the launcher saves the Discord install it starts.
   const DISCORD_FILE: &str = "discord.txt";

   /// The official installer's Discord, when nothing else names one.
   fn default_app(local: &Path) -> PathBuf {
      local.join(r"DiscordPhoenix\app")
   }

   /// The saved Discord install, while it still holds Phoenix.
   fn saved_app(home: &Path) -> Option<PathBuf> {
      let raw = fs::read_to_string(home.join(DISCORD_FILE)).ok()?;
      let raw = raw.trim();
      if raw.is_empty() {
         return None;
      }
      let saved = std::path::absolute(raw).ok()?;
      if let Some(app) = crate::discord::app_in(&saved) {
         return Some(app);
      }
      // A saved channel install whose builds can't be listed (Windows lets
      // known files open without list access) stays picked, rather than
      // discovering and launching a different install. Any other saved path
      // without Phoenix falls through to discovery.
      saved.join("Update.exe").is_file().then_some(saved)
   }

   fn save_app(home: &Path, app: &Path) {
      let saved = crate::discord::saved_path(app);
      let _ = fs::create_dir_all(home)
         .and_then(|()| fs::write(home.join(DISCORD_FILE), saved.as_os_str().as_encoded_bytes()));
   }

   /// The folder holding Discord's executable: `--discord`'s, saved when this
   /// run installs Cindercord, else `SUNBIRD_DISCORD`'s, else the saved one,
   /// else the only Phoenix install found or the one the user picks, which is
   /// saved. With none found, it offers to download the one the `wanted`
   /// channel pins. `None` when the user said no or closed a picker.
   fn discord_app(
      local: &Path,
      home: &Path,
      asked: Option<PathBuf>,
      installing: bool,
      wanted: Option<Channel>,
   ) -> misstep::Result<Option<PathBuf>> {
      let var = env::var_os(DISCORD_VAR).filter(|dir| !dir.is_empty());
      let mut pins = None;
      let (mut app, mut save) = if let Some(dir) = asked {
         (crate::discord::app_in(&dir).unwrap_or(dir), installing)
      } else if let Some(dir) = var {
         let dir = std::path::absolute(dir)?;
         (crate::discord::app_in(&dir).unwrap_or(dir), false)
      } else if let Some(app) = saved_app(home) {
         (app, false)
      } else {
         let mut found = crate::discord::installs(local);
         let picked = match found.len() {
            0 => {
               let app = default_app(local);
               // Never over a Discord already there.
               if crate::discord::client(&app).is_none() {
                  let pin = discord_pins(channel(local, &app, wanted)?)
                     .and_then(|pins| tested(&pins))
                     .context(NO_DISCORD)?;
                  let question = format!(
                     "Download Discord Phoenix?\n\nCindercord runs on Discord Phoenix, Discord's \
                      new desktop app, and it isn't on this PC. {}",
                     download_note(&pin)
                  );
                  if !ask(&question) || !place_discord(home, &app, &pin, None)? {
                     return Ok(None);
                  }
                  save_app(home, &app);
               }
               return Ok(Some(app));
            },
            1 => 0,
            _ => {
               pins = discord_pins(wanted.unwrap_or_default());
               let supported = pins
                  .as_deref()
                  .and_then(|pins| crate::loaders::pinned(pins, PLATFORM));
               let Some(picked) = pick(&found, &default_app(local), supported) else {
                  return Ok(None);
               };
               picked
            },
         };
         (found.swap_remove(picked), true)
      };
      if installing
         && crate::discord::phoenix(&app).is_some()
         && let Some(build) = crate::discord::effective(home, &app)
      {
         let selected = wanted.unwrap_or(channel(local, &app, None)?);
         if selected != wanted.unwrap_or_default() || pins.is_none() {
            pins = discord_pins(selected);
         }
         if let Some(pins) = pins
            && crate::loaders::unsupported(&pins, PLATFORM, &build)
            && let Some(pin) = tested(&pins)
         {
            let target = default_app(local);
            let current = crate::discord::phoenix(&target);
            let reuse = current.is_some()
               && crate::discord::effective(home, &target).as_ref() == Some(&pin.version);
            let action = if reuse { "Use" } else { "Install" };
            let detail = if reuse || !target.exists() {
               target.display().to_string()
            } else {
               format!(
                  "Close Discord and replace the app in {}. Any call will end.",
                  target.display()
               )
            };
            match offer_pin(&build, &pin.version, action, &detail) {
               Choice::Picked(0) => {
                  if !reuse && !place_discord(home, &target, &pin, current.as_deref())? {
                     return Ok(None);
                  }
                  channel(local, &target, Some(selected))?;
                  app = target;
                  save = true;
               },
               Choice::Picked(_) => {},
               _ => return Ok(None),
            }
         }
      }
      if save && crate::discord::phoenix(&app).is_some() {
         save_app(home, &app);
      }
      // The channel install rather than its build, so a restart after
      // Discord's updater added a build starts the newest.
      // SAFETY: the launcher is single-threaded.
      unsafe { env::set_var(DISCORD_VAR, crate::discord::saved_path(&app)) };
      Ok(Some(app))
   }

   const NO_DISCORD: &str = "Cindercord couldn't check which Discord to download.\n\nCheck your \
                             internet connection, then open Cindercord again.";

   /// The Discord `pins` lists as the one Cindercord is tested with.
   fn tested(pins: &str) -> Option<Package> {
      crate::loaders::pin(pins, PLATFORM).filter(crate::install::usable)
   }

   fn download_note(package: &Package) -> String {
      let size = package
         .size
         .map_or_else(String::new, |size| format!(", {} MB", size.div_ceil(1 << 20)));
      format!(
         "It is downloaded straight from Discord (version {}{size}). Your normal Discord app stays \
          as it is.",
         package.version
      )
   }

   /// The Discord a first install runs in.
   enum Plan {
      Use(PathBuf),
      /// Downloads the tested build into the official installer's folder.
      Place(Package),
   }

   /// Any Discord Phoenix on this PC that Cindercord supports, the saved and
   /// the official installer's first, else a download of the tested one.
   /// Offline, whichever Phoenix is there.
   fn plan(local: &Path, home: &Path, channel: Channel) -> misstep::Result<Plan> {
      let pins = discord_pins(channel);
      let mut found: Vec<PathBuf> = saved_app(home)
         .into_iter()
         .chain(crate::discord::installs(local))
         .filter(|app| crate::discord::phoenix(app).is_some())
         .collect();
      let supported = found.iter().position(|app| {
         let build = crate::discord::effective(home, app);
         !pins.as_deref().zip(build.as_deref()).is_some_and(|(pins, build)| {
            crate::loaders::unsupported(pins, PLATFORM, build)
         })
      });
      if let Some(index) = supported {
         return Ok(Plan::Use(found.swap_remove(index)));
      }
      if let Some(pin) = pins.as_deref().and_then(tested) {
         return Ok(Plan::Place(pin));
      }
      found
         .into_iter()
         .next()
         .map(Plan::Use)
         .context(NO_DISCORD)
   }

   /// What the first install does, for the one question it asks. `current` is
   /// the version of the Discord a download replaces.
   fn consent(plan: &Plan, current: Option<&str>, others: &Others) -> (String, String, Vec<String>) {
      let discord = match (plan, current) {
         (Plan::Use(_), _) => "It runs in the Discord Phoenix already on this PC.".to_owned(),
         (Plan::Place(package), None) => {
            format!(
               "It runs on Discord Phoenix, Discord's new desktop app. {}",
               download_note(package)
            )
         },
         (Plan::Place(package), Some(current)) => {
            format!(
               "It replaces Discord Phoenix {current} with {}, the version it is tested with. Your \
                login and settings stay.",
               package.version
            )
         },
      };
      let mut content = format!(
         "Cindercord adds plugins and themes to Discord and sets everything up for you.\n\n\
          {discord}\n\nIf Discord is open, it closes and any call ends."
      );
      if !others.equicord.is_empty() {
         content.push_str(
            "\n\nEquicord 2 is taken out of Discord first, because the two can't run together.",
         );
      }
      if others.is_empty() {
         return ("Install Cindercord?".to_owned(), content, vec![
            "Install Cindercord\nOpens Discord when it is done".to_owned(),
         ]);
      }
      let names = others.names();
      let note = if others.sunbird.is_some() {
         "Keeps your Sunbird plugins, themes and settings"
      } else {
         "Opens Discord when it is done"
      };
      let choice = others.equicord.is_empty();
      let recommended = if choice { " (recommended)" } else { "" };
      let mut labels = vec![format!("Replace {names}{recommended}\n{note}")];
      if choice {
         labels.push(format!("Install Cindercord and keep {names}\nYou open the one you want"));
      }
      (format!("Replace {names} with Cindercord?"), content, labels)
   }

   /// The first install: asks once, then gets Discord ready. The folder
   /// holding Discord's executable and whether to replace the other mods, or
   /// `None` when the user said no.
   fn set_up(
      local: &Path,
      home: &Path,
      wanted: Option<Channel>,
   ) -> misstep::Result<Option<(PathBuf, bool)>> {
      let target = default_app(local);
      let selected = wanted.unwrap_or(channel(local, &target, None)?);
      let plan = plan(local, home, selected)?;
      let others = Others::find(local);
      let current = crate::discord::phoenix(&target);
      let version = current
         .as_deref()
         .map(|exe| crate::discord::version(exe).unwrap_or_else(|| "(unknown version)".to_owned()));
      let (headline, content, labels) = consent(&plan, version.as_deref(), &others);
      let replace = match command_links(&headline, &content, &labels) {
         Choice::Picked(index) => index == 0 && !others.is_empty(),
         Choice::NoDialog if ask(&format!("{headline}\n\n{content}")) => !others.is_empty(),
         _ => return Ok(None),
      };
      let app = match plan {
         Plan::Use(app) => app,
         Plan::Place(package) => {
            if !place_discord(home, &target, &package, current.as_deref())? {
               return Ok(None);
            }
            target
         },
      };
      save_app(home, &app);
      // SAFETY: the launcher is single-threaded.
      unsafe { env::set_var(DISCORD_VAR, crate::discord::saved_path(&app)) };
      Ok(Some((app, replace)))
   }

   /// Closes the Discord in `app` with its helpers.
   fn close_discord(app: &Path) -> misstep::Result<()> {
      if let Some(exe) = crate::discord::client(app) {
         finish_processes(running(&exe, false), true)?;
         finish_processes(running(&exe, true), true)?;
      }
      Ok(())
   }

   /// Uninstalls Sunbird and Equicord 2 once Cindercord is ready to start in
   /// `app`. Sunbird's plugins and settings are copied over first.
   fn replace_others(local: &Path, home: &Path, app: &Path) -> misstep::Result<()> {
      let others = Others::find(local);
      if others.is_empty() {
         return Ok(());
      }
      for app in crate::discord::installs(local) {
         close_discord(&app)?;
      }
      for app in &others.equicord {
         let exe = phoenix_exe(app)?;
         crate::install::patiently(|| crate::others::remove_equicord(app, &exe)).with_context(|| {
            format!(
               "Cindercord couldn't take Equicord 2 out of {}.\n\nQuit Discord, then open \
                Cindercord again.",
               app.display()
            )
         })?;
      }
      let Some(sunbird) = others.sunbird else {
         return Ok(());
      };
      let launcher = home.join(LAUNCHER);
      let old = sunbird.join(crate::others::SUNBIRD_LAUNCHER);
      finish_processes(running(&old, true), true)?;
      let old_app = saved_app(&sunbird).unwrap_or_else(|| default_app(local));
      crate::others::carry(
         &crate::discord::data_dir(local, &old_app).join("sunbird"),
         &crate::discord::data_dir(local, app).join("cindercord"),
      )
      .context(
         "Cindercord couldn't copy your Sunbird plugins and settings, so Sunbird is still \
          installed.",
      )?;
      // Missing shortcuts never stop Discord from starting.
      let _ = crate::shortcuts::take_over(&old, &launcher);
      let run = Some(crate::others::SUNBIRD);
      if let Some(command) = registry::read(registry::RUN_KEY, run) {
         if let Some(command) = moved_command(&command, &old, &launcher) {
            registry::write(registry::RUN_KEY, Some(PRODUCT), &command);
         }
         registry::remove(registry::RUN_KEY, run);
      }
      release_links(app, &old);
      if let Err(err) = remove_folder(&sunbird) {
         alert(&format!(
            "Cindercord replaced Sunbird, but a few of its files are left.\n\nYou can delete {} \
             ({err}).",
            sunbird.display()
         ));
      }
      Ok(())
   }

   /// `command`, which runs `from`, running `to` with the same arguments.
   fn moved_command(command: &str, from: &Path, to: &Path) -> Option<String> {
      let prefix = format!("\"{}\"", from.display());
      let head = command.get(..prefix.len())?;
      head
         .eq_ignore_ascii_case(&prefix)
         .then(|| format!("\"{}\"{}", to.display(), &command[prefix.len()..]))
   }

   /// Deletes `dir` and what is in it.
   fn remove_folder(dir: &Path) -> io::Result<()> {
      match crate::install::patiently(|| fs::remove_dir_all(dir)) {
         Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err),
         _ => Ok(()),
      }
   }

   /// What someone who opened the downloaded launcher again wants.
   enum Wish {
      Open,
      ChangeDiscord,
      Uninstall,
   }

   /// Asks it, `None` when they closed the dialog.
   fn wish() -> Option<Wish> {
      match command_links("Cindercord is already installed", "What would you like to do?", &[
         "Open Cindercord\nGets the newest version first".to_owned(),
         "Repair or change Discord\nDownloads Discord again, or another version of it".to_owned(),
         "Uninstall Cindercord\nYou can keep your plugins and settings".to_owned(),
      ]) {
         Choice::Picked(1) => Some(Wish::ChangeDiscord),
         Choice::Picked(2) => Some(Wish::Uninstall),
         Choice::Declined => None,
         _ => Some(Wish::Open),
      }
   }

   fn discord_pins(channel: Channel) -> Option<String> {
      let base = channel.base(&site().ok()?);
      crate::http::text(&format!("{base}/discord.json"), Duration::from_secs(10)).ok().flatten()
   }

   fn offer_pin(build: &str, pin: &str, action: &str, detail: &str) -> Choice {
      let warning = format!("Cindercord doesn't fully support Discord {build} yet.");
      let install = format!("{action} Discord {pin} (recommended)");
      let content = "Discord may crash or some plugins may not work.";
      match command_links(&warning, content, &[
         format!("{install}\n{detail}"),
         format!("Continue with Discord {build} anyway"),
      ]) {
         Choice::NoDialog if ask(&format!("{warning}\n{content}\n\n{install}?\n{detail}")) => {
            Choice::Picked(0)
         },
         choice => choice,
      }
   }

   /// `TASKDIALOG_BUTTON`, which `commctrl.h` packs to 1 byte.
   #[repr(C, packed)]
   struct TaskButton {
      id:   i32,
      text: *const u16,
   }

   /// `TASKDIALOGCONFIG`, packed like its button.
   #[repr(C, packed)]
   struct TaskConfig {
      size:              u32,
      parent:            Handle,
      instance:          Handle,
      flags:             i32,
      common_buttons:    i32,
      title:             *const u16,
      icon:              *const u16,
      instruction:       *const u16,
      content:           *const u16,
      button_count:      u32,
      buttons:           *const TaskButton,
      default_button:    i32,
      radio_count:       u32,
      radios:            *const TaskButton,
      default_radio:     i32,
      verification:      *const u16,
      expanded:          *const u16,
      expanded_control:  *const u16,
      collapsed_control: *const u16,
      footer_icon:       *const u16,
      footer:            *const u16,
      callback:          Option<TaskCallback>,
      callback_data:     isize,
      width:             u32,
   }

   type TaskDialog =
      unsafe extern "system" fn(*const TaskConfig, *mut i32, *mut i32, *mut i32) -> i32;
   type TaskCallback = unsafe extern "system" fn(Handle, u32, usize, isize, isize) -> i32;

   /// Common Controls 6's `TaskDialogIndirect`, which the launcher's manifest
   /// asks for.
   fn task_dialog() -> Option<TaskDialog> {
      // SAFETY: a NUL-terminated name.
      let comctl = unsafe { LoadLibraryW(wide("comctl32.dll").as_ptr()) };
      if comctl.is_null() {
         return None;
      }
      // SAFETY: a loaded module and a NUL-terminated name.
      let show = unsafe { GetProcAddress(comctl, c"TaskDialogIndirect".as_ptr().cast()) };
      // SAFETY: `TaskDialogIndirect`'s signature in `commctrl.h`.
      (!show.is_null()).then(|| unsafe { std::mem::transmute::<*mut c_void, TaskDialog>(show) })
   }

   // MAKEINTRESOURCE(1), the launcher's icon group in winres.rs.
   const SUNBIRD_ICON: *const u16 = ptr::without_provenance(1);

   /// A task dialog showing `title`, `instruction` and `content`, which must
   /// outlive it, with the launcher's icon.
   fn task_config(title: &[u16], instruction: &[u16], content: &[u16]) -> TaskConfig {
      TaskConfig {
         size:              size_of::<TaskConfig>().try_into().unwrap_or(u32::MAX),
         parent:            ptr::null_mut(),
         // SAFETY: null names the current executable.
         instance:          unsafe { GetModuleHandleW(ptr::null()) },
         flags:             0,
         common_buttons:    0,
         title:             title.as_ptr(),
         icon:              SUNBIRD_ICON,
         instruction:       instruction.as_ptr(),
         content:           content.as_ptr(),
         button_count:      0,
         buttons:           ptr::null(),
         default_button:    0,
         radio_count:       0,
         radios:            ptr::null(),
         default_radio:     0,
         verification:      ptr::null(),
         expanded:          ptr::null(),
         expanded_control:  ptr::null(),
         collapsed_control: ptr::null(),
         footer_icon:       ptr::null(),
         footer:            ptr::null(),
         callback:          Some(on_dialog),
         callback_data:     0,
         width:             0,
      }
   }

   /// Asks which of several Discord installs to start, by index. `None` when
   /// the user cancels. Without the task dialog it takes `default`, the
   /// official installer's, when found, else the first, and says so. The
   /// install of `supported`, the channel's pinned build, is marked.
   fn pick(apps: &[PathBuf], default: &Path, supported: Option<&str>) -> Option<usize> {
      let labels: Vec<String> = apps
         .iter()
         .map(|app| {
            let version = crate::discord::phoenix(app)
               .and_then(|exe| crate::discord::version(&exe))
               .unwrap_or_else(|| "of an unknown version".to_owned());
            let note = if supported == Some(version.as_str()) {
               " (supported)"
            } else {
               ""
            };
            format!("Discord {version}{note}\n{}", app.display())
         })
         .collect();
      let picked = command_links(
         "Which Discord should Cindercord start?",
         "Cindercord found more than one Discord Phoenix install and starts the one you pick \
          from now on. Run the Cindercord installer again to switch.",
         &labels,
      );
      match picked {
         Choice::Picked(index) => Some(index),
         Choice::Declined => None,
         Choice::NoDialog => {
            let index = apps.iter().position(|app| app == default).unwrap_or(0);
            inform(&format!(
               "Cindercord found {} Discord Phoenix installs and starts the one in {}.\n\nRun \
                the Cindercord installer with --discord <folder> to start another.",
               apps.len(),
               apps[index].display()
            ));
            Some(index)
         },
      }
   }

   /// What the user did with the picker.
   enum Choice {
      Picked(usize),
      Declined,
      NoDialog,
   }

   /// A task dialog with one command link per label, the first the default,
   /// and Cancel.
   fn command_links(instruction: &str, content: &str, labels: &[String]) -> Choice {
      /// The first button's id; Cancel is 2.
      const FIRST: i32 = 100;
      if quiet() {
         return Choice::Picked(0);
      }
      let Some(show) = task_dialog() else {
         return Choice::NoDialog;
      };
      let texts: Vec<Vec<u16>> = labels.iter().map(wide).collect();
      let buttons: Vec<TaskButton> = texts
         .iter()
         .zip(FIRST..)
         .map(|(text, id)| TaskButton { id, text: text.as_ptr() })
         .collect();
      let (title, instruction, content) = (wide(PRODUCT), wide(instruction), wide(content));
      let config = TaskConfig {
         // `TDF_ALLOW_DIALOG_CANCELLATION | TDF_USE_COMMAND_LINKS`.
         flags: 0x18,
         // `TDCBF_CANCEL_BUTTON`.
         common_buttons: 0x8,
         button_count: buttons.len().try_into().unwrap_or(0),
         buttons: buttons.as_ptr(),
         default_button: FIRST,
         ..task_config(&title, &instruction, &content)
      };
      let mut chosen = 0;
      // SAFETY: the config's strings and buttons outlive the call, and the
      // outputs left null are optional.
      let result =
         unsafe { show(&raw const config, &raw mut chosen, ptr::null_mut(), ptr::null_mut()) };
      if result < 0 {
         return Choice::NoDialog;
      }
      usize::try_from(chosen - FIRST)
         .ok()
         .filter(|&index| index < labels.len())
         .map_or(Choice::Declined, Choice::Picked)
   }

   /// What the progress dialog's callback reads.
   struct Watch<'a> {
      progress: &'a crate::install::Progress,
      finished: &'a AtomicBool,
      /// Set when the callback closed the dialog because the work finished.
      closed:   AtomicBool,
   }

   /// Set once the user cancels a progress dialog, so nothing downloads again
   /// from another source after it.
   static CANCELED: AtomicBool = AtomicBool::new(false);

   /// Runs `work` on another thread under a task dialog with a progress bar
   /// and Cancel. `None` when the user canceled, which `work` sees in its
   /// `Progress`. Without the task dialog it waits for `work` unseen.
   fn progress<T: Send>(
      instruction: &str,
      opening: &str,
      work: impl FnOnce(&crate::install::Progress) -> misstep::Result<T> + Send,
   ) -> Option<misstep::Result<T>> {
      let state = crate::install::Progress::default();
      let finished = AtomicBool::new(false);
      thread::scope(|scope| {
         let worker = scope.spawn(|| {
            let result = work(&state);
            finished.store(true, Ordering::Release);
            result
         });
         let watch = Watch {
            progress: &state,
            finished: &finished,
            closed:   AtomicBool::new(false),
         };
         let canceled =
            show_progress(instruction, opening, &watch) && !watch.closed.load(Ordering::Acquire);
         if canceled {
            state.cancel.store(true, Ordering::Relaxed);
            CANCELED.store(true, Ordering::Relaxed);
         }
         let result = worker
            .join()
            .unwrap_or_else(|_| Err(misstep::report!("the install stopped unexpectedly")));
         (!canceled).then_some(result)
      })
   }

   /// Shows the progress dialog until the user cancels or `watch` finishes,
   /// false without the task dialog.
   fn show_progress(instruction: &str, opening: &str, watch: &Watch<'_>) -> bool {
      if quiet() {
         return false;
      }
      let Some(show) = task_dialog() else {
         return false;
      };
      let (title, instruction) = (wide(PRODUCT), wide(instruction));
      // As wide as the lines that replace it, which keep its size.
      let content = wide(opening);
      let config = TaskConfig {
         // `TDF_ALLOW_DIALOG_CANCELLATION | TDF_SHOW_PROGRESS_BAR |
         // TDF_CALLBACK_TIMER`.
         flags: 0xA08,
         // `TDCBF_CANCEL_BUTTON`.
         common_buttons: 0x8,
         callback_data: ptr::from_ref(watch) as isize,
         ..task_config(&title, &instruction, &content)
      };
      // SAFETY: the config's strings and `watch` outlive the call, which
      // returns once the dialog is closed, and the outputs left null are
      // optional.
      unsafe {
         show(
            &raw const config,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
         ) >= 0
      }
   }

   /// Sets the window icon and updates dialogs that have a progress bar.
   unsafe extern "system" fn on_dialog(
      window: Handle,
      note: u32,
      _: usize,
      _: isize,
      data: isize,
   ) -> i32 {
      const TDN_CREATED: u32 = 0;
      const TDN_TIMER: u32 = 4;
      const TDM_CLICK_BUTTON: u32 = 0x400 + 102;
      const TDM_SET_PROGRESS_BAR_RANGE: u32 = 0x400 + 105;
      const TDM_SET_PROGRESS_BAR_POS: u32 = 0x400 + 106;
      const TDM_UPDATE_ELEMENT_TEXT: u32 = 0x400 + 114;
      const IDCANCEL: usize = 2;
      if note == TDN_CREATED {
         // SAFETY: the shared icon belongs to this module for its lifetime.
         unsafe {
            let icon = LoadIconW(GetModuleHandleW(ptr::null()), SUNBIRD_ICON);
            SendMessageW(window, 0x80, 0, icon as isize); // WM_SETICON, ICON_SMALL
            SendMessageW(window, 0x80, 1, icon as isize); // ICON_BIG
         }
      }
      if data == 0 {
         return 0;
      }
      // SAFETY: `show_progress` passes a `Watch` that outlives the dialog.
      let watch = unsafe { &*(data as *const Watch<'_>) };
      match note {
         // SAFETY: the dialog's window, on its own thread. The range is
         // `MAKELPARAM(0, 1000)`.
         TDN_CREATED => unsafe {
            SendMessageW(window, TDM_SET_PROGRESS_BAR_RANGE, 0, 1000 << 16);
         },
         TDN_TIMER => {
            let progress = watch.progress;
            let text = progress
               .text
               .lock()
               .unwrap_or_else(std::sync::PoisonError::into_inner)
               .clone();
            let permille = progress.permille.load(Ordering::Relaxed) as usize;
            // SAFETY: the dialog's window, on its own thread, and a
            // NUL-terminated text that outlives the call.
            unsafe {
               SendMessageW(window, TDM_SET_PROGRESS_BAR_POS, permille, 0);
               if !text.is_empty() {
                  SendMessageW(
                     window,
                     TDM_UPDATE_ELEMENT_TEXT,
                     0,
                     wide(&text).as_ptr() as isize,
                  );
               }
            }
            if watch.finished.load(Ordering::Acquire) {
               watch.closed.store(true, Ordering::Release);
               // SAFETY: as above.
               unsafe { SendMessageW(window, TDM_CLICK_BUTTON, IDCANCEL, 0) };
            }
         },
         _ => {},
      }
      0
   }

   /// Whether a self-update started this launcher, and the channel
   /// `SUNBIRD_CHANNEL` asks for. Both are removed, so Discord and the
   /// launcher an in-app restart starts don't inherit them: that restart
   /// follows a channel switched in Cindercord's settings since.
   fn take_env() -> (bool, Option<String>) {
      let self_updated = env::var_os(SELF_UPDATED).is_some();
      let channel = env::var(CHANNEL_VAR).ok().filter(|name| !name.is_empty());
      // SAFETY: the launcher is single-threaded.
      unsafe {
         env::remove_var(SELF_UPDATED);
         env::remove_var(CHANNEL_VAR);
      }
      (self_updated, channel)
   }

   /// `launcher.conf` in Cindercord's home beside `app`'s data, which its
   /// settings write (`crates/runtime-desktop/src/config.rs`).
   fn conf_path(local: &Path, app: &Path) -> PathBuf {
      crate::discord::data_dir(local, app)
         .join("cindercord")
         .join("launcher.conf")
   }

   /// The channel to update from: the one asked for, saved first so
   /// Cindercord's settings and later starts follow it, or the saved one.
   fn channel(local: &Path, app: &Path, asked: Option<Channel>) -> misstep::Result<Channel> {
      let path = conf_path(local, app);
      let conf = match fs::read_to_string(&path) {
         Ok(conf) => conf,
         Err(err) if err.kind() == io::ErrorKind::NotFound => String::new(),
         // Saving would drop the file's other settings unseen.
         Err(err) if asked.is_some() => {
            misstep::bail!("Cindercord couldn't read {}: {err}", path.display());
         },
         Err(_) => return Ok(Channel::default()),
      };
      let Some(asked) = asked else {
         return Ok(Channel::from_conf(&conf));
      };
      // Without a line it is stable, so going back needs no file.
      if Channel::from_conf(&conf) != asked {
         let fresh = path.with_extension("conf.launcher");
         fs::create_dir_all(path.parent().unwrap_or(local))
            .and_then(|()| fs::write(&fresh, with_channel(&conf, asked)))
            .and_then(|()| fs::rename(&fresh, &path))
            .with_context(|| format!("Cindercord couldn't save its channel in {}.", path.display()))?;
      }
      Ok(asked)
   }

   /// `conf` with its `channel=` lines replaced by one for `channel`.
   fn with_channel(conf: &str, channel: Channel) -> String {
      let mut text = String::new();
      for line in conf.lines() {
         if line
            .split_once('=')
            .is_none_or(|(key, _)| key.trim() != "channel")
         {
            text.push_str(line);
            text.push('\n');
         }
      }
      text.push_str("channel=");
      text.push_str(channel.name());
      text.push('\n');
      text
   }

   /// Takes `--quiet` out of the launcher's own arguments.
   fn take_quiet(args: &mut Vec<OsString>) -> bool {
      let found = args
         .iter()
         .take_while(|arg| *arg != "--")
         .position(|arg| arg == "--quiet");
      if let Some(at) = found {
         args.remove(at);
      }
      found.is_some()
   }

   /// What this run starts.
   struct Start {
      /// The folder holding Discord's executable.
      app:     PathBuf,
      /// Whether this is the first install, whose question covers closing
      /// Discord.
      first:   bool,
      /// Whether the user agreed to replace the other mods.
      replace: bool,
   }

   /// Asks what the launcher needs to know and gets Discord ready. `None` when
   /// there is nothing to start.
   fn choose(
      local: &Path,
      home: &Path,
      dev: bool,
      asked_app: Option<PathBuf>,
      asked: Option<Channel>,
   ) -> misstep::Result<Option<Start>> {
      let installing =
         !dev && !same_file(&env::current_exe()?, &home.join(LAUNCHER));
      let first = installing && !home.join(LAUNCHER).is_file();
      if installing && !first && !quiet() && env::args_os().len() == 1 {
         match wish() {
            Some(Wish::Open) => {},
            Some(Wish::ChangeDiscord) => {
               let channel = channel(local, &default_app(local), None)?;
               if install_discord(local, home, channel)?.is_none() {
                  return Ok(None);
               }
            },
            Some(Wish::Uninstall) => return uninstall(local, home, None).map(|()| None),
            None => return Ok(None),
         }
      }
      let named = asked_app.is_some() || env::var_os(DISCORD_VAR).is_some_and(|dir| !dir.is_empty());
      if first && !named {
         let chosen = set_up(local, home, asked)?;
         return Ok(chosen.map(|(app, replace)| Start { app, first, replace }));
      }
      let Some(app) = discord_app(local, home, asked_app, installing, asked)? else {
         return Ok(None);
      };
      let others = if installing { Others::find(local) } else { Others::default() };
      let mut replace = false;
      if first && !others.is_empty() || !others.equicord.is_empty() {
         let title = others.names();
         let sunbird = if others.sunbird.is_some() {
            " Your Sunbird plugins, themes and settings are kept."
         } else {
            ""
         };
         let equicord = if others.equicord.is_empty() {
            ""
         } else {
            " Equicord 2 and Cindercord can't run together."
         };
         replace = ask(&format!(
            "Replace {title} with Cindercord?\n\nDiscord closes and any call ends.{sunbird}{equicord}"
         ));
         if !replace && !others.equicord.is_empty() {
            return Ok(None);
         }
      }
      Ok(Some(Start { app, first, replace }))
   }

   /// What became of a Discord that was already running.
   enum Open {
      /// None is left.
      Closed,
      /// It keeps running, with Cindercord in it.
      Modded,
      /// The user kept it running without Cindercord.
      Kept,
   }

   /// Closes the running `exe`, asking first unless `agreed`. A second Discord
   /// hands off to the running one and exits, so Cindercord would never run in
   /// the Discord the user sees.
   fn close_running(exe: &Path, dll: &Path, no_runtime: bool, agreed: bool) -> misstep::Result<Open> {
      let open = running(exe, false);
      if !open.is_empty() {
         let with_cindercord = open.iter().any(|&(_, pid)| has_module(pid, dll));
         let restart = if agreed {
            // The question before the install said so.
            true
         } else if no_runtime {
            ask(
               "Discord is already running.\n\nRestart it in Cindercord's safe mode, without \
                plugins? A call you are in will end.",
            )
         } else {
            !with_cindercord
               && ask(
                  "Discord is already running without Cindercord.\n\nRestart it with Cindercord? \
                   A call you are in will end.",
               )
         };
         finish_processes(open, restart)?;
         return Ok(match (restart, with_cindercord) {
            (true, _) => Open::Closed,
            (false, true) => Open::Modded,
            (false, false) => Open::Kept,
         });
      }
      Ok(Open::Closed)
   }

   pub fn run() -> misstep::Result<()> {
      let local = env::var_os("LOCALAPPDATA")
         .filter(|dir| !dir.is_empty())
         .map(PathBuf::from)
         .context("Windows didn't say where your AppData folder is (LOCALAPPDATA is unset).")?;
      let home = local.join(PRODUCT);
      let (self_updated, channel_var) = take_env();
      let agreed = env::var_os(REPLACE_VAR).is_some();
      // SAFETY: the launcher is single-threaded.
      unsafe { env::remove_var(REPLACE_VAR) };
      let mut args: Vec<OsString> = env::args_os().skip(1).collect();
      QUIET.store(take_quiet(&mut args), Ordering::Relaxed);
      let launch_args = parse_args(args.into_iter())?;
      if let Some(pid) = launch_args.pid {
         wait_for_exit(pid, Duration::from_secs(15))
            .context("Cindercord couldn't wait for Discord to close. Quit Discord and try again.")?;
      }
      let _lock = LaunchLock::acquire()?;
      let asked = launch_args
         .channel
         .or_else(|| channel_var.as_deref().and_then(Channel::parse));
      if launch_args.uninstall {
         return uninstall(&local, &home, launch_args.app.as_deref());
      }
      if launch_args.install_discord {
         return reinstall_discord(&local, &home, asked);
      }
      let explicit = launch_args.dll;
      let args = launch_args.forwarded;
      let no_runtime = launch_args.no_runtime;
      let Some(Start { app, first, replace }) =
         choose(&local, &home, explicit.is_some(), launch_args.app, asked)?
      else {
         return Ok(());
      };
      let replace = replace || agreed;
      let exe = phoenix_exe(&app)?;
      let launcher = if explicit.is_some() {
         env::current_exe()?
      } else {
         home.join(LAUNCHER)
      };
      if replace {
         // A newer launcher that takes over from this one finishes the job.
         // SAFETY: the launcher is single-threaded.
         unsafe { env::set_var(REPLACE_VAR, "1") };
      }
      let dll = if let Some(path) = &explicit {
         PathBuf::from(path)
      } else if let Some(dll) = install(&local, &home, &app, self_updated, asked)? {
         dll
      } else {
         return Ok(());
      };
      let dll = dll
         .canonicalize()
         .context("Cindercord couldn't find its phoenix.dll. Open Cindercord again to download it.")?;
      if replace {
         // SAFETY: the launcher is single-threaded.
         unsafe { env::remove_var(REPLACE_VAR) };
         replace_others(&local, &home, &app)?;
      }
      if quiet() {
         return Ok(());
      }

      match close_running(&exe, &dll, no_runtime, first)? {
         Open::Closed => {},
         Open::Modded => {
            // Brings it forward.
            Command::new(&exe).args(&args).current_dir(&app).spawn()?;
            return Ok(());
         },
         Open::Kept => return Ok(()),
      }

      if let Err(err) = crate::discord::apply(&home, &app) {
         alert(&format!("{err:#}"));
      }
      // An update may have renamed the executable.
      let exe = crate::discord::client(&app).unwrap_or(exe);
      set_restart_env(&launcher, explicit.as_ref().map(|_| dll.as_path()), no_runtime);
      launch(&exe, &app, &dll, &args).context(
         "Cindercord couldn't start Discord. If an antivirus blocked it, allow Cindercord and \
          open it again.",
      )
   }

   /// `--install-discord`: installs the build the user picks in place of the
   /// official installer's Discord, without starting it.
   fn reinstall_discord(local: &Path, home: &Path, asked: Option<Channel>) -> misstep::Result<()> {
      let app = default_app(local);
      if let Some(version) = install_discord(local, home, channel(local, &app, asked)?)? {
         inform(&format!(
            "Discord {version} is installed in {}.",
            app.display()
         ));
      }
      Ok(())
   }

   /// Installs the Discord Phoenix build the user picks into the official
   /// installer's folder, in place of any there, and saves it as the one to
   /// start. Discord's data beside it stays. The installed version, `None`
   /// when the user canceled.
   fn install_discord(
      local: &Path,
      home: &Path,
      channel: Channel,
   ) -> misstep::Result<Option<String>> {
      let app = default_app(local);
      let current = crate::discord::phoenix(&app);
      let installed = current.as_deref().and_then(crate::discord::version);
      let pins = site()
         .ok()
         .map(|root| format!("{}/discord.json", channel.base(&root)));
      let builds = crate::install::builds(pins.as_deref(), PLATFORM);
      let Some(first) = builds.first() else {
         misstep::bail!(
            "Cindercord couldn't list Discord's builds, so Discord wasn't installed.\n\nCheck your \
             internet connection, then open Cindercord again."
         );
      };
      let labels: Vec<String> = builds
         .iter()
         .map(|build| build_label(build, installed.as_deref()))
         .collect();
      let content = current.as_ref().map_or_else(
         || {
            format!(
               "Discord Phoenix isn't installed. Cindercord downloads the build you pick from \
                Discord's servers into {}.",
               app.display()
            )
         },
         |_| {
            format!(
               "This closes {} and replaces it in {}. Any call will end. Your login and settings stay.",
               installed.as_ref().map_or_else(|| "Discord".to_owned(), |v| format!("Discord {v}")),
               app.display()
            )
         },
      );
      let picked = match command_links("Which Discord should Cindercord install?", &content, &labels) {
         Choice::Picked(index) => index,
         Choice::Declined => return Ok(None),
         Choice::NoDialog => {
            let version = &first.package.version;
            if !ask(&format!("{content}\n\nInstall Discord {version}?")) {
               return Ok(None);
            }
            0
         },
      };
      let mut package = &builds[picked].package;
      if matches!(first.source, crate::install::Source::Pinned)
         && builds[picked].unsupported
      {
         match offer_pin(
            &package.version,
            &first.package.version,
            "Install",
            &content,
         ) {
            Choice::Picked(0) => package = &first.package,
            Choice::Picked(_) => {},
            _ => return Ok(None),
         }
      }
      if !place_discord(home, &app, package, current.as_deref())? {
         return Ok(None);
      }
      save_app(home, &app);
      Ok(Some(package.version.clone()))
   }

   fn place_discord(
      home: &Path,
      app: &Path,
      package: &Package,
      current: Option<&Path>,
   ) -> misstep::Result<bool> {
      if current.is_none() && app.exists() && fs::read_dir(app)?.next().is_some() {
         misstep::bail!(
            "Cindercord couldn't identify the app in {}, so it won't replace it.",
            app.display()
         );
      }
      let version = &package.version;
      let work = app.with_file_name("app.sunbird-install");
      let staged = progress(
         &format!("Installing Discord {version}"),
         "Asking Discord's servers for the package...",
         |progress| crate::install::stage(package, &work, progress),
      );
      let placed = match staged {
         None => Ok(false),
         Some(Err(err)) => {
            Err(err.context(format!(
               "Cindercord couldn't download Discord {version}.\n\nCheck your internet connection, \
                then open Cindercord again."
            )))
         },
         Some(Ok(staged)) => {
            (|| -> misstep::Result<bool> {
               if let Some(exe) = current {
                  finish_processes(running(exe, true), true)?;
               }
               crate::install::replace(&staged, app, &work.join("old")).with_context(|| {
                  format!(
                     "Cindercord couldn't put Discord {version} in {}. Quit Discord, then try again.",
                     app.display()
                  )
               })?;
               Ok(true)
            })()
         },
      };
      let _ = fs::remove_dir_all(&work);
      if !placed? {
         return Ok(false);
      }
      // What Cindercord staged for the Discord this replaced.
      let _ = fs::remove_dir_all(home.join("discord"));
      if current.is_none() {
         let _ = fs::create_dir_all(home)
            .and_then(|()| fs::write(home.join(PLACED_FILE), &package.version));
      }
      if current.is_some() && let Err(err) = crate::discord::carry_login() {
         alert(&format!("{err:#}"));
      }
      Ok(true)
   }

   /// A command link for `build`: its version, then why it is offered.
   fn build_label(build: &crate::install::Build, installed: Option<&str>) -> String {
      let version = &build.package.version;
      let (mut title, note) = match build.source {
         crate::install::Source::Pinned => {
            let size = build.package.size.map_or_else(String::new, |size| {
               format!(", a {} MB download", size >> 20)
            });
            (
               format!("Discord {version} (recommended)"),
               format!("The build Cindercord is tested with{size}"),
            )
         },
         crate::install::Source::Latest(channel) => {
            (
               format!("Discord {version}"),
               format!("The newest build on Discord's {channel} channel"),
            )
         },
      };
      if installed == Some(version.as_str()) {
         title.push_str(", installed");
      }
      format!("{title}\n{note}")
   }

   /// Phoenix's executable in `app`, or why there is none.
   fn phoenix_exe(app: &Path) -> misstep::Result<PathBuf> {
      if let Some(exe) = crate::discord::phoenix(app) {
         return Ok(exe);
      }
      if crate::discord::client(app).is_some() {
         misstep::bail!(
            "{} holds the Electron Discord app. Cindercord runs on Discord Phoenix only.",
            app.display()
         );
      }
      misstep::bail!(
         "Discord Phoenix is not installed in {}. Install it first, then open Cindercord again.",
         app.display()
      );
   }

   fn set_restart_env(launcher: &Path, explicit_dll: Option<&Path>, no_runtime: bool) {
      let mut restart_args = Vec::new();
      if no_runtime {
         restart_args.extend("--no-runtime ".encode_utf16());
      }
      if let Some(dll) = explicit_dll {
         append_quoted(&mut restart_args, dll.as_os_str());
         restart_args.push(u16::from(b' '));
      }
      restart_args.extend("--".encode_utf16());
      // SAFETY: the launcher is single-threaded. Discord and its restart helper
      // inherit these settings with the rest of the environment.
      unsafe {
         env::set_var("SUNBIRD_RESTART_EXE", launcher);
         env::set_var("SUNBIRD_RESTART_ARGS", OsString::from_wide(&restart_args));
         if no_runtime {
            env::set_var("SUNBIRD_GATE_ONLY", "1");
         } else {
            env::remove_var("SUNBIRD_GATE_ONLY");
         }
      }
   }

   fn launch(
      exe: &Path,
      app: &Path,
      dll: &Path,
      args: &[OsString],
   ) -> misstep::Result<()> {
      let mut command = Vec::new();
      append_quoted(&mut command, exe.as_os_str());
      for arg in args {
         command.push(u16::from(b' '));
         append_quoted(&mut command, arg);
      }
      command.push(0);

      // STARTUPINFOW is 104 bytes on x64 and only `cb` must be set.
      let mut startup = [0u64; 13];
      startup[0] = 104;
      let mut info = ProcessInformation {
         process:    ptr::null_mut(),
         thread:     ptr::null_mut(),
         process_id: 0,
         thread_id:  0,
      };
      // SAFETY: every pointer is valid for the call and the strings are
      // NUL-terminated.
      check(unsafe {
         CreateProcessW(
            wide(exe).as_ptr(),
            command.as_mut_ptr(),
            ptr::null(),
            ptr::null(),
            0,
            CREATE_SUSPENDED,
            ptr::null(),
            wide(app).as_ptr(),
            startup.as_ptr().cast(),
            &raw mut info,
         ) != 0
      })?;

      let started = queue_load(&info, &wide(dll)).and_then(|()| {
         // SAFETY: `info.thread` is the child's suspended main thread.
         check(unsafe { ResumeThread(info.thread) } != u32::MAX)
      });
      let cleanup = started.is_err().then(|| stop_process(info.process, 1));
      // SAFETY: both handles came from CreateProcessW and are closed once.
      unsafe {
         CloseHandle(info.thread);
         CloseHandle(info.process);
      }
      if let (Err(start), Some(Err(stop))) = (&started, cleanup) {
         misstep::bail!("Starting Discord failed ({start}) and it couldn't be closed ({stop}).");
      }
      started?;
      println!(
         "started Discord (pid {}) with {}",
         info.process_id,
         dll.display()
      );
      Ok(())
   }

   /// Copies `dll` into the child and queues `LoadLibraryW` on its main
   /// thread. kernel32 sits at the same address in every process of a boot.
   fn queue_load(info: &ProcessInformation, dll: &[u16]) -> io::Result<()> {
      let size = size_of_val(dll);
      // SAFETY: `info.process` is a live process handle with full access.
      let remote = unsafe {
         VirtualAllocEx(
            info.process,
            ptr::null(),
            size,
            MEM_COMMIT_RESERVE,
            PAGE_READWRITE,
         )
      };
      check(!remote.is_null())?;
      // SAFETY: `remote` holds `size` bytes and `dll` is `size` bytes long.
      check(unsafe {
         WriteProcessMemory(
            info.process,
            remote,
            dll.as_ptr().cast(),
            size,
            ptr::null_mut(),
         ) != 0
      })?;
      // SAFETY: kernel32 is always loaded and the names are NUL-terminated.
      let load = unsafe {
         GetProcAddress(
            GetModuleHandleW(wide("kernel32.dll").as_ptr()),
            c"LoadLibraryW".as_ptr().cast(),
         )
      };
      check(!load.is_null())?;
      // SAFETY: LoadLibraryW takes one pointer argument, as an APC does.
      check(unsafe { QueueUserAPC(load, info.thread, remote as usize) } != 0)
   }

   /// Copies this launcher into `home`, adds its shortcuts once, and brings
   /// the launcher and `phoenix.dll` up to the latest release. A failed or
   /// missing release keeps what is already there, so Cindercord still starts
   /// offline. `None` when a newer launcher took over the start. A loader from
   /// another channel than the one `asked` or saved is replaced even with
   /// updates off, and a Discord build in `app` the newest loader no longer
   /// runs on gets the one the release it last ran on shipped. One older than
   /// the channel's pin keeps a loader that downloads that pin until it is
   /// staged.
   fn install(
      local: &Path,
      home: &Path,
      app: &Path,
      self_updated: bool,
      asked: Option<Channel>,
   ) -> misstep::Result<Option<PathBuf>> {
      let channel = channel(local, app, asked)?;
      fs::create_dir_all(home)?;
      let launcher = home.join(LAUNCHER);
      // What the last self-update moved aside, once that launcher exited.
      if launcher.is_file() {
         let _ = fs::remove_file(home.join(format!("{LAUNCHER}.old")));
      }
      let me = env::current_exe()?;
      let copied = !same_file(&me, &launcher);
      if copied {
         let fresh = home.join(format!("{LAUNCHER}.new"));
         let installed = fs::copy(&me, &fresh).and_then(|_| replace(&launcher, &fresh));
         if let Err(err) = installed {
            let _ = fs::remove_file(&fresh);
            misstep::bail!(
               "Cindercord couldn't install itself into {}: {err}",
               home.display()
            );
         }
         // Missing shortcuts never stop Discord from starting, and a shortcut
         // the user deleted stays deleted until they run the installer again.
         let _ = crate::shortcuts::add(app, &launcher);
      }
      register(home, &launcher);
      // Discord's own shortcuts start it at the access gate while this fails.
      // Routed shortcuts start the saved install, so only its are routed.
      if saved_app(home).as_deref() == Some(app) {
         let _ = crate::shortcuts::route(app, &launcher);
      }
      let dll = home.join("phoenix.dll");
      let auto = auto_update(local, app);
      let installed = fs::read_to_string(home.join("version.txt")).unwrap_or_default();
      // A missing stamp names no channel, so the DLL beside it is replaced.
      let switching =
         installed.trim().is_empty() || Channel::of_version(installed.trim()) != channel;
      // A missing DLL is always downloaded, whatever the setting says.
      if dll.is_file() && !auto && !switching {
         return Ok(Some(dll));
      }
      let fetched = site().and_then(|root| {
         let site = channel.base(&root);
         let listed = crate::http::text(&format!("{site}/{MANIFEST}"), Duration::from_secs(10))?
            .map(|text| Manifest::parse(&text).map(|manifest| (text, manifest)))
            .transpose()?;
         Ok((root, site, listed))
      });
      // Returned straight away, never through `updated`: the download-failure
      // headline below would blame the user's connection for a release that
      // doesn't exist yet.
      if matches!(fetched, Ok((_, _, None))) && !dll.is_file() {
         misstep::bail!(
            "Cindercord has no release to download yet, so Discord wasn't started.\n\nThere is no \
             phoenix.dll on this PC and the release page has none either. Try again once a \
             Cindercord release is out."
         );
      }
      let updated = match fetched {
         Ok((root, site, Some((text, manifest)))) => {
            // A failed self-update never stops Discord from starting with this
            // launcher.
            if auto && !self_updated && self_update(&site, &launcher, &manifest).unwrap_or(false) {
               return Ok(None);
            }
            let build = crate::discord::effective(home, app);
            let mapped = build
               .as_deref()
               .and_then(|build| crate::loaders::mapped(&text, build, PLATFORM));
            if let Some(old) = mapped {
               old_loader(&root, old.release, old.version)
                  .and_then(|source| update(&source, home, &dll))
            } else {
               let version = manifest.loader.trim();
               if !switching
                  && installed.trim() != version
                  && fetches_discord(&dll)
                  && let Some(pin) = waiting_for(&site, build.as_deref())
               {
                  println!("keeping {} until Discord {pin} is staged", installed.trim());
                  Ok(())
               } else {
                  manifest.expected(LOADER_ASSET).and_then(|expected| {
                     let source = Source {
                        url: format!("{site}/{LOADER_ASSET}"),
                        version: version.to_owned(),
                        expected,
                     };
                     update(&source, home, &dll)
                  })
               }
            }
         },
         Ok((_, _, None)) => Ok(()),
         Err(err) => Err(err),
      };
      match updated {
         Err(err) if !dll.is_file() => {
            Err(err.context(
               "Cindercord couldn't download its files, so Discord wasn't started.\n\nCheck your \
                internet connection, then open Cindercord again. A Wi-Fi sign-in page or an \
                antivirus can also block the download.",
            ))
         },
         _ => Ok(Some(dll)),
      }
   }

   /// Where the release tagged `release` keeps its `latest.json` and assets.
   /// A test site keeps old releases' loaders under `loaders/<release>/`.
   fn release_base(root: &str, release: &str) -> String {
      if root == FEED {
         format!("{REPO}/releases/download/{release}")
      } else {
         format!("{root}/loaders/{release}")
      }
   }

   /// The loader `release` shipped, for a Discord build the newest loader no
   /// longer runs on. Checked against that release's own `latest.json`, so
   /// it needs the same SHA-256 and size as any other download.
   fn old_loader(root: &str, release: &str, version: &str) -> misstep::Result<Source> {
      let base = release_base(root, release);
      let text = crate::http::text(&format!("{base}/{MANIFEST}"), Duration::from_secs(10))?
         .with_context(|| format!("release {release} has no {MANIFEST}"))?;
      let manifest = Manifest::parse(&text)?;
      if manifest.loader.trim() != version {
         misstep::bail!(
            "release {release} ships loader {}, not the {version} latest.json maps to it",
            manifest.loader.trim()
         );
      }
      Ok(Source {
         url:      format!("{base}/{LOADER_ASSET}"),
         version:  version.to_owned(),
         expected: manifest.expected(LOADER_ASSET)?,
      })
   }

   /// The Discord build `site`'s newest loader is released with, when
   /// `build`, the one this start runs, is older. Cindercord downloads that
   /// build in the background (`runtime-desktop/src/discord_update.rs`), and
   /// the start that installs it brings the loader too, so a new loader never
   /// runs on the Discord its release replaced. `None` offline or without a
   /// pin, which takes the newest loader as before.
   fn waiting_for(site: &str, build: Option<&str>) -> Option<String> {
      let build = build?;
      let pins = crate::http::text(&format!("{site}/discord.json"), Duration::from_secs(10))
         .ok()
         .flatten()?;
      let pin = crate::loaders::pinned(&pins, PLATFORM)?;
      crate::loaders::older(build, pin).then(|| pin.to_owned())
   }

   /// Whether `dll` is a loader that downloads the pinned Discord by itself
   /// (`runtime-desktop/src/discord_update.rs`), and so may be kept until it
   /// has. An older one asks only once, so keeping it after that answer would
   /// never update Cindercord again.
   fn fetches_discord(dll: &Path) -> bool {
      const MARK: &[u8] = b"sunbird-fetches-discord;";
      fs::read(dll).is_ok_and(|bytes| bytes.windows(MARK.len()).any(|window| window == MARK))
   }

   /// Writes `url` to `dest` under a progress dialog headed `label`, trying
   /// up to `attempts` times with a growing pause between them.
   fn download(url: &str, dest: &Path, label: &str, attempts: u64) -> misstep::Result<()> {
      progress(label, "Connecting to the download server...", |state| {
         let once = || {
            crate::http::download(
               url,
               dest,
               Duration::from_secs(60),
               &state.cancel,
               |received, total| {
                  state.downloading("", received, total);
                  Ok(())
               },
            )
         };
         let mut downloaded = once();
         for attempt in 1..attempts {
            if downloaded.is_ok() || state.canceled() {
               break;
            }
            state.show(
               format!("Trying again ({} of {attempts})...", attempt + 1),
               0,
            );
            thread::sleep(Duration::from_secs(attempt * 2));
            downloaded = once();
         }
         downloaded
      })
      .unwrap_or_else(|| misstep::bail!("canceled"))
   }

   /// Replaces `launcher` with the release's when it differs from what
   /// `latest.json` lists, and starts the new one with this one's arguments.
   /// True once it runs.
   fn self_update(site: &str, launcher: &Path, manifest: &Manifest) -> misstep::Result<bool> {
      let expected = manifest.expected(LAUNCHER_ASSET)?;
      if expected.matches(&fs::read(launcher)?) {
         return Ok(false);
      }
      let fresh = launcher.with_file_name(format!("{LAUNCHER}.{}.new", std::process::id()));
      let url = format!("{site}/{LAUNCHER_ASSET}");
      let installed = download(&url, &fresh, "Downloading the Cindercord update", 1).and_then(|()| {
         if let Err(why) = is_launcher(&fs::read(&fresh)?, &expected) {
            misstep::bail!("the downloaded {LAUNCHER} is not the one latest.json lists: {why}");
         }
         Ok(replace(launcher, &fresh)?)
      });
      if installed.is_err() {
         let _ = fs::remove_file(&fresh);
      }
      installed?;
      Command::new(launcher)
         .args(env::args_os().skip(1))
         .env(SELF_UPDATED, "1")
         .spawn()?;
      Ok(true)
   }

   /// Whether `bytes` are a PE image matching `expected`.
   fn is_launcher(bytes: &[u8], expected: &Expected) -> Result<(), String> {
      if !bytes.starts_with(b"MZ") {
         return Err("it is not a Windows program".to_owned());
      }
      expected.check(bytes)
   }

   /// Puts `fresh` in place of `dest`. Windows lets a running launcher or a
   /// mapped DLL be renamed but not overwritten, so `dest` moves aside to
   /// `.old`, and back when `fresh` can't take its place.
   fn replace(dest: &Path, fresh: &Path) -> io::Result<()> {
      let mut old = dest.as_os_str().to_owned();
      old.push(".old");
      let old = PathBuf::from(old);
      if dest.is_file() {
         fs::rename(dest, &old)?;
      }
      if let Err(err) = fs::rename(fresh, dest) {
         if old.is_file() && !dest.try_exists()? {
            fs::rename(&old, dest)?;
         }
         return Err(err);
      }
      // Fails while the old copy still runs; the next start removes it.
      let _ = fs::remove_file(&old);
      Ok(())
   }

   /// Whether `launcher.conf`, which Cindercord's settings write into its home
   /// (`crates/runtime-desktop/src/config.rs`), leaves updates on.
   fn auto_update(local: &Path, app: &Path) -> bool {
      fs::read_to_string(conf_path(local, app)).map_or(true, |text| auto_update_in(&text))
   }

   fn auto_update_in(conf: &str) -> bool {
      conf
         .lines()
         .rev()
         .find_map(|line| {
            let (key, value) = line.split_once('=')?;
            if key.trim() == "auto_update" {
               value.trim().parse().ok()
            } else {
               None
            }
         })
         .unwrap_or(true)
   }

   fn same_file(a: &Path, b: &Path) -> bool {
      a.canonicalize()
         .ok()
         .zip(b.canonicalize().ok())
         .is_some_and(|(a, b)| a == b)
   }

   /// The loader this start wants: the release's newest, or the one an older
   /// release shipped for a Discord build the newest no longer runs on.
   struct Source {
      url:      String,
      version:  String,
      expected: Expected,
   }

   /// Downloads `phoenix.dll` unless the one here already is the wanted one:
   /// its version recorded beside it, and its SHA-256 and size. A running
   /// Discord keeps the old DLL mapped, which Windows lets us rename but not
   /// overwrite.
   fn update(source: &Source, home: &Path, dll: &Path) -> misstep::Result<()> {
      let version = source.version.trim();
      let expected = &source.expected;
      let stamp = home.join("version.txt");
      if fs::read_to_string(&stamp).is_ok_and(|have| have.trim() == version)
         && fs::read(dll).is_ok_and(|bytes| expected.matches(&bytes))
      {
         return Ok(());
      }
      // Per process, so a second launch mid-download writes its own file.
      let fresh = home.join(format!("phoenix.dll.{}.new", std::process::id()));
      // Discord waits on this download. With a DLL to fall back on, a slow one
      // gives up sooner; a first install has nothing else, so it keeps trying.
      let attempts = if dll.is_file() { 1 } else { 3 };
      if let Err(err) = download(&source.url, &fresh, "Downloading phoenix.dll", attempts) {
         let _ = fs::remove_file(&fresh);
         return Err(err);
      }
      // A captive portal, a wrong deploy or a cut-off transfer still writes
      // its body here, and Discord then can't load it and shows the access
      // gate with no error.
      let checked = fs::read(&fresh)
         .map_err(|err| err.to_string())
         .and_then(|bytes| is_loader(&bytes, expected));
      if let Err(why) = checked {
         let _ = fs::remove_file(&fresh);
         misstep::bail!("the downloaded phoenix.dll is not the one latest.json lists: {why}");
      }
      place(dll, &fresh, &stamp, version)
   }

   /// Swaps the checked download in and records its version. `update` trusts
   /// `version.txt`, so the old one goes before the swap: a start that finds
   /// no stamp downloads again, while a stamp left beside a DLL it was not
   /// written for would pass for that DLL's version.
   fn place(dll: &Path, fresh: &Path, stamp: &Path, version: &str) -> misstep::Result<()> {
      if let Err(err) = fs::remove_file(stamp)
         && err.kind() != io::ErrorKind::NotFound
      {
         let _ = fs::remove_file(fresh);
         return Err(err.into());
      }
      if let Err(install) = replace(dll, fresh) {
         // A failed swap must not leave Cindercord without a DLL: the one moved
         // aside went back into place, and this launch carries on with it.
         let _ = fs::remove_file(fresh);
         if dll.is_file() {
            return Ok(());
         }
         misstep::bail!("installing phoenix.dll failed: {install}");
      }
      fs::write(stamp, version)?;
      Ok(())
   }

   /// Whether `bytes` are a PE image matching `expected`, carrying the version
   /// marker every loader is built with (`crates/runtime/src/update.rs`).
   fn is_loader(bytes: &[u8], expected: &Expected) -> Result<(), String> {
      is_launcher(bytes, expected)?;
      if !bytes
         .windows(16)
         .any(|window| window == b"phoenix-version:")
      {
         return Err("it carries no phoenix-version marker".to_owned());
      }
      Ok(())
   }

   /// Lists Cindercord under Windows' Installed apps, whose Uninstall button
   /// runs `launcher`.
   fn register(home: &Path, launcher: &Path) {
      let launcher = launcher.display();
      for (name, text) in [
         ("DisplayName", PRODUCT.to_owned()),
         ("DisplayIcon", launcher.to_string()),
         ("DisplayVersion", env!("CARGO_PKG_VERSION").to_owned()),
         ("Publisher", PRODUCT.to_owned()),
         ("InstallLocation", home.display().to_string()),
         ("URLInfoAbout", REPO.to_owned()),
         ("UninstallString", format!("\"{launcher}\" --uninstall")),
         ("QuietUninstallString", format!("\"{launcher}\" --quiet --uninstall")),
      ] {
         registry::write(registry::UNINSTALL_KEY, Some(name), &text);
      }
      for name in ["NoModify", "NoRepair"] {
         registry::write_number(registry::UNINSTALL_KEY, name, 1);
      }
   }

   /// Whether the PC has the Discord app that isn't Phoenix's own installer's.
   fn has_other_discord(local: &Path) -> bool {
      ["Discord", "DiscordPTB", "DiscordCanary"]
         .iter()
         .any(|name| local.join(name).join("Update.exe").is_file())
   }

   /// `--uninstall`: asks, then removes the shortcuts, the autostart and
   /// Installed apps entries, the `discord://` link the runtime pointed at the
   /// launcher, and `home`, and Cindercord's settings when asked to. Discord's
   /// shortcuts and links go back to the install `asked` names, else the saved
   /// one, else the official installer's. A Discord Phoenix Cindercord itself
   /// downloaded goes too when there is another Discord to go back to.
   fn uninstall(local: &Path, home: &Path, asked: Option<&Path>) -> misstep::Result<()> {
      let launcher = home.join(LAUNCHER);
      let app = asked
         .and_then(crate::discord::app_in)
         .or_else(|| saved_app(home))
         .unwrap_or_else(|| default_app(local));
      let placed = home.join(PLACED_FILE).is_file();
      let taken = (placed && has_other_discord(local)).then(|| default_app(local));
      let content = format!(
         "Discord closes and any call ends. {}",
         if taken.is_some() {
            "The Discord Phoenix that Cindercord downloaded is removed too. Your normal Discord app \
             stays as it is."
         } else {
            "Discord itself stays installed."
         }
      );
      let everything = match command_links("Uninstall Cindercord?", &content, &[
         "Uninstall Cindercord\nKeeps your plugins, themes and settings in case you come back"
            .to_owned(),
         "Uninstall and delete everything\nYour Cindercord plugins, themes and settings are gone \
          for good"
            .to_owned(),
      ]) {
         Choice::Picked(index) => index == 1,
         Choice::NoDialog if ask(&format!("Uninstall Cindercord?\n\n{content}")) => false,
         _ => return Ok(()),
      };
      close_discord(&app)?;
      let mut left = Vec::new();
      let mut clear = |dir: &Path| {
         if remove_folder(dir).is_err() {
            left.push(dir.display().to_string());
         }
      };
      if everything {
         let mut apps = crate::discord::installs(local);
         apps.extend([app.clone(), default_app(local)]);
         for app in &apps {
            clear(&crate::discord::data_dir(local, app).join("cindercord"));
         }
      }
      if let Some(taken) = &taken {
         close_discord(taken)?;
         clear(taken);
      }
      let discord = crate::discord::client(&app);
      let shortcuts = crate::shortcuts::remove(&launcher, discord.as_deref());
      if placed && let Some(exe) = &discord {
         let _ = crate::shortcuts::add_discord(exe);
      }
      registry::remove(registry::RUN_KEY, Some(PRODUCT));
      registry::remove_key(registry::UNINSTALL_KEY);
      release_links(&app, &launcher);
      if env::current_exe().is_ok_and(|me| same_file(&me, &launcher)) {
         // Windows lets a running program be moved but not deleted.
         let aside = env::temp_dir().join(format!("{PRODUCT}-{}.old", std::process::id()));
         let _ = fs::rename(&launcher, aside);
      }
      clear(home);
      if shortcuts.is_err() {
         left.push("The Cindercord shortcuts in the Start Menu and on the Desktop".to_owned());
      }
      if !left.is_empty() {
         alert(&format!(
            "Cindercord is uninstalled, but some files are still in use.\n\nRestart your PC, then \
             delete:\n{}",
            left.join("\n")
         ));
      } else if everything {
         inform("Cindercord is uninstalled.\n\nIts plugins, themes and settings are deleted too.");
      } else {
         inform(
            "Cindercord is uninstalled.\n\nYour plugins, themes and settings are kept for if you \
             install it again.",
         );
      }
      Ok(())
   }

   /// Hands `discord://` links back to Discord when they open `launcher`.
   /// Without a Discord to point them at, the command is removed, and
   /// Discord registers itself again on its next start.
   fn release_links(app: &Path, launcher: &Path) {
      let Some(current) = registry::read(registry::LINK_KEY, None) else {
         return;
      };
      let ours = launcher.as_os_str().to_string_lossy().to_lowercase();
      if !current.to_lowercase().contains(&ours) {
         return;
      }
      let discord = crate::discord::phoenix(app).or_else(|| crate::discord::client(app));
      if let Some(command) = discord.and_then(|exe| restored_link(&current, launcher, &exe)) {
         registry::write(registry::LINK_KEY, None, &command);
      } else {
         registry::remove(registry::LINK_KEY, None);
      }
   }

   /// Discord's own link command from the one the runtime's link keeper
   /// writes (`crates/ui-desktop/src/windows.rs`), which runs `launcher` with
   /// `--` before Discord's arguments.
   fn restored_link(current: &str, launcher: &Path, discord: &Path) -> Option<String> {
      let prefix = format!("\"{}\" -- ", launcher.display());
      let head = current.get(..prefix.len())?;
      if !head.eq_ignore_ascii_case(&prefix) {
         return None;
      }
      Some(format!("\"{}\" {}", discord.display(), &current[prefix.len()..]))
   }

   #[cfg(test)]
   mod tests {
      use std::path::Path;

      #[test]
      fn quotes_windows_arguments_for_restart() {
         for (arg, quoted) in [
            ("", r#""""#),
            ("two words", r#""two words""#),
            (r"C:\a b\", r#""C:\a b\\""#),
            (r#"a\"b"#, r#""a\\\"b""#),
         ] {
            let mut command = Vec::new();
            super::append_quoted(&mut command, arg.as_ref());
            assert_eq!(String::from_utf16(&command).unwrap(), quoted);
         }
      }

      #[test]
      fn takes_quiet_from_its_own_arguments_only() {
         let mut args = ["--uninstall", "--quiet", "--", "--quiet"].map(Into::into).to_vec();
         assert!(super::take_quiet(&mut args));
         assert_eq!(args, ["--uninstall", "--", "--quiet"]);
         assert!(!super::take_quiet(&mut args));
      }

      #[test]
      fn moves_an_autostart_entry_to_the_new_launcher() {
         let (old, new) = (Path::new(r"C:\S\sunbird.exe"), Path::new(r"C:\C\Cindercord.exe"));
         assert_eq!(
            super::moved_command(r#""c:\s\Sunbird.exe" -- --start-minimized"#, old, new).as_deref(),
            Some(r#""C:\C\Cindercord.exe" -- --start-minimized"#)
         );
         assert_eq!(super::moved_command(r#""C:\other.exe""#, old, new), None);
         assert_eq!(super::moved_command("", old, new), None);
      }

      #[test]
      fn asks_one_question_that_fits_what_is_installed() {
         let place = super::Plan::Place(super::Package {
            version: "2.0.1".to_owned(),
            url:     String::new(),
            sha256:  String::new(),
            size:    Some(5 << 20),
         });
         let (title, text, labels) = super::consent(&place, None, &super::Others::default());
         assert_eq!(title, "Install Cindercord?");
         assert!(text.contains("2.0.1, 5 MB") && text.contains("normal Discord app stays"));
         assert_eq!(labels.len(), 1);

         let mut others = super::Others {
            sunbird: Some("S".into()),
            ..super::Others::default()
         };
         let (title, text, labels) = super::consent(&place, Some("2.0.0"), &others);
         assert_eq!(title, "Replace Sunbird with Cindercord?");
         assert!(text.contains("replaces Discord Phoenix 2.0.0 with 2.0.1"));
         assert_eq!(labels.len(), 2);

         others.equicord.push("E".into());
         let (title, text, labels) =
            super::consent(&super::Plan::Use("D".into()), Some("2.0.1"), &others);
         assert_eq!(title, "Replace Sunbird and Equicord 2 with Cindercord?");
         assert!(text.contains("already on this PC") && text.contains("can't run together"));
         assert_eq!(labels.len(), 1);
      }

      #[test]
      fn keeps_data_beside_the_discord_it_runs_in() {
         let local = std::env::temp_dir().join(format!("cc-conf-{}", std::process::id()));
         let channel = local.join("DiscordPTB");
         std::fs::create_dir_all(channel.join("phoenix-2.0.101304")).unwrap();
         std::fs::write(channel.join("Update.exe"), b"").unwrap();
         assert_eq!(
            super::conf_path(&local, &channel.join("phoenix-2.0.101304")),
            channel.join(r"phoenix\cindercord\launcher.conf"),
         );
         assert_eq!(
            super::conf_path(&local, &local.join(r"DiscordPhoenix\app")),
            local.join(r"DiscordPhoenix\cindercord\launcher.conf"),
         );
         std::fs::remove_dir_all(&local).unwrap();
      }

      #[test]
      fn tells_two_phoenix_dlls_apart() {
         let dir = std::env::temp_dir().join(format!("cc-has-module-{}", std::process::id()));
         let (ours, theirs) = (dir.join("Cindercord"), dir.join("Sunbird"));
         std::fs::create_dir_all(&ours).unwrap();
         std::fs::create_dir_all(&theirs).unwrap();
         std::fs::write(ours.join("phoenix.dll"), b"a").unwrap();
         std::fs::write(theirs.join("phoenix.dll"), b"b").unwrap();
         let canonical = ours.join("phoenix.dll").canonicalize().unwrap();
         let upper = std::path::PathBuf::from(ours.join("PHOENIX.DLL").to_string_lossy().to_uppercase());
         assert_eq!(super::comparable(&canonical), super::comparable(&upper));
         assert!(!super::comparable(&canonical).starts_with(r"\\?\"));
         assert_ne!(
            super::comparable(&canonical),
            super::comparable(&theirs.join("phoenix.dll"))
         );
         let _ = std::fs::remove_dir_all(&dir);
      }

      #[test]
      fn describes_errors_for_people() {
         use misstep::ResultExt as _;

         fn download() -> misstep::Result<()> {
            Err(std::io::Error::other("HTTP 404")).context("fetching latest.json")?;
            Ok(())
         }
         let err = download().context("Cindercord couldn't download its files.").unwrap_err();
         assert_eq!(
            super::describe(&err),
            "Cindercord couldn't download its files.\n\nDetails: fetching latest.json: HTTP 404"
         );
         let bare: misstep::Report = std::io::Error::other("no context").into();
         assert_eq!(super::describe(&bare), "no context");
      }

      fn listing(body: &[u8]) -> super::Expected {
         let sha = crate::manifest::to_hex(&crate::manifest::sha256(body).unwrap());
         let asset = super::LOADER_ASSET;
         super::Manifest::parse(&format!(
            r#"{{"loader": "1", "sha256": {{"{asset}": "{sha}"}}, "size": {{"{asset}": {}}}}}"#,
            body.len()
         ))
         .unwrap()
         .expected(asset)
         .unwrap()
      }

      #[test]
      fn checks_a_downloaded_launcher_and_loader() {
         let exe = b"MZ\x90\0rest";
         assert!(super::is_launcher(exe, &listing(exe)).is_ok());
         assert!(super::is_launcher(b"MZ\x90\0resT", &listing(exe)).is_err());
         assert!(super::is_launcher(b"<html>", &listing(b"<html>")).is_err());

         let dll = b"MZ\x90\0 phoenix-version:2026.12.05";
         assert!(super::is_loader(dll, &listing(dll)).is_ok());
         assert!(super::is_loader(exe, &listing(exe)).is_err());
         assert!(super::is_loader(&dll[..20], &listing(dll)).is_err());
      }

      #[test]
      fn hands_discord_links_back() {
         let launcher = std::path::Path::new(r"C:\Users\a\AppData\Local\Cindercord\Cindercord.exe");
         let discord =
            std::path::Path::new(r"C:\Users\a\AppData\Local\DiscordPhoenix\app\Discord.exe");
         let ours = format!("\"{}\" -- --url -- \"%1\"", launcher.display());
         assert_eq!(
            super::restored_link(&ours, launcher, discord).as_deref(),
            Some(r#""C:\Users\a\AppData\Local\DiscordPhoenix\app\Discord.exe" --url -- "%1""#)
         );
         let shouted = ours.to_uppercase();
         assert!(super::restored_link(&shouted, launcher, discord).is_some());
         assert_eq!(super::restored_link("\"x.exe\" --url", launcher, discord), None);
         assert_eq!(super::restored_link("", launcher, discord), None);
      }

      #[test]
      fn replaces_a_file_through_old() {
         let dir =
            std::env::temp_dir().join(format!("cindercord-replace-{}", std::process::id()));
         let _ = std::fs::remove_dir_all(&dir);
         std::fs::create_dir_all(&dir).unwrap();
         let dest = dir.join("Cindercord.exe");
         let fresh = dir.join("Cindercord.exe.1.new");
         std::fs::write(&dest, "old").unwrap();
         std::fs::write(&fresh, "new").unwrap();
         super::replace(&dest, &fresh).unwrap();
         assert_eq!(std::fs::read_to_string(&dest).unwrap(), "new");
         assert!(!fresh.exists() && !dir.join("Cindercord.exe.old").exists());
         // Without a fresh file it fails, and the current one goes back.
         assert!(super::replace(&dest, &fresh).is_err());
         assert_eq!(std::fs::read_to_string(&dest).unwrap(), "new");
         // The previous launch stopped after moving the original aside.
         std::fs::rename(&dest, dir.join("Cindercord.exe.old")).unwrap();
         assert!(super::replace(&dest, &fresh).is_err());
         assert_eq!(std::fs::read_to_string(&dest).unwrap(), "new");
         std::fs::remove_dir_all(&dir).unwrap();
      }

      #[test]
      fn keeps_the_stamp_with_its_dll() {
         let dir = std::env::temp_dir().join(format!("sunbird-place-{}", std::process::id()));
         let _ = std::fs::remove_dir_all(&dir);
         std::fs::create_dir_all(&dir).unwrap();
         let dll = dir.join("phoenix.dll");
         let fresh = dir.join("phoenix.dll.1.new");
         let stamp = dir.join("version.txt");
         let read = |path: &std::path::Path| std::fs::read_to_string(path).unwrap();
         std::fs::write(&dll, "old").unwrap();
         std::fs::write(&stamp, "1").unwrap();
         std::fs::write(&fresh, "new").unwrap();
         super::place(&dll, &fresh, &stamp, "2").unwrap();
         assert_eq!(read(&dll), "new");
         assert_eq!(read(&stamp), "2");
         // A failed swap keeps the DLL and drops its stamp.
         super::place(&dll, &fresh, &stamp, "3").unwrap();
         assert_eq!(read(&dll), "new");
         assert!(!stamp.exists());
         // A stamp that can't be cleared stops the swap.
         std::fs::create_dir(&stamp).unwrap();
         std::fs::write(stamp.join("kept"), "").unwrap();
         std::fs::write(&fresh, "newer").unwrap();
         assert!(super::place(&dll, &fresh, &stamp, "3").is_err());
         assert_eq!(read(&dll), "new");
         assert!(!fresh.exists());
         std::fs::remove_dir_all(&dir).unwrap();
      }

      #[test]
      fn reads_auto_update_from_launcher_conf() {
         assert!(super::auto_update_in(""));
         assert!(super::auto_update_in(
            "auto_update=false\nauto_update=true\nauto_update=?"
         ));
         assert!(!super::auto_update_in(
            "auto_update=true\nauto_update=false\nauto_update=?"
         ));
         assert!(super::auto_update_in("onboarded=true\nauto_update=true\n"));
         assert!(!super::auto_update_in(
            "onboarded=true\nauto_start=true\nauto_update=false\n"
         ));
         assert!(!super::auto_update_in("auto_update = false\r\n"));
      }

      #[test]
      fn reads_and_saves_the_channel() {
         use super::Channel;

         assert_eq!(Channel::from_conf(""), Channel::Stable);
         assert_eq!(
            Channel::from_conf("auto_update=true\r\nchannel = prerelease\r\n"),
            Channel::Prerelease
         );
         assert_eq!(Channel::from_conf("channel=nightly\n"), Channel::Stable);
         assert_eq!(
            super::with_channel("onboarded=true\nchannel=stable\n", Channel::Prerelease),
            "onboarded=true\nchannel=prerelease\n"
         );
         assert_eq!(Channel::Stable.base("https://a.test"), "https://a.test");
         assert_eq!(
            Channel::Prerelease.base("https://a.test"),
            "https://a.test/prerelease"
         );
         assert_eq!(
            Channel::Prerelease.base(super::FEED),
            "https://github.com/LostMorality/Cindercord/releases/download/prerelease"
         );
         assert_eq!(
            super::release_base(super::FEED, "v0.8.1"),
            "https://github.com/LostMorality/Cindercord/releases/download/v0.8.1"
         );
         assert_eq!(
            super::release_base("http://localhost:8000", "v0.8.1"),
            "http://localhost:8000/loaders/v0.8.1"
         );
         assert_eq!(
            Channel::of_version("2026.12.07.1200-abc1234-pre.3"),
            Channel::Prerelease
         );
         assert_eq!(
            Channel::of_version("2026.12.07.1200-abc1234"),
            Channel::Stable
         );
      }

      #[test]
      fn takes_launcher_options_in_any_order_before_discord_arguments() {
         use super::Channel;

         let parse = |list: &[&str]| super::parse_args(list.iter().map(std::ffi::OsString::from));
         let args = parse(&[
            "dev.dll",
            "--discord",
            r".\Discord Canary",
            "--no-runtime",
            "--wait-pid",
            "4242",
            "--channel",
            "prerelease",
            "--",
            "--uninstall",
            "x.dll",
         ])
         .unwrap();
         assert_eq!(args.dll.as_deref(), Some("dev.dll".as_ref()));
         assert_eq!(args.pid, Some(4242));
         assert_eq!(args.channel, Some(Channel::Prerelease));
         assert_eq!(
            args.app,
            Some(std::env::current_dir().unwrap().join("Discord Canary"))
         );
         assert!(args.no_runtime);
         assert!(!args.uninstall);
         assert_eq!(args.forwarded, ["--uninstall", "x.dll"]);
         assert!(
            parse(&["--uninstall", "--discord", r"C:\Canary"])
               .unwrap()
               .uninstall
         );
         assert_eq!(parse(&["--url", "--channel"]).unwrap().forwarded, [
            "--url",
            "--channel"
         ]);
         for flag in ["--wait-pid", "--channel", "--discord"] {
            assert!(parse(&[flag]).is_err());
            assert!(parse(&[flag, ""]).is_err());
         }
         assert!(parse(&["--wait-pid", "nope"]).is_err());
         assert!(parse(&["--channel", "beta"]).is_err());
         assert!(parse(&["--uninstall", "--install-discord"]).is_err());
      }

      #[test]
      fn saved_app_ignores_blank_and_normalizes_relative_entries() {
         let root = std::env::temp_dir().join(format!("sunbird-saved-{}", std::process::id()));
         let _ = std::fs::remove_dir_all(&root);
         std::fs::create_dir_all(&root).unwrap();
         std::fs::write(root.join(super::DISCORD_FILE), "   \n").unwrap();
         assert_eq!(super::saved_app(&root), None);
         // A relative path pointing at an install holding Update.exe resolves
         // to an absolute path when the test temp dir shares a drive with cwd.
         let install = root.join("Discord Canary");
         std::fs::create_dir_all(&install).unwrap();
         std::fs::write(install.join("Update.exe"), b"").unwrap();
         let cwd = std::env::current_dir().unwrap();
         if cwd.components().next() == install.components().next() {
            let mut up = std::path::PathBuf::new();
            for _ in cwd.components().skip(2) {
               up.push("..");
            }
            for part in install.components().skip(2) {
               up.push(part.as_os_str());
            }
            std::fs::write(
               root.join(super::DISCORD_FILE),
               up.as_os_str().as_encoded_bytes(),
            )
            .unwrap();
            assert_eq!(super::saved_app(&root), Some(install));
         }
         let _ = std::fs::remove_dir_all(&root);
      }

      #[test]
      fn replacement_closes_only_the_target_discord_and_its_helpers() {
         use std::{fs, os::windows::process::CommandExt as _, process::Command};

         let root = std::env::temp_dir().join(format!("sunbird-busy-{}", std::process::id()));
         let app = root.join("app");
         let staged = root.join("staged");
         fs::create_dir_all(&app).unwrap();
         fs::create_dir_all(&staged).unwrap();
         let exe = app.join("Discord.exe");
         let spawn = |path: &std::path::Path| {
            let system = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap());
            fs::copy(system.join(r"System32\ping.exe"), path).unwrap();
            Command::new(path)
               .args(["-n", "8", "127.0.0.1"])
               .creation_flags(0x0800_0000)
               .stdout(std::process::Stdio::null())
               .spawn()
               .unwrap()
         };
         let mut client = spawn(&exe);
         let mut helper = spawn(&app.join("discord_media.exe"));
         let mut other = spawn(&root.join("Discord.exe"));
         assert!(client.try_wait().unwrap().is_none());
         super::finish_processes(super::running(&exe, true), true).unwrap();
         assert!(client.try_wait().unwrap().is_some());
         assert!(helper.try_wait().unwrap().is_some());
         assert!(other.try_wait().unwrap().is_none());
         other.kill().unwrap();
         other.wait().unwrap();
         crate::install::replace(&staged, &app, &root.join("old")).unwrap();
         // Windows can hold an exe for a moment after its process is gone.
         let removed = (0..50).any(|_| {
            fs::remove_dir_all(&root).is_ok() || {
               std::thread::sleep(std::time::Duration::from_millis(100));
               false
            }
         });
         assert!(removed);
      }

      #[test]
      fn waits_for_a_process_to_exit() {
         use std::os::windows::process::CommandExt as _;

         let started = std::time::Instant::now();
         super::wait_for_exit(u32::MAX, std::time::Duration::from_secs(15)).unwrap();
         assert!(started.elapsed() < std::time::Duration::from_secs(1));
         let mut child = std::process::Command::new("cmd")
            .args(["/c", "ping -n 2 127.0.0.1 >nul"])
            .creation_flags(0x0800_0000)
            .spawn()
            .unwrap();
         let err = super::wait_for_exit(std::process::id(), std::time::Duration::ZERO).unwrap_err();
         assert_eq!(err.kind(), std::io::ErrorKind::TimedOut);
         super::wait_for_exit(child.id(), std::time::Duration::from_secs(15)).unwrap();
         assert!(child.try_wait().unwrap().is_some());
      }

      #[test]
      fn allows_https_or_localhost_sites() {
         for ok in [
            "https://github.com/LostMorality/Cindercord/releases/latest/download",
            "http://127.0.0.1:8765",
            "http://localhost",
            "http://localhost/x",
         ] {
            assert!(super::site_allowed(ok), "{ok}");
         }
         for bad in [
            "http://github.com/LostMorality/Cindercord/releases/latest/download",
            "http://localhost.evil.com",
            "http://127.0.0.1.evil.com",
            "http://localhost:80@evil.example",
            "http://127.0.0.1:1@evil.example/feed",
            "https://user@example.com",
            "http://localhost:",
            "https://",
            "ftp://x",
         ] {
            assert!(!super::site_allowed(bad), "{bad}");
         }
      }
   }
}
