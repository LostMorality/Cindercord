//! `PulseAudio` (which `PipeWire` answers too) through its simple API, or ALSA
//! where there is none. Both are loaded with `dlopen`.

use std::{
   ffi::{
      c_char,
      c_int,
      c_long,
      c_uint,
      c_ulong,
      c_void,
   },
   ptr,
   sync::OnceLock,
   thread,
   time::{
      Duration,
      Instant,
   },
};

use crate::fetch::curl::sym;

pub enum Sink {
   Pulse(Pulse),
   Alsa(Alsa),
}

impl Sink {
   pub fn open(channels: u16, rate: u32) -> Result<Self, String> {
      let pulse = match Pulse::open(channels, rate) {
         Ok(pulse) => return Ok(Self::Pulse(pulse)),
         Err(err) => err,
      };
      match Alsa::open(channels, rate) {
         Ok(alsa) => Ok(Self::Alsa(alsa)),
         Err(alsa) => Err(format!("no audio output (PulseAudio: {pulse}; ALSA: {alsa})")),
      }
   }

   #[expect(clippy::unnecessary_wraps, reason = "it can fail on the other systems")]
   pub fn queued(&self) -> Result<u32, String> {
      match self {
         Self::Pulse(pulse) => Ok(pulse.queued()),
         Self::Alsa(alsa) => Ok(alsa.queued()),
      }
   }

   pub fn room(&self) -> Result<u32, String> {
      match self {
         Self::Pulse(pulse) => Ok(pulse.chunk()),
         Self::Alsa(alsa) => alsa.room(),
      }
   }

   pub fn write(&mut self, samples: &[f32]) -> Result<(), String> {
      match self {
         Self::Pulse(pulse) => pulse.write(samples),
         Self::Alsa(alsa) => alsa.write(samples),
      }
   }

   /// What is already queued, under a tenth of a second, plays out.
   #[expect(clippy::unused_self, reason = "macOS pauses its queue")]
   pub const fn pause(&self) {}

   #[expect(
      clippy::unnecessary_wraps,
      clippy::unused_self,
      reason = "macOS starts its queue again, which can fail"
   )]
   pub const fn resume(&self) -> Result<(), String> {
      Ok(())
   }

   pub fn reset(&mut self) {
      match self {
         Self::Pulse(pulse) => pulse.reset(),
         Self::Alsa(alsa) => alsa.reset(),
      }
   }
}

/// Frames in `time` at `rate`.
fn frames(time: Duration, rate: u32) -> u32 {
   u32::try_from(time.as_micros() * u128::from(rate) / 1_000_000).unwrap_or(u32::MAX)
}

// PulseAudio.

type PulseStream = *mut c_void;

const PA_STREAM_PLAYBACK: c_int = 1;
const PA_SAMPLE_FLOAT32LE: c_int = 5;
/// What the server keeps of a sound, and what one write hands it.
const PULSE_BUFFER: Duration = Duration::from_millis(80);
const PULSE_CHUNK: Duration = Duration::from_millis(40);

/// `pa_sample_spec`.
#[repr(C)]
struct SampleSpec {
   format:   c_int,
   rate:     u32,
   channels: u8,
}

/// `pa_buffer_attr`, in bytes; `u32::MAX` is the server's choice.
#[repr(C)]
struct BufferAttr {
   most:     u32,
   target:   u32,
   before:   u32,
   request:  u32,
   fragment: u32,
}

struct PulseApi {
   new:     unsafe extern "C" fn(
      *const c_char,
      *const c_char,
      c_int,
      *const c_char,
      *const c_char,
      *const SampleSpec,
      *const c_void,
      *const BufferAttr,
      *mut c_int,
   ) -> PulseStream,
   free:    unsafe extern "C" fn(PulseStream),
   write:   unsafe extern "C" fn(PulseStream, *const c_void, usize, *mut c_int) -> c_int,
   flush:   unsafe extern "C" fn(PulseStream, *mut c_int) -> c_int,
   latency: unsafe extern "C" fn(PulseStream, *mut c_int) -> u64,
}

fn pulse() -> Option<&'static PulseApi> {
   static API: OnceLock<Option<PulseApi>> = OnceLock::new();
   API.get_or_init(|| {
      // SAFETY: each symbol is read with its type from `pulse/simple.h`, and
      // the library stays loaded.
      unsafe {
         let lib = libc::dlopen(c"libpulse-simple.so.0".as_ptr(), libc::RTLD_NOW);
         if lib.is_null() {
            return None;
         }
         Some(PulseApi {
            new:     sym(lib, c"pa_simple_new")?,
            free:    sym(lib, c"pa_simple_free")?,
            write:   sym(lib, c"pa_simple_write")?,
            flush:   sym(lib, c"pa_simple_flush")?,
            latency: sym(lib, c"pa_simple_get_latency")?,
         })
      }
   })
   .as_ref()
}

pub struct Pulse {
   api:    &'static PulseApi,
   stream: PulseStream,
   rate:   u32,
   /// When the last frame written will have been heard.
   end:    Option<Instant>,
}

impl Pulse {
   fn open(channels: u16, rate: u32) -> Result<Self, String> {
      let api = pulse().ok_or_else(|| "libpulse-simple.so.0 is not installed".to_owned())?;
      let spec = SampleSpec {
         format: PA_SAMPLE_FLOAT32LE,
         rate,
         channels: u8::try_from(channels).map_err(|_| "too many channels".to_owned())?,
      };
      let attr = BufferAttr {
         most:     u32::MAX,
         target:   frames(PULSE_BUFFER, rate) * u32::from(channels) * 4,
         before:   0,
         request:  u32::MAX,
         fragment: u32::MAX,
      };
      let mut error = 0;
      // SAFETY: as `pulse/simple.h` documents; every string is
      // NUL-terminated and null picks the defaults.
      let stream = unsafe {
         (api.new)(
            ptr::null(),
            c"Discord".as_ptr(),
            PA_STREAM_PLAYBACK,
            ptr::null(),
            c"Sounds".as_ptr(),
            &raw const spec,
            ptr::null(),
            &raw const attr,
            &raw mut error,
         )
      };
      if stream.is_null() {
         return Err(format!("no connection ({error})"));
      }
      Ok(Self {
         api,
         stream,
         rate,
         end: None,
      })
   }

   fn queued(&self) -> u32 {
      self.end.map_or(0, |end| {
         let left = end.saturating_duration_since(Instant::now());
         frames(left, self.rate).max(u32::from(!left.is_zero()))
      })
   }

   /// A write waits until the server has space, which paces the player.
   fn chunk(&self) -> u32 {
      frames(PULSE_CHUNK, self.rate).max(1)
   }

   fn write(&mut self, samples: &[f32]) -> Result<(), String> {
      let mut error = 0;
      // SAFETY: the stream is live and `samples` readable for its bytes.
      let status = unsafe {
         (self.api.write)(
            self.stream,
            samples.as_ptr().cast(),
            size_of_val(samples),
            &raw mut error,
         )
      };
      if status < 0 {
         return Err(format!("PulseAudio refused the sound ({error})"));
      }
      // SAFETY: the stream is live.
      let latency = unsafe { (self.api.latency)(self.stream, &raw mut error) };
      // An unknown latency comes back as the largest number.
      let latency = Duration::from_micros(latency).min(Duration::from_secs(2));
      self.end = Some(Instant::now() + latency);
      Ok(())
   }

   fn reset(&mut self) {
      // SAFETY: the stream is live, and a null error is allowed.
      unsafe { (self.api.flush)(self.stream, ptr::null_mut()) };
      self.end = None;
   }
}

impl Drop for Pulse {
   fn drop(&mut self) {
      // SAFETY: the stream is live and used last here.
      unsafe { (self.api.free)(self.stream) };
   }
}

// ALSA.

type Pcm = *mut c_void;

const SND_PCM_STREAM_PLAYBACK: c_int = 0;
const SND_PCM_NONBLOCK: c_int = 1;
const SND_PCM_FORMAT_FLOAT_LE: c_int = 14;
const SND_PCM_ACCESS_RW_INTERLEAVED: c_int = 3;
const SND_PCM_STATE_PREPARED: c_int = 2;
const ALSA_LATENCY_US: c_uint = 60_000;
/// Times a full buffer is waited for before a write gives up.
const ALSA_TRIES: u32 = 100;

struct AlsaApi {
   open:       unsafe extern "C" fn(*mut Pcm, *const c_char, c_int, c_int) -> c_int,
   close:      unsafe extern "C" fn(Pcm) -> c_int,
   set_params: unsafe extern "C" fn(Pcm, c_int, c_int, c_uint, c_uint, c_int, c_uint) -> c_int,
   avail:      unsafe extern "C" fn(Pcm) -> c_long,
   write:      unsafe extern "C" fn(Pcm, *const c_void, c_ulong) -> c_long,
   delay:      unsafe extern "C" fn(Pcm, *mut c_long) -> c_int,
   recover:    unsafe extern "C" fn(Pcm, c_int, c_int) -> c_int,
   state:      unsafe extern "C" fn(Pcm) -> c_int,
   start:      unsafe extern "C" fn(Pcm) -> c_int,
   drop:       unsafe extern "C" fn(Pcm) -> c_int,
   prepare:    unsafe extern "C" fn(Pcm) -> c_int,
}

fn alsa() -> Option<&'static AlsaApi> {
   static API: OnceLock<Option<AlsaApi>> = OnceLock::new();
   API.get_or_init(|| {
      // SAFETY: each symbol is read with its type from `alsa/pcm.h`, and the
      // library stays loaded.
      unsafe {
         let lib = libc::dlopen(c"libasound.so.2".as_ptr(), libc::RTLD_NOW);
         if lib.is_null() {
            return None;
         }
         Some(AlsaApi {
            open:       sym(lib, c"snd_pcm_open")?,
            close:      sym(lib, c"snd_pcm_close")?,
            set_params: sym(lib, c"snd_pcm_set_params")?,
            avail:      sym(lib, c"snd_pcm_avail_update")?,
            write:      sym(lib, c"snd_pcm_writei")?,
            delay:      sym(lib, c"snd_pcm_delay")?,
            recover:    sym(lib, c"snd_pcm_recover")?,
            state:      sym(lib, c"snd_pcm_state")?,
            start:      sym(lib, c"snd_pcm_start")?,
            drop:       sym(lib, c"snd_pcm_drop")?,
            prepare:    sym(lib, c"snd_pcm_prepare")?,
         })
      }
   })
   .as_ref()
}

pub struct Alsa {
   api:      &'static AlsaApi,
   pcm:      Pcm,
   channels: usize,
}

impl Alsa {
   fn open(channels: u16, rate: u32) -> Result<Self, String> {
      let api = alsa().ok_or_else(|| "libasound.so.2 is not installed".to_owned())?;
      let mut pcm = ptr::null_mut();
      // SAFETY: as `alsa/pcm.h` documents.
      let status = unsafe {
         (api.open)(
            &raw mut pcm,
            c"default".as_ptr(),
            SND_PCM_STREAM_PLAYBACK,
            SND_PCM_NONBLOCK,
         )
      };
      if status < 0 {
         return Err(format!("no default output ({status})"));
      }
      let sink = Self {
         api,
         pcm,
         channels: channels.into(),
      };
      // SAFETY: `pcm` is open; the 1 lets ALSA resample.
      let status = unsafe {
         (api.set_params)(
            pcm,
            SND_PCM_FORMAT_FLOAT_LE,
            SND_PCM_ACCESS_RW_INTERLEAVED,
            channels.into(),
            rate,
            1,
            ALSA_LATENCY_US,
         )
      };
      if status < 0 {
         return Err(format!("the output does not take this sound ({status})"));
      }
      Ok(sink)
   }

   /// Nothing once the stream ran dry, which ALSA calls an error.
   fn queued(&self) -> u32 {
      let mut delay: c_long = 0;
      // SAFETY: `pcm` is open.
      let status = unsafe { (self.api.delay)(self.pcm, &raw mut delay) };
      if status < 0 {
         return 0;
      }
      u32::try_from(delay.max(0)).unwrap_or(u32::MAX)
   }

   /// Brings the stream back after it ran dry or the system slept.
   fn recover(&self, error: c_long) -> Result<(), String> {
      let error = c_int::try_from(error).unwrap_or(-libc::EPIPE);
      // SAFETY: `pcm` is open; the 1 keeps ALSA from printing.
      let status = unsafe { (self.api.recover)(self.pcm, error, 1) };
      if status < 0 {
         return Err(format!("the output stopped ({status})"));
      }
      Ok(())
   }

   fn room(&self) -> Result<u32, String> {
      // SAFETY: `pcm` is open.
      let mut room = unsafe { (self.api.avail)(self.pcm) };
      if room < 0 {
         self.recover(room)?;
         // SAFETY: as above.
         room = unsafe { (self.api.avail)(self.pcm) };
      }
      Ok(u32::try_from(room.max(0)).unwrap_or(u32::MAX))
   }

   fn write(&self, mut samples: &[f32]) -> Result<(), String> {
      let mut tries = 0;
      while samples.len() >= self.channels {
         // SAFETY: `pcm` is open and `samples` readable for the frames.
         let wrote = unsafe {
            (self.api.write)(
               self.pcm,
               samples.as_ptr().cast(),
               (samples.len() / self.channels) as c_ulong,
            )
         };
         if let Ok(frames) = usize::try_from(wrote)
            && frames > 0
         {
            samples = &samples[(frames * self.channels).min(samples.len())..];
            continue;
         }
         if wrote < 0 && wrote != -c_long::from(libc::EAGAIN) {
            self.recover(wrote)?;
         }
         tries += 1;
         if tries > ALSA_TRIES {
            return Err("the output takes no more".to_owned());
         }
         thread::sleep(Duration::from_millis(5));
      }
      // A sound shorter than the buffer would never start by itself.
      // SAFETY: `pcm` is open.
      unsafe {
         if (self.api.state)(self.pcm) == SND_PCM_STATE_PREPARED {
            (self.api.start)(self.pcm);
         }
      }
      Ok(())
   }

   fn reset(&self) {
      // SAFETY: `pcm` is open.
      unsafe {
         (self.api.drop)(self.pcm);
         (self.api.prepare)(self.pcm);
      }
   }
}

impl Drop for Alsa {
   fn drop(&mut self) {
      // SAFETY: `pcm` is open and used last here.
      unsafe {
         (self.api.drop)(self.pcm);
         (self.api.close)(self.pcm);
      }
   }
}
