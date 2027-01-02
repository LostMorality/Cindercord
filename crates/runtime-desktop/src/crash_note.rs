//! Notes where Discord crashed to `crashes.log` in the data home: the module
//! and offset, who called it and how much memory the PC had left. Discord's
//! own report goes to Discord, and leaves an empty file here.
//!
//! A program that ran out of memory can neither allocate nor wait for the
//! loader, so the handler does neither: it writes from its own stack into a
//! file opened at the start, and takes module names from the headers in memory.

#[cfg(not(windows))]
#[cfg_attr(
   not(windows),
   expect(clippy::missing_const_for_fn, reason = "Windows opens the file")
)]
pub fn install(_home: &std::path::Path) {}

#[cfg(windows)]
pub use imp::{
   guarded,
   install,
   on_crash_screen,
   on_main_thread,
};

#[cfg(windows)]
mod imp {
   use std::{
      cell::Cell,
      ffi::c_void,
      fmt::Write as _,
      fs::{
         File,
         OpenOptions,
      },
      io::Write as _,
      mem::MaybeUninit,
      path::Path,
      ptr::null_mut,
      sync::{
         OnceLock,
         atomic::{
            AtomicU32,
            Ordering,
         },
      },
      time::{
         SystemTime,
         UNIX_EPOCH,
      },
   };

   const LOG_FILE: &str = "crashes.log";
   /// Past this the log starts over, so it can't grow without end.
   const MAX_LOG: u64 = 256 * 1024;
   /// Faults noted in one run. Something may still catch one, so the first is
   /// not always the last.
   const MOST: u32 = 8;
   const FRAMES: u32 = 40;
   /// Of the UI thread at a panic, whose own frames come first.
   const UI_FRAMES: usize = 80;
   const CONTINUE_SEARCH: i32 = 0;

   const ACCESS_VIOLATION: u32 = 0xC000_0005;
   const IN_PAGE_ERROR: u32 = 0xC000_0006;
   const ILLEGAL_INSTRUCTION: u32 = 0xC000_001D;
   const PRIVILEGED_INSTRUCTION: u32 = 0xC000_0096;
   const DIVIDE_BY_ZERO: u32 = 0xC000_0094;

   #[repr(C)]
   struct Record {
      code:        u32,
      flags:       u32,
      next:        *mut Self,
      address:     *mut c_void,
      count:       u32,
      information: [usize; 15],
   }

   #[repr(C)]
   struct Pointers {
      record:  *const Record,
      context: *const c_void,
   }

   /// `MEMORYSTATUSEX`.
   #[repr(C)]
   struct Memory {
      length:         u32,
      load:           u32,
      physical:       u64,
      physical_free:  u64,
      commit:         u64,
      commit_free:    u64,
      address:        u64,
      address_free:   u64,
      extended:       u64,
   }

   const MEMORY_LENGTH: u32 = 64;
   const _: () = assert!(size_of::<Memory>() == MEMORY_LENGTH as usize);

   #[link(name = "kernel32")]
   unsafe extern "system" {
      fn AddVectoredExceptionHandler(
         first: u32,
         handler: unsafe extern "system" fn(*const Pointers) -> i32,
      ) -> *mut c_void;
      fn RtlCaptureStackBackTrace(
         skip: u32,
         count: u32,
         frames: *mut *mut c_void,
         hash: *mut u32,
      ) -> u16;
      fn RtlPcToFileHeader(address: *const c_void, base: *mut *mut c_void) -> *mut c_void;
      fn GlobalMemoryStatusEx(memory: *mut Memory) -> i32;
      fn GetCurrentThreadId() -> u32;
      }

   static LOG: OnceLock<File> = OnceLock::new();
   static NOTED: AtomicU32 = AtomicU32::new(0);
   /// The thread Discord started on, its UI thread. 0 until it is known.
   static MAIN: AtomicU32 = AtomicU32::new(0);

   thread_local! {
      static GUARDED: Cell<bool> = const { Cell::new(false) };
   }

   /// Runs `ask`, a call that catches its own faults, without noting them.
   pub fn guarded<T>(ask: impl FnOnce() -> T) -> T {
      let before = GUARDED.replace(true);
      let answer = ask();
      GUARDED.set(before);
      answer
   }

   /// Says this is Discord's UI thread, whose panics are noted.
   pub fn on_main_thread() {
      // SAFETY: takes nothing.
      MAIN.store(unsafe { GetCurrentThreadId() }, Ordering::Relaxed);
   }

   /// Notes where the UI thread is. Discord starts its crash screen from
   /// another thread while a panic holds that one, and raises no exception.
   pub fn on_crash_screen() {
      let mut frames = [0; UI_FRAMES];
      let count = ui::walk(MAIN.load(Ordering::Relaxed), &mut frames);
      let mut line = Line::new();
      let _ = write!(
         line,
         "{} pid={} panic on the UI thread",
         now(),
         std::process::id()
      );
      for &frame in &frames[..count] {
         let _ = line.write_str(" < ");
         place(&mut line, frame as *const c_void);
      }
      if let Some(mut log) = LOG.get() {
         let _ = log.write_all(line.bytes());
      }
   }

   #[cfg(target_arch = "x86_64")]
   mod ui {
      use super::{
         c_void,
         null_mut,
      };

      /// `CONTEXT`, of which only the parts below are used.
      #[repr(C, align(16))]
      struct Context([u64; WORDS]);

      const WORDS: usize = 1232 / 8;
      const FLAGS: usize = 0x30 / 8;
      const RSP: usize = 0x98 / 8;
      const RIP: usize = 0xF8 / 8;
      /// `CONTEXT_FULL`, in the low half of its word.
      const FULL: u64 = 0x10_000B;
      /// `THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT`.
      const ACCESS: u32 = 0xA;

      #[link(name = "kernel32")]
      unsafe extern "system" {
         fn OpenThread(access: u32, inherit: i32, id: u32) -> *mut c_void;
         fn SuspendThread(thread: *mut c_void) -> u32;
         fn ResumeThread(thread: *mut c_void) -> u32;
         fn GetThreadContext(thread: *mut c_void, context: *mut Context) -> i32;
         fn CloseHandle(handle: *mut c_void) -> i32;
         fn RtlLookupFunctionEntry(at: u64, base: *mut u64, history: *mut c_void) -> *mut c_void;
         fn RtlVirtualUnwind(
            kind: u32,
            base: u64,
            at: u64,
            function: *mut c_void,
            context: *mut Context,
            data: *mut *mut c_void,
            frame: *mut u64,
            pointers: *mut c_void,
         ) -> *mut c_void;
      }

      /// Fills `frames` with where `thread`, not the calling one, is and who
      /// called it, and gives how many there are.
      pub(super) fn walk(thread: u32, frames: &mut [u64]) -> usize {
         let mut context = Context([0; WORDS]);
         context.0[FLAGS] = FULL;
         // SAFETY: the handle is checked and closed once, and `context` has
         // its real size and alignment. The thread only stops for the read:
         // what follows may take a lock it holds.
         let read = unsafe {
            let handle = OpenThread(ACCESS, 0, thread);
            if handle.is_null() {
               return 0;
            }
            let read = SuspendThread(handle) != u32::MAX && {
               let read = GetThreadContext(handle, &raw mut context) != 0;
               ResumeThread(handle);
               read
            };
            CloseHandle(handle);
            read
         };
         if !read {
            return 0;
         }
         for (count, slot) in frames.iter_mut().enumerate() {
            let (at, stack) = (context.0[RIP], context.0[RSP]);
            if at == 0 {
               return count;
            }
            *slot = at;
            let mut base = 0;
            // SAFETY: only looks the address up.
            let function = unsafe { RtlLookupFunctionEntry(at, &raw mut base, null_mut()) };
            if function.is_null() {
               // A function without an entry keeps its return address on top.
               let Some(back) = word(stack) else {
                  return count + 1;
               };
               context.0[RIP] = back;
               context.0[RSP] = stack + 8;
               continue;
            }
            // The unwinding reads the stack up from here.
            if word(stack).is_none() {
               return count + 1;
            }
            let (mut data, mut frame) = (null_mut(), 0);
            // SAFETY: the thread waits for the crash screen, so its stack is
            // as `context` has it, and `function` is the entry of `at`.
            unsafe {
               RtlVirtualUnwind(
                  0,
                  base,
                  at,
                  function,
                  &raw mut context,
                  &raw mut data,
                  &raw mut frame,
                  null_mut(),
               );
            }
            if context.0[RSP] <= stack {
               return count + 1;
            }
         }
         frames.len()
      }

      fn word(at: u64) -> Option<u64> {
         let bytes = phoenix_hook::x86::read_memory(usize::try_from(at).ok()?, 8)?;
         bytes.try_into().ok().map(u64::from_le_bytes)
      }
   }

   #[cfg(not(target_arch = "x86_64"))]
   mod ui {
      pub(super) const fn walk(_thread: u32, _frames: &mut [u64]) -> usize {
         0
      }
   }

   fn now() -> u64 {
      SystemTime::now()
         .duration_since(UNIX_EPOCH)
         .map_or(0, |time| time.as_secs())
   }

   pub fn install(home: &Path) {
      let path = home.join(LOG_FILE);
      let full = std::fs::metadata(&path).is_ok_and(|meta| meta.len() > MAX_LOG);
      let file = OpenOptions::new()
         .create(true)
         .write(true)
         .append(!full)
         .truncate(full)
         .open(&path);
      match file {
         Ok(file) => {
            if LOG.set(file).is_err() {
               return;
            }
         },
         Err(err) => {
            log::warn!("crash note: opening {LOG_FILE}: {err}");
            return;
         },
      }
      // Last in line: what another handler deals with, like a plugin's trap,
      // is no crash.
      // SAFETY: the handler has the signature Windows calls and lives as long
      // as this library, which is never unloaded.
      if unsafe { AddVectoredExceptionHandler(0, handler) }.is_null() {
         log::warn!("crash note: Windows took no handler");
      }
   }

   unsafe extern "system" fn handler(pointers: *const Pointers) -> i32 {
      // SAFETY: Windows passes a live record for the time of this call.
      let record = unsafe { &*(*pointers).record };
      if is_crash(record.code) && !GUARDED.get() && NOTED.fetch_add(1, Ordering::Relaxed) < MOST {
         let mut line = Line::new();
         describe(&mut line, record);
         if let Some(mut log) = LOG.get() {
            let _ = log.write_all(line.bytes());
         }
      }
      CONTINUE_SEARCH
   }

   const fn is_crash(code: u32) -> bool {
      matches!(
         code,
         ACCESS_VIOLATION | IN_PAGE_ERROR | ILLEGAL_INSTRUCTION | PRIVILEGED_INSTRUCTION | DIVIDE_BY_ZERO
      )
   }

   fn describe(line: &mut Line, record: &Record) {
      let _ = write!(
         line,
         "{} pid={} {:#x} at ",
         now(),
         std::process::id(),
         record.code
      );
      place(line, record.address);
      if matches!(record.code, ACCESS_VIOLATION | IN_PAGE_ERROR) && record.count >= 2 {
         let what = match record.information[0] {
            0 => "reading",
            1 => "writing",
            _ => "running",
         };
         let _ = write!(line, " {what} {:#x}", record.information[1]);
      }
      if let Some(free) = commit_free() {
         let _ = write!(line, ", {} MB of memory left", free >> 20);
      }
      let mut frames = [null_mut::<c_void>(); FRAMES as usize];
      // SAFETY: the buffer holds FRAMES entries.
      let count = unsafe { RtlCaptureStackBackTrace(0, FRAMES, frames.as_mut_ptr(), null_mut()) };
      let frames = &frames[..usize::from(count)];
      // The way from the fault to this handler comes first.
      let start = frames
         .iter()
         .position(|&frame| frame == record.address)
         .map_or(0, |at| at + 1);
      for &frame in &frames[start..] {
         let _ = line.write_str(" < ");
         place(line, frame);
      }
   }

   fn commit_free() -> Option<u64> {
      let mut memory = MaybeUninit::<Memory>::zeroed();
      // SAFETY: the buffer is a whole MEMORYSTATUSEX with its length set, and
      // zeroes are valid for every field.
      unsafe {
         (*memory.as_mut_ptr()).length = MEMORY_LENGTH;
         (GlobalMemoryStatusEx(memory.as_mut_ptr()) != 0).then(|| memory.assume_init().commit_free)
      }
   }

   /// Writes `address` as `module+offset`.
   fn place(line: &mut Line, address: *const c_void) {
      let mut base = null_mut();
      // SAFETY: looks `address` up without reading what it points at.
      unsafe { RtlPcToFileHeader(address, &raw mut base) };
      if base.is_null() {
         let _ = write!(line, "{address:p}");
         return;
      }
      // SAFETY: `base` is a module Windows has loaded.
      match unsafe { module_name(base.cast_const().cast()) } {
         Some(name) => {
            for &byte in name {
               let _ = line.write_char(char::from(byte));
            }
         },
         // A program has no name in its headers.
         None => {
            let _ = line.write_str("Discord");
         },
      }
      let _ = write!(line, "+{:#x}", address as usize - base as usize);
   }

   /// The name a library's export table holds.
   ///
   /// # Safety
   /// `base` is a loaded 64-bit module.
   unsafe fn module_name<'a>(base: *const u8) -> Option<&'a [u8]> {
      const HEADER: usize = 0x3C;
      /// From the PE signature to the first data directory, the exports.
      const EXPORTS: usize = 24 + 112;
      const NAME: usize = 12;
      // SAFETY: a loaded module's headers and export table are mapped.
      unsafe {
         let word = |at: usize| base.add(at).cast::<u32>().read_unaligned() as usize;
         let exports = word(word(HEADER) + EXPORTS);
         if exports == 0 {
            return None;
         }
         let name = base.add(word(exports + NAME));
         let len = (0..64).take_while(|&at| (0x21..0x7F).contains(&*name.add(at))).count();
         (len > 0).then(|| std::slice::from_raw_parts(name, len))
      }
   }

   /// A line built without allocating, cut where it is full.
   struct Line {
      bytes: [u8; 2048],
      len:   usize,
   }

   impl Line {
      const fn new() -> Self {
         Self {
            bytes: [0; 2048],
            len:   0,
         }
      }

      fn bytes(&mut self) -> &[u8] {
         self.bytes[self.len] = b'\n';
         &self.bytes[..=self.len]
      }
   }

   impl std::fmt::Write for Line {
      fn write_str(&mut self, text: &str) -> std::fmt::Result {
         let room = self.bytes.len() - 1 - self.len;
         let len = text.len().min(room);
         self.bytes[self.len..self.len + len].copy_from_slice(&text.as_bytes()[..len]);
         self.len += len;
         Ok(())
      }
   }

   #[cfg(test)]
   mod tests {
      use super::*;

      fn text(record: &Record) -> String {
         let mut line = Line::new();
         describe(&mut line, record);
         String::from_utf8(line.bytes().to_vec()).unwrap()
      }

      fn record(address: *mut c_void) -> Record {
         let mut information = [0; 15];
         information[..2].copy_from_slice(&[1, 0x10]);
         Record {
            code: ACCESS_VIOLATION,
            flags: 0,
            next: null_mut(),
            address,
            count: 2,
            information,
         }
      }

      #[test]
      fn a_note_names_the_place_the_access_and_the_memory_left() {
         let place = text as *const () as usize;
         let note = text(&record(place as *mut c_void));
         assert!(note.contains("0xc0000005 at Discord+"), "{note}");
         assert!(note.to_ascii_lowercase().contains(" < kernel32.dll+"), "{note}");
         assert!(note.contains(" writing 0x10, "), "{note}");
         assert!(note.contains(" MB of memory left < "), "{note}");
         assert!(note.ends_with('\n') && note.lines().count() == 1, "{note}");
      }

      #[test]
      fn an_address_in_no_module_is_written_as_it_is() {
         let note = text(&record(0x10 as *mut c_void));
         assert!(note.contains(" at 0x10 writing"), "{note}");
      }

      #[test]
      fn a_long_note_is_cut() {
         let mut line = Line::new();
         for _ in 0..100 {
            line.write_str("0123456789012345678901234567890").unwrap();
         }
         assert_eq!(line.bytes().len(), 2048);
      }

      #[test]
      fn a_guarded_call_is_not_noted_and_the_guard_ends_with_it() {
         assert!(guarded(|| guarded(|| GUARDED.get()) && GUARDED.get()));
         assert!(!GUARDED.get());
      }

      #[cfg(target_arch = "x86_64")]
      #[test]
      fn another_threads_callers_are_found() {
         let (told, tid) = std::sync::mpsc::channel();
         let (done, wait) = std::sync::mpsc::channel::<()>();
         let held = std::thread::spawn(move || {
            // SAFETY: takes nothing.
            told.send(unsafe { GetCurrentThreadId() }).unwrap();
            let _ = wait.recv();
         });
         let tid = tid.recv().unwrap();
         let mut frames = [0; UI_FRAMES];
         let walk = |frames: &mut [u64]| {
            let count = ui::walk(tid, frames);
            let mut line = Line::new();
            for &frame in &frames[..count] {
               place(&mut line, frame as *const c_void);
               line.write_str(" ").unwrap();
            }
            String::from_utf8(line.bytes().to_vec())
               .unwrap()
               .to_ascii_lowercase()
         };
         // The thread may still be on its way to the wait, in code no walk
         // leads out of.
         let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
         let text = loop {
            let text = walk(&mut frames);
            if text.contains("discord+") && text.contains(" kernel32.dll+")
               || std::time::Instant::now() > deadline
            {
               break text;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
         };
         drop(done);
         held.join().unwrap();
         assert!(
            text.contains("discord+") && text.contains(" kernel32.dll+"),
            "{text}"
         );
         assert_eq!(ui::walk(0, &mut frames), 0);
      }

      #[test]
      fn only_faults_are_crashes() {
         assert!(is_crash(ACCESS_VIOLATION));
         for code in [0xE06D_7363, 0x4001_0006, 0x406D_1388, 0x8000_0003] {
            assert!(!is_crash(code));
         }
      }
   }
}
