//! An `AudioToolbox` output queue, loaded with `dlopen` like the rest of the
//! system libraries used here.

use std::{
   cell::Cell,
   ffi::c_void,
   ptr,
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicU32,
         Ordering,
      },
   },
   time::{
      Duration,
      Instant,
   },
};

use crate::fetch::curl::sym;

type Queue = *mut c_void;
type Status = i32;
type Callback = extern "C" fn(*mut c_void, Queue, *mut Buffer);

/// Blocks kept ahead, each `rate / BLOCKS_A_SECOND` frames.
const BLOCKS: usize = 8;
const BLOCKS_A_SECOND: u32 = 100;
/// What the hardware may still play once the queue handed its last block over,
/// a wireless headset the longest. Disposing of the queue sooner cuts it off.
const TAIL: Duration = Duration::from_millis(300);

const LINEAR_PCM: u32 = u32::from_be_bytes(*b"lpcm");
/// `kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked`.
const FLOAT_PACKED: u32 = 1 | 8;

/// `AudioStreamBasicDescription`.
#[repr(C)]
struct Format {
   rate:              f64,
   id:                u32,
   flags:             u32,
   bytes_per_packet:  u32,
   frames_per_packet: u32,
   bytes_per_frame:   u32,
   channels:          u32,
   bits:              u32,
   reserved:          u32,
}

/// The front of `AudioQueueBuffer`.
#[repr(C)]
struct Buffer {
   capacity: u32,
   data:     *mut c_void,
   size:     u32,
}

struct Api {
   new_output: unsafe extern "C" fn(
      *const Format,
      Callback,
      *mut c_void,
      *const c_void,
      *const c_void,
      u32,
      *mut Queue,
   ) -> Status,
   allocate:   unsafe extern "C" fn(Queue, u32, *mut *mut Buffer) -> Status,
   enqueue:    unsafe extern "C" fn(Queue, *mut Buffer, u32, *const c_void) -> Status,
   start:      unsafe extern "C" fn(Queue, *const c_void) -> Status,
   pause:      unsafe extern "C" fn(Queue) -> Status,
   stop:       unsafe extern "C" fn(Queue, u8) -> Status,
   dispose:    unsafe extern "C" fn(Queue, u8) -> Status,
}

fn api() -> Result<&'static Api, String> {
   static API: OnceLock<Option<Api>> = OnceLock::new();
   API.get_or_init(|| {
      // SAFETY: each symbol is read with its type from `AudioQueue.h`, and
      // the framework stays loaded.
      unsafe {
         let lib = libc::dlopen(
            c"/System/Library/Frameworks/AudioToolbox.framework/AudioToolbox".as_ptr(),
            libc::RTLD_NOW,
         );
         if lib.is_null() {
            return None;
         }
         Some(Api {
            new_output: sym(lib, c"AudioQueueNewOutput")?,
            allocate:   sym(lib, c"AudioQueueAllocateBuffer")?,
            enqueue:    sym(lib, c"AudioQueueEnqueueBuffer")?,
            start:      sym(lib, c"AudioQueueStart")?,
            pause:      sym(lib, c"AudioQueuePause")?,
            stop:       sym(lib, c"AudioQueueStop")?,
            dispose:    sym(lib, c"AudioQueueDispose")?,
         })
      }
   })
   .as_ref()
   .ok_or_else(|| "AudioToolbox could not be loaded".to_owned())
}

const fn check(status: Status) -> Result<(), Status> {
   if status == 0 { Ok(()) } else { Err(status) }
}

/// What the queue's own thread shares with the player's.
struct Shared {
   /// Addresses of the buffers not in the queue.
   free:   Mutex<Vec<usize>>,
   /// Bytes in the queue.
   queued: AtomicU32,
}

extern "C" fn done(shared: *mut c_void, _queue: Queue, buffer: *mut Buffer) {
   // SAFETY: `shared` lives until the queue is disposed of, and `buffer` is
   // one of the queue's, handed back.
   let (shared, size) = unsafe { (&*shared.cast::<Shared>(), (*buffer).size) };
   shared
      .free
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .push(buffer.addr());
   shared.queued.fetch_sub(size, Ordering::AcqRel);
}

pub struct Sink {
   api:     &'static Api,
   queue:   Queue,
   shared:  Box<Shared>,
   frame:   u32,
   block:   u32,
   started: bool,
   /// When the queue was first seen empty after the last write.
   emptied: Cell<Option<Instant>>,
   silent:  Cell<bool>,
}

impl Sink {
   pub fn open(channels: u16, rate: u32) -> Result<Self, String> {
      let api = api()?;
      let frame = u32::from(channels) * 4;
      let format = Format {
         rate:              rate.into(),
         id:                LINEAR_PCM,
         flags:             FLOAT_PACKED,
         bytes_per_packet:  frame,
         frames_per_packet: 1,
         bytes_per_frame:   frame,
         channels:          channels.into(),
         bits:              32,
         reserved:          0,
      };
      let shared = Box::new(Shared {
         free:   Mutex::new(Vec::with_capacity(BLOCKS)),
         queued: AtomicU32::new(0),
      });
      let mut queue = ptr::null_mut();
      // SAFETY: as `AudioQueue.h` documents; without a run loop the queue
      // calls back on its own thread, with `shared`, which outlives it.
      check(unsafe {
         (api.new_output)(
            &raw const format,
            done,
            (&raw const *shared).cast_mut().cast(),
            ptr::null(),
            ptr::null(),
            0,
            &raw mut queue,
         )
      })
      .map_err(|status| format!("no audio output ({status})"))?;
      let sink = Self {
         api,
         queue,
         shared,
         frame,
         block: (rate / BLOCKS_A_SECOND).max(1),
         started: false,
         emptied: Cell::new(None),
         silent: Cell::new(true),
      };
      for _ in 0..BLOCKS {
         let mut buffer = ptr::null_mut();
         // SAFETY: the queue is live; it frees its buffers with itself.
         check(unsafe { (api.allocate)(queue, sink.block * frame, &raw mut buffer) })
            .map_err(|status| format!("no audio buffer ({status})"))?;
         sink.free().push(buffer.expose_provenance());
      }
      Ok(sink)
   }

   fn free(&self) -> std::sync::MutexGuard<'_, Vec<usize>> {
      self
         .shared
         .free
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
   }

   #[expect(clippy::unnecessary_wraps, reason = "it can fail on the other systems")]
   pub fn queued(&self) -> Result<u32, String> {
      let bytes = self.shared.queued.load(Ordering::Acquire);
      if bytes > 0 {
         self.emptied.set(None);
         return Ok(bytes / self.frame);
      }
      if self.silent.get() {
         return Ok(0);
      }
      let since = self.emptied.get().unwrap_or_else(Instant::now);
      self.emptied.set(Some(since));
      if since.elapsed() >= TAIL {
         self.silent.set(true);
         return Ok(0);
      }
      Ok(1)
   }

   #[expect(
      clippy::unnecessary_wraps,
      clippy::cast_possible_truncation,
      reason = "it can fail on the other systems, and there are only BLOCKS buffers"
   )]
   pub fn room(&self) -> Result<u32, String> {
      Ok(self.free().len() as u32 * self.block)
   }

   pub fn write(&mut self, samples: &[f32]) -> Result<(), String> {
      let per_block = (self.block * self.frame / 4) as usize;
      for part in samples.chunks(per_block) {
         let buffer = self
            .free()
            .pop()
            .ok_or_else(|| "the audio queue is full".to_owned())?;
         let buffer = ptr::with_exposed_provenance_mut::<Buffer>(buffer);
         #[expect(clippy::cast_possible_truncation, reason = "at most one block")]
         let size = (part.len() * 4) as u32;
         // SAFETY: the buffer is out of the queue, so only this thread uses
         // it, and holds a whole block.
         let status = unsafe {
            ptr::copy_nonoverlapping(part.as_ptr(), (*buffer).data.cast::<f32>(), part.len());
            (*buffer).size = size;
            self.shared.queued.fetch_add(size, Ordering::AcqRel);
            (self.api.enqueue)(self.queue, buffer, 0, ptr::null())
         };
         if let Err(status) = check(status) {
            self.shared.queued.fetch_sub(size, Ordering::AcqRel);
            self.free().push(buffer.expose_provenance());
            return Err(format!("the audio queue refused a block ({status})"));
         }
      }
      self.silent.set(false);
      self.emptied.set(None);
      if !self.started {
         self.start()?;
         self.started = true;
      }
      Ok(())
   }

   fn start(&self) -> Result<(), String> {
      // SAFETY: the queue is live; a null time starts it now.
      check(unsafe { (self.api.start)(self.queue, ptr::null()) })
         .map_err(|status| format!("the audio output did not start ({status})"))
   }

   pub fn pause(&self) {
      if self.started {
         // SAFETY: the queue is live.
         unsafe { (self.api.pause)(self.queue) };
      }
   }

   pub fn resume(&self) -> Result<(), String> {
      if self.started { self.start() } else { Ok(()) }
   }

   pub fn reset(&mut self) {
      // SAFETY: the queue is live; stopping at once hands every buffer back
      // before it returns.
      unsafe { (self.api.stop)(self.queue, 1) };
      self.started = false;
      self.silent.set(true);
   }
}

impl Drop for Sink {
   fn drop(&mut self) {
      // SAFETY: the queue is live and used last here; disposing of it at once
      // ends its callbacks before `shared` goes.
      unsafe { (self.api.dispose)(self.queue, 1) };
   }
}
