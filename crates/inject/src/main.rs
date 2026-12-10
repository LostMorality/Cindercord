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
//! updates never undo Cindercord. `--uninstall` removes both.
//!
//! Built on Sunbird (github.com/sunbird-tools/sunbird) and Equicord (github.com/Equicord).

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)] mod discord;
#[cfg(windows)] mod http;
#[cfg(windows)] mod manifest;
#[cfg(windows)] mod shortcuts;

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
      thread,
      time::Duration,
   };

   use misstep::{
      OptionExt,
      ResultExt,
   };

   use crate::manifest::{
      Expected,
      Manifest,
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
   /// The release feed. GitHub answers with a redirect to its asset host.
   const FEED: &str = "https://github.com/LostMorality/Cindercord/releases/latest/download";
   const MANIFEST: &str = "latest.json";
   const LOADER_ASSET: &str = if cfg!(target_arch = "aarch64") {
      "phoenix-windows-aarch64.dll"
   } else {
      "phoenix-windows-x86_64.dll"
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
      fn QueueUserAPC(function: *mut c_void, thread: Handle, data: usize) -> u32;
      fn ResumeThread(thread: Handle) -> u32;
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

   #[link(name = "advapi32")]
   unsafe extern "system" {
      fn RegDeleteKeyValueW(key: isize, sub_key: *const u16, value: *const u16) -> i32;
      fn RegGetValueW(
         key: isize,
         sub_key: *const u16,
         value: *const u16,
         flags: u32,
         kind: *mut u32,
         data: *mut c_void,
         len: *mut u32,
      ) -> i32;
      fn RegSetKeyValueW(
         key: isize,
         sub_key: *const u16,
         value: *const u16,
         kind: u32,
         data: *const c_void,
         len: u32,
      ) -> i32;
   }

   #[link(name = "user32")]
   unsafe extern "system" {
      fn MessageBoxW(window: Handle, text: *const u16, caption: *const u16, kind: u32) -> i32;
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

   /// Shows `text` in a message box, since the launcher has no console.
   pub fn alert(text: &str) {
      // SAFETY: both strings are NUL-terminated and outlive the call.
      unsafe {
         MessageBoxW(
            ptr::null_mut(),
            wide(text).as_ptr(),
            wide(PRODUCT).as_ptr(),
            0x10,
         )
      };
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

   /// Asks a yes or no question, true for yes.
   fn ask(text: &str) -> bool {
      // `MB_YESNO | MB_ICONQUESTION`, and `IDYES`.
      // SAFETY: both strings are NUL-terminated and outlive the call.
      unsafe {
         MessageBoxW(
            ptr::null_mut(),
            wide(text).as_ptr(),
            wide(PRODUCT).as_ptr(),
            0x24,
         ) == 6
      }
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
   /// process and its helpers.
   fn running(exe: &Path) -> Vec<(Handle, u32)> {
      let name = exe.file_name().unwrap_or_default();
      let want = exe.as_os_str().to_string_lossy().to_lowercase();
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
         if entry_text(bytes, 44).eq_ignore_ascii_case(name) {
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
               if named && path == want {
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

   /// `--wait-pid <pid>`, which an in-app restart passes so this starts
   /// Discord only once the old one is gone.
   fn wait_pid(
      args: &mut std::iter::Peekable<impl Iterator<Item = OsString>>,
   ) -> misstep::Result<Option<u32>> {
      if args.next_if(|arg| arg == "--wait-pid").is_none() {
         return Ok(None);
      }
      let pid = args
         .next()
         .and_then(|pid| pid.to_str()?.parse::<u32>().ok())
         .context("--wait-pid needs a process id")?;
      Ok(Some(pid))
   }

   /// Waits up to `timeout` for process `pid` to exit. One already gone, or
   /// one this can't open, doesn't wait.
   fn wait_for_exit(pid: u32, timeout: Duration) {
      const SYNCHRONIZE: u32 = 0x0010_0000;
      // SAFETY: opens by pid, checked for null below.
      let process = unsafe { OpenProcess(SYNCHRONIZE, 0, pid) };
      if process.is_null() {
         return;
      }
      let millis = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
      // SAFETY: opened with SYNCHRONIZE above, and closed once.
      unsafe {
         WaitForSingleObject(process, millis);
         CloseHandle(process);
      }
   }

   /// Set for the launcher a self-update starts, so it doesn't update again.
   const SELF_UPDATED: &str = "SUNBIRD_SELF_UPDATED";

   pub fn run() -> misstep::Result<()> {
      let local = env::var_os("LOCALAPPDATA")
         .filter(|dir| !dir.is_empty())
         .map(PathBuf::from)
         .context("Windows didn't say where your AppData folder is (LOCALAPPDATA is unset).")?;
      let home = local.join(PRODUCT);
      let self_updated = env::var_os(SELF_UPDATED).is_some();
      // SAFETY: the launcher is single-threaded. Removed so Discord and the
      // launcher an in-app restart starts don't inherit it.
      unsafe { env::remove_var(SELF_UPDATED) };
      let mut args = env::args_os().skip(1).peekable();
      if let Some(pid) = wait_pid(&mut args)? {
         wait_for_exit(pid, Duration::from_secs(15));
      }
      if args.peek().is_some_and(|arg| arg == "--uninstall") {
         uninstall(&local, &home);
         return Ok(());
      }
      let mut no_runtime = false;
      while args
         .next_if(|arg| arg == "--no-runtime" || arg == "--gate-only")
         .is_some()
      {
         no_runtime = true;
      }
      let app = local.join("DiscordPhoenix").join("app");
      let Some(exe) = crate::discord::client(&app) else {
         misstep::bail!(
            "Discord Phoenix is not installed in {}. Install it first, then open Cindercord again.",
            app.display()
         );
      };
      let explicit = args.next_if(|arg| {
         Path::new(arg)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("dll"))
      });
      while args
         .next_if(|arg| arg == "--no-runtime" || arg == "--gate-only")
         .is_some()
      {
         no_runtime = true;
      }
      let launcher = if explicit.is_some() {
         env::current_exe()?
      } else {
         home.join(LAUNCHER)
      };
      let dll = if let Some(path) = &explicit {
         PathBuf::from(path)
      } else if let Some(dll) = install(&local, &home, self_updated)? {
         dll
      } else {
         return Ok(());
      };
      let dll = dll
         .canonicalize()
         .context("Cindercord couldn't find its phoenix.dll. Open Cindercord again to download it.")?;
      args.next_if(|arg| arg == "--");
      let args: Vec<OsString> = args.collect();

      // A second Discord hands off to the running one and exits, so Cindercord
      // would never run in the Discord the user sees.
      let open = running(&exe);
      if !open.is_empty() {
         let with_cindercord = open.iter().any(|&(_, pid)| has_module(pid, &dll));
         let restart = if no_runtime {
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
         for &(process, _) in &open {
            if restart {
               // SAFETY: opened with TERMINATE by `running`.
               unsafe { TerminateProcess(process, 0) };
            }
         }
         for (process, _) in open {
            if restart {
               // SAFETY: opened with SYNCHRONIZE by `running`.
               unsafe { WaitForSingleObject(process, 5000) };
            }
            // SAFETY: opened by `running`, closed once.
            unsafe { CloseHandle(process) };
         }
         if !restart {
            // Brings the running Discord forward, or leaves it as the user chose.
            if with_cindercord {
               Command::new(&exe).args(&args).current_dir(&app).spawn()?;
            }
            return Ok(());
         }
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

      let queued = queue_load(&info, &wide(dll));
      if queued.is_err() {
         // SAFETY: `info.process` is the suspended child created above.
         unsafe { TerminateProcess(info.process, 1) };
      } else {
         // SAFETY: `info.thread` is the child's suspended main thread.
         unsafe { ResumeThread(info.thread) };
      }
      // SAFETY: both handles came from CreateProcessW and are closed once.
      unsafe {
         CloseHandle(info.thread);
         CloseHandle(info.process);
      }
      queued?;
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
   /// offline. `None` when a newer launcher took over the start.
   fn install(local: &Path, home: &Path, self_updated: bool) -> misstep::Result<Option<PathBuf>> {
      fs::create_dir_all(home)?;
      let launcher = home.join(LAUNCHER);
      // What the last self-update moved aside, once that launcher exited.
      let _ = fs::remove_file(home.join(format!("{LAUNCHER}.old")));
      let me = env::current_exe()?;
      let copied = !same_file(&me, &launcher);
      if copied {
         fs::copy(&me, &launcher).with_context(|| {
            format!("Cindercord couldn't install itself into {}.", home.display())
         })?;
         // Missing shortcuts never stop Discord from starting, and a shortcut
         // the user deleted stays deleted until they run the installer again.
         let _ = crate::shortcuts::sync(&launcher, false);
      }
      let dll = home.join("phoenix.dll");
      let auto = auto_update(local);
      // A missing DLL is always downloaded, whatever the setting says.
      if dll.is_file() && !auto {
         return Ok(Some(dll));
      }
      let fetched = site().and_then(|site| {
         let manifest = crate::http::text(&format!("{site}/{MANIFEST}"), Duration::from_secs(10))?
            .map(|text| Manifest::parse(&text))
            .transpose()?;
         Ok((site, manifest))
      });
      // Returned straight away, never through `updated`: the download-failure
      // headline below would blame the user's connection for a release that
      // doesn't exist yet.
      if matches!(fetched, Ok((_, None))) && !dll.is_file() {
         misstep::bail!(
            "Cindercord has no release to download yet, so Discord wasn't started.\n\nThere is no \
             phoenix.dll on this PC and the release page has none either. Try again once a \
             Cindercord release is out."
         );
      }
      let updated = match fetched {
         Ok((site, Some(manifest))) => {
            // A failed self-update never stops Discord from starting with this
            // launcher.
            if auto && !self_updated && self_update(&site, &launcher, &manifest).unwrap_or(false) {
               return Ok(None);
            }
            update(&site, &manifest, home, &dll)
         },
         Ok((_, None)) => Ok(()),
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
      let installed = crate::http::download(&url, &fresh, Duration::from_secs(60)).and_then(|()| {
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
      let _ = fs::remove_file(&old);
      let moved = dest.is_file();
      if moved {
         fs::rename(dest, &old)?;
      }
      if let Err(err) = fs::rename(fresh, dest) {
         if moved {
            let _ = fs::rename(&old, dest);
         }
         return Err(err);
      }
      // Fails while the old copy still runs; the next start removes it.
      let _ = fs::remove_file(&old);
      Ok(())
   }

   /// Cindercord's data folder: `PHOENIX_HOME`, else the loader's default
   /// (`crates/loader/src/lib.rs`).
   fn data_home(local: &Path) -> PathBuf {
      env::var_os("PHOENIX_HOME")
         .filter(|dir| !dir.is_empty())
         .map_or_else(
            || local.join("DiscordPhoenix").join("cindercord"),
            PathBuf::from,
         )
   }

   /// Whether `launcher.conf`, which Cindercord's settings write into its data
   /// folder (`crates/runtime-desktop/src/config.rs`), leaves updates on.
   fn auto_update(local: &Path) -> bool {
      let conf = data_home(local).join("launcher.conf");
      fs::read_to_string(conf).map_or(true, |text| auto_update_in(&text))
   }

   fn auto_update_in(conf: &str) -> bool {
      !conf.lines().any(|line| {
         line
            .split_once('=')
            .is_some_and(|(key, value)| key.trim() == "auto_update" && value.trim() == "false")
      })
   }

   fn same_file(a: &Path, b: &Path) -> bool {
      a.canonicalize()
         .ok()
         .zip(b.canonicalize().ok())
         .is_some_and(|(a, b)| a == b)
   }

   /// Downloads `phoenix.dll` unless the one here already is the release's:
   /// its version recorded beside it, and its SHA-256 and size. A running
   /// Discord keeps the old DLL mapped, which Windows lets us rename but not
   /// overwrite.
   fn update(site: &str, manifest: &Manifest, home: &Path, dll: &Path) -> misstep::Result<()> {
      let version = manifest.loader.trim();
      let expected = manifest.expected(LOADER_ASSET)?;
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
      let url = format!("{site}/{LOADER_ASSET}");
      let mut downloaded = crate::http::download(&url, &fresh, Duration::from_secs(60));
      for _ in 1..attempts {
         if downloaded.is_ok() {
            break;
         }
         thread::sleep(Duration::from_secs(2));
         downloaded = crate::http::download(&url, &fresh, Duration::from_secs(60));
      }
      if let Err(err) = downloaded {
         let _ = fs::remove_file(&fresh);
         return Err(err);
      }
      // A captive portal, a wrong deploy or a cut-off transfer still writes
      // its body here, and Discord then can't load it and shows the access
      // gate with no error.
      let checked = fs::read(&fresh)
         .map_err(|err| err.to_string())
         .and_then(|bytes| is_loader(&bytes, &expected));
      if let Err(why) = checked {
         let _ = fs::remove_file(&fresh);
         misstep::bail!("the downloaded phoenix.dll is not the one latest.json lists: {why}");
      }
      if let Err(install) = replace(dll, &fresh) {
         // A failed swap must not leave Cindercord without a DLL: the one
         // moved aside went back into place, and this launch carries on with
         // it.
         let _ = fs::remove_file(&fresh);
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

   /// `HKEY_CURRENT_USER`, a sign-extended predefined handle.
   const HKEY_CURRENT_USER: isize = 0x8000_0001_u32.cast_signed() as isize;
   const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
   const LINK_KEY: &str = r"Software\Classes\discord\shell\open\command";

   /// Removes the shortcuts, the autostart entry, the `discord://` link the
   /// runtime pointed at the launcher, and `home`. Files a running Discord or
   /// launcher still holds stay until they exit, and the user is told so.
   fn uninstall(local: &Path, home: &Path) {
      let launcher = home.join(LAUNCHER);
      let _ = crate::shortcuts::sync(&launcher, true);
      // SAFETY: both strings are NUL-terminated and outlive the call. A
      // value that isn't there is not an error worth reporting.
      unsafe {
         RegDeleteKeyValueW(
            HKEY_CURRENT_USER,
            wide(RUN_KEY).as_ptr(),
            wide(PRODUCT).as_ptr(),
         );
      }
      release_links(local, &launcher);
      match fs::remove_dir_all(home) {
         Err(err) if err.kind() != io::ErrorKind::NotFound => {
            alert(&format!(
               "The shortcuts are removed, but {} could not be deleted ({err}). Quit Discord and \
                delete it.",
               home.display()
            ));
         },
         _ => alert("Cindercord is uninstalled. Discord itself was not changed."),
      }
   }

   /// Hands `discord://` links back to Discord when they open `launcher`.
   /// Without a Discord to point them at, the command is removed, and
   /// Discord registers itself again on its next start.
   fn release_links(local: &Path, launcher: &Path) {
      let Some(current) = read_default(LINK_KEY) else {
         return;
      };
      let ours = launcher.as_os_str().to_string_lossy().to_lowercase();
      if !current.to_lowercase().contains(&ours) {
         return;
      }
      let discord = crate::discord::client(&local.join("DiscordPhoenix").join("app"));
      let sub_key = wide(LINK_KEY);
      if let Some(command) = discord.and_then(|exe| restored_link(&current, launcher, &exe)) {
         let data = wide(&command);
         // SAFETY: NUL-terminated strings and `data`'s length in bytes.
         unsafe {
            RegSetKeyValueW(
               HKEY_CURRENT_USER,
               sub_key.as_ptr(),
               ptr::null(),
               1,
               data.as_ptr().cast(),
               u32::try_from(size_of_val(data.as_slice())).unwrap_or(u32::MAX),
            );
         }
      } else {
         // SAFETY: a NUL-terminated key, and null for its default value.
         unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, sub_key.as_ptr(), ptr::null()) };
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

   /// The default value of `HKEY_CURRENT_USER\{sub_key}`, when it is a string.
   fn read_default(sub_key: &str) -> Option<String> {
      /// `RRF_RT_REG_SZ`.
      const STRING: u32 = 0x2;
      let sub_key = wide(sub_key);
      let mut buf = vec![0u16; 2048];
      let mut len = u32::try_from(size_of_val(buf.as_slice())).unwrap_or(u32::MAX);
      // SAFETY: `sub_key` is NUL-terminated and `len` is `buf`'s size in bytes.
      let read = unsafe {
         RegGetValueW(
            HKEY_CURRENT_USER,
            sub_key.as_ptr(),
            ptr::null(),
            STRING,
            ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &raw mut len,
         )
      };
      if read != 0 {
         return None;
      }
      let units = &buf[..(len as usize / 2).min(buf.len())];
      let end = units.iter().position(|&unit| unit == 0).unwrap_or(units.len());
      Some(String::from_utf16_lossy(&units[..end]))
   }

   #[cfg(test)]
   mod tests {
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
         std::fs::remove_dir_all(&dir).unwrap();
      }

      #[test]
      fn reads_auto_update_from_launcher_conf() {
         assert!(super::auto_update_in(""));
         assert!(super::auto_update_in("onboarded=true\nauto_update=true\n"));
         assert!(!super::auto_update_in(
            "onboarded=true\nauto_start=true\nauto_update=false\n"
         ));
         assert!(!super::auto_update_in("auto_update = false\r\n"));
      }

      #[test]
      fn takes_a_wait_pid() {
         let args = |list: &[&str]| {
            list
               .iter()
               .map(std::ffi::OsString::from)
               .collect::<Vec<_>>()
               .into_iter()
               .peekable()
         };
         let mut given = args(&["--wait-pid", "4242", "--uninstall"]);
         assert_eq!(super::wait_pid(&mut given).unwrap(), Some(4242));
         assert_eq!(given.next().as_deref(), Some("--uninstall".as_ref()));
         assert_eq!(super::wait_pid(&mut args(&["--", "x"])).unwrap(), None);
         assert!(super::wait_pid(&mut args(&["--wait-pid", "nope"])).is_err());
         assert!(super::wait_pid(&mut args(&["--wait-pid"])).is_err());
      }

      #[test]
      fn waits_for_a_process_to_exit() {
         let started = std::time::Instant::now();
         super::wait_for_exit(u32::MAX, std::time::Duration::from_secs(15));
         assert!(started.elapsed() < std::time::Duration::from_secs(1));
         let mut child = std::process::Command::new("cmd")
            .args(["/c", "ping -n 2 127.0.0.1 >nul"])
            .spawn()
            .unwrap();
         super::wait_for_exit(child.id(), std::time::Duration::from_secs(15));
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
