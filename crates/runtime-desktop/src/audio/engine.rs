//! Windows' own audio stack behind the surface: Media Foundation's Source
//! Reader decodes (MP3, AAC, FLAC, Opus, WAV and the rest it has decoders
//! for, from memory, files or URLs) to 32-bit float, and WASAPI shared mode
//! plays and captures, converting rate and channels itself.

use std::{
   collections::VecDeque,
   ffi::c_void,
   ptr,
};

use super::com::{
   self,
   Com,
   Guid,
   HResult,
   Object,
   PropVariant,
   WaveFormat,
   check,
   method,
   out_object,
   wide,
};

/// What a playback decodes.
pub enum Source<'a> {
   /// File bytes with their MIME type, which picks the decoder.
   Memory(&'a [u8], &'a str),
   /// A file path or an `http(s)` URL.
   Url(&'a str),
}

const IID_IMF_ATTRIBUTES: Guid = Guid(0x2CD2_D921, 0xC447, 0x44A7, [
   0xA1, 0x3C, 0x4A, 0xDA, 0xBF, 0xC2, 0x47, 0xE3,
]);
const MF_BYTESTREAM_CONTENT_TYPE: Guid = Guid(0xFC35_8289, 0x3CB6, 0x460C, [
   0xA4, 0x24, 0xB6, 0x68, 0x12, 0x60, 0x37, 0x5A,
]);

type QueryInterface = unsafe extern "system" fn(Com, *const Guid, *mut Com) -> HResult;

/// `this` as `iid`.
fn query(this: &Object, iid: &Guid, what: &str) -> Result<Object, String> {
   // SAFETY: slot 0 of every COM vtable is `QueryInterface`.
   out_object(what, |out| unsafe {
      method::<QueryInterface>(this.raw(), 0)(this.raw(), iid, out)
   })
}

pub use com::MfSession as Session;

/// A Source Reader that hands out interleaved `f32` frames.
pub struct Reader {
   source:       Object,
   pub channels: u16,
   pub rate:     u32,
   /// In milliseconds, when the source knows it.
   pub duration: Option<u64>,
}

impl Reader {
   /// Opens `source` for float output. Media Foundation must be started on
   /// this thread.
   #[allow(clippy::too_many_lines)]
   pub fn open(session: &Session, source: &Source<'_>) -> Result<Self, String> {
      let mf = session.mf();
      let reader = match *source {
         Source::Memory(bytes, mime) => {
            let len =
               u32::try_from(bytes.len()).map_err(|_| "the sound is too large".to_owned())?;
            // SAFETY: `bytes` is readable for `len`; the stream copies it.
            let stream = Object::new(unsafe { (mf.mem_stream)(bytes.as_ptr(), len) })
               .ok_or_else(|| "SHCreateMemStream failed".to_owned())?;
            // SAFETY: `stream` is a live `IStream`.
            let byte_stream = out_object("MFCreateMFByteStreamOnStream", |out| unsafe {
               (mf.byte_stream_on_stream)(stream.raw(), out)
            })?;
            if let Ok(attributes) = query(&byte_stream, &IID_IMF_ATTRIBUTES, "IMFAttributes") {
               let mime = wide(mime);
               // SAFETY: `IMFAttributes::SetString` is slot 25.
               unsafe {
                  method::<unsafe extern "system" fn(Com, *const Guid, *const u16) -> HResult>(
                     attributes.raw(),
                     25,
                  )(attributes.raw(), &MF_BYTESTREAM_CONTENT_TYPE, mime.as_ptr());
               }
            }
            // SAFETY: `byte_stream` is a live `IMFByteStream`.
            out_object("MFCreateSourceReaderFromByteStream", |out| unsafe {
               (mf.reader_from_byte_stream)(byte_stream.raw(), ptr::null_mut(), out)
            })?
         },
         Source::Url(url) => {
            let url = wide(url);
            // SAFETY: `url` is NUL-terminated.
            out_object("MFCreateSourceReaderFromURL", |out| unsafe {
               (mf.reader_from_url)(url.as_ptr(), ptr::null_mut(), out)
            })?
         },
      };
      let raw = reader.raw();
      // SAFETY: slots 4 and 7 are `SetStreamSelection` and
      // `SetCurrentMediaType` of `IMFSourceReader`; slot 24 is
      // `IMFAttributes::SetGUID`.
      unsafe {
         let select = method::<unsafe extern "system" fn(Com, u32, i32) -> HResult>(raw, 4);
         select(raw, com::MF_SOURCE_READER_ALL_STREAMS, 0);
         check(
            select(raw, com::MF_SOURCE_READER_FIRST_AUDIO_STREAM, 1),
            "selecting the audio stream",
         )?;
         let wanted = out_object("MFCreateMediaType", |out| (mf.create_media_type)(out))?;
         let set_guid = method::<unsafe extern "system" fn(Com, *const Guid, *const Guid) -> HResult>(
            wanted.raw(),
            24,
         );
         check(
            set_guid(
               wanted.raw(),
               &com::MF_MT_MAJOR_TYPE,
               &com::MF_MEDIA_TYPE_AUDIO,
            ),
            "MF_MT_MAJOR_TYPE",
         )?;
         check(
            set_guid(
               wanted.raw(),
               &com::MF_MT_SUBTYPE,
               &com::MF_AUDIO_FORMAT_FLOAT,
            ),
            "MF_MT_SUBTYPE",
         )?;
         check(
            method::<unsafe extern "system" fn(Com, u32, *mut u32, Com) -> HResult>(raw, 7)(
               raw,
               com::MF_SOURCE_READER_FIRST_AUDIO_STREAM,
               ptr::null_mut(),
               wanted.raw(),
            ),
            "decoding to float",
         )?;
      }
      // SAFETY: slot 6 is `GetCurrentMediaType`; slot 7 of the media type is
      // `IMFAttributes::GetUINT32`.
      let (channels, rate) = unsafe {
         let current = out_object("GetCurrentMediaType", |out| {
            method::<unsafe extern "system" fn(Com, u32, *mut Com) -> HResult>(raw, 6)(
               raw,
               com::MF_SOURCE_READER_FIRST_AUDIO_STREAM,
               out,
            )
         })?;
         let get = method::<unsafe extern "system" fn(Com, *const Guid, *mut u32) -> HResult>(
            current.raw(),
            7,
         );
         let mut channels = 0;
         let mut rate = 0;
         check(
            get(
               current.raw(),
               &com::MF_MT_AUDIO_NUM_CHANNELS,
               &raw mut channels,
            ),
            "the channel count",
         )?;
         check(
            get(
               current.raw(),
               &com::MF_MT_AUDIO_SAMPLES_PER_SECOND,
               &raw mut rate,
            ),
            "the sample rate",
         )?;
         (channels, rate)
      };
      let channels = u16::try_from(channels)
         .ok()
         .filter(|&channels| (1..=32).contains(&channels))
         .ok_or_else(|| format!("the source has {channels} channels"))?;
      if !(1_000..=768_000).contains(&rate) {
         return Err(format!("the source plays at {rate} Hz"));
      }
      let mut duration = PropVariant::empty();
      // SAFETY: slot 12 is `GetPresentationAttribute`; the variant is cleared
      // after reading.
      let duration = unsafe {
         let hr = method::<
            unsafe extern "system" fn(Com, u32, *const Guid, *mut PropVariant) -> HResult,
         >(raw, 12)(
            raw,
            com::MF_SOURCE_READER_MEDIASOURCE,
            &com::MF_PD_DURATION,
            &raw mut duration,
         );
         let found = (hr >= 0 && duration.vt == com::VT_UI8).then(|| duration.value[0] / 10_000);
         com::PropVariantClear(&raw mut duration);
         found.filter(|&ms| ms > 0)
      };
      Ok(Self {
         source: reader,
         channels,
         rate,
         duration,
      })
   }

   /// Appends the next decoded block to `out`. `Ok(false)` at the end.
   pub fn read(&self, out: &mut VecDeque<f32>) -> Result<bool, String> {
      let raw = self.source.raw();
      let mut stream = 0u32;
      let mut flags = 0u32;
      let mut time = 0i64;
      let mut sample: Com = ptr::null_mut();
      // SAFETY: slot 9 is `ReadSample`, called synchronously.
      check(
         unsafe {
            method::<
               unsafe extern "system" fn(
                  Com,
                  u32,
                  u32,
                  *mut u32,
                  *mut u32,
                  *mut i64,
                  *mut Com,
               ) -> HResult,
            >(raw, 9)(
               raw,
               com::MF_SOURCE_READER_FIRST_AUDIO_STREAM,
               0,
               &raw mut stream,
               &raw mut flags,
               &raw mut time,
               &raw mut sample,
            )
         },
         "decoding",
      )?;
      let sample = Object::new(sample);
      if flags & com::MF_SOURCE_READERF_ERROR != 0 {
         return Err("the decoder failed".to_owned());
      }
      if let Some(sample) = sample {
         // SAFETY: slot 41 of `IMFSample` is `ConvertToContiguousBuffer`;
         // slots 3 and 4 of `IMFMediaBuffer` are `Lock` and `Unlock`, and the
         // locked bytes are read before unlocking.
         unsafe {
            let buffer = out_object("ConvertToContiguousBuffer", |out| {
               method::<unsafe extern "system" fn(Com, *mut Com) -> HResult>(sample.raw(), 41)(
                  sample.raw(),
                  out,
               )
            })?;
            let mut data: *mut u8 = ptr::null_mut();
            let mut max = 0u32;
            let mut len = 0u32;
            check(
               method::<unsafe extern "system" fn(Com, *mut *mut u8, *mut u32, *mut u32) -> HResult>(
                  buffer.raw(),
                  3,
               )(buffer.raw(), &raw mut data, &raw mut max, &raw mut len),
               "locking a decoded block",
            )?;
            if !data.is_null() {
               let floats = len as usize / size_of::<f32>();
               out.extend((0..floats).map(|index| {
                  data
                     .add(index * size_of::<f32>())
                     .cast::<f32>()
                     .read_unaligned()
               }));
            }
            method::<unsafe extern "system" fn(Com) -> HResult>(buffer.raw(), 4)(buffer.raw());
         }
      }
      Ok(flags & com::MF_SOURCE_READERF_ENDOFSTREAM == 0)
   }

   /// Moves to `ms` from the start.
   pub fn seek(&self, ms: u64) -> Result<(), String> {
      let raw = self.source.raw();
      let mut at = PropVariant::empty();
      at.vt = com::VT_I8;
      at.value[0] = ms.saturating_mul(10_000).min(i64::MAX as u64);
      // SAFETY: slot 8 is `SetCurrentPosition`, with a `VT_I8` in 100 ns
      // units.
      check(
         unsafe {
            method::<unsafe extern "system" fn(Com, *const Guid, *const PropVariant) -> HResult>(
               raw, 8,
            )(raw, &com::GUID_NULL, &raw const at)
         },
         "seeking",
      )
   }
}

/// An audio endpoint.
pub struct Device {
   pub id:      String,
   pub name:    String,
   pub input:   bool,
   pub default: bool,
}

fn enumerator() -> Result<Object, String> {
   // SAFETY: plain activation of the documented class.
   out_object("creating the device enumerator", |out| unsafe {
      com::CoCreateInstance(
         &com::CLSID_MM_DEVICE_ENUMERATOR,
         ptr::null_mut(),
         com::CLSCTX_ALL,
         &com::IID_IMM_DEVICE_ENUMERATOR,
         out,
      )
   })
}

/// `device`'s endpoint id.
fn device_id(device: &Object) -> Result<String, String> {
   let mut id: *mut u16 = ptr::null_mut();
   // SAFETY: slot 5 of `IMMDevice` is `GetId`, which hands out a
   // `CoTaskMemAlloc` string.
   unsafe {
      check(
         method::<unsafe extern "system" fn(Com, *mut *mut u16) -> HResult>(device.raw(), 5)(
            device.raw(),
            &raw mut id,
         ),
         "IMMDevice::GetId",
      )?;
      let found = com::from_wide(id);
      com::CoTaskMemFree(id.cast());
      Ok(found)
   }
}

/// `device`'s friendly name, empty when it has none.
fn device_name(device: &Object) -> String {
   // SAFETY: slot 4 of `IMMDevice` is `OpenPropertyStore`; slot 5 of
   // `IPropertyStore` is `GetValue`, whose variant is cleared after reading.
   unsafe {
      let Ok(store) = out_object("OpenPropertyStore", |out| {
         method::<unsafe extern "system" fn(Com, u32, *mut Com) -> HResult>(device.raw(), 4)(
            device.raw(),
            com::STGM_READ,
            out,
         )
      }) else {
         return String::new();
      };
      let mut value = PropVariant::empty();
      let hr = method::<
         unsafe extern "system" fn(Com, *const com::PropertyKey, *mut PropVariant) -> HResult,
      >(store.raw(), 5)(store.raw(), &com::PKEY_DEVICE_FRIENDLY_NAME, &raw mut value);
      let name = if hr >= 0 && value.vt == com::VT_LPWSTR {
         com::from_wide(value.value[0] as *const u16)
      } else {
         String::new()
      };
      com::PropVariantClear(&raw mut value);
      name
   }
}

fn default_device(enumerator: &Object, flow: u32) -> Result<Object, String> {
   // SAFETY: slot 4 of `IMMDeviceEnumerator` is `GetDefaultAudioEndpoint`.
   out_object("there is no default device", |out| unsafe {
      method::<unsafe extern "system" fn(Com, u32, u32, *mut Com) -> HResult>(enumerator.raw(), 4)(
         enumerator.raw(),
         flow,
         com::E_CONSOLE,
         out,
      )
   })
}

/// Every active output and input. COM must be initialised on this thread.
pub fn devices() -> Result<Vec<Device>, String> {
   let enumerator = enumerator()?;
   let mut found = Vec::new();
   for (flow, input) in [(com::E_RENDER, false), (com::E_CAPTURE, true)] {
      let default = default_device(&enumerator, flow)
         .and_then(|device| device_id(&device))
         .ok();
      // SAFETY: slot 3 of `IMMDeviceEnumerator` is `EnumAudioEndpoints`;
      // slots 3 and 4 of `IMMDeviceCollection` are `GetCount` and `Item`.
      unsafe {
         let collection = out_object("EnumAudioEndpoints", |out| {
            method::<unsafe extern "system" fn(Com, u32, u32, *mut Com) -> HResult>(
               enumerator.raw(),
               3,
            )(enumerator.raw(), flow, com::DEVICE_STATE_ACTIVE, out)
         })?;
         let mut count = 0u32;
         check(
            method::<unsafe extern "system" fn(Com, *mut u32) -> HResult>(collection.raw(), 3)(
               collection.raw(),
               &raw mut count,
            ),
            "counting devices",
         )?;
         for index in 0..count {
            let Ok(device) = out_object("IMMDeviceCollection::Item", |out| {
               method::<unsafe extern "system" fn(Com, u32, *mut Com) -> HResult>(
                  collection.raw(),
                  4,
               )(collection.raw(), index, out)
            }) else {
               continue;
            };
            let Ok(id) = device_id(&device) else {
               continue;
            };
            found.push(Device {
               default: default.as_deref() == Some(id.as_str()),
               name: device_name(&device),
               id,
               input,
            });
         }
      }
   }
   Ok(found)
}

/// The endpoint `id`, or the default one for `flow`.
fn endpoint(id: Option<&str>, flow: u32) -> Result<Object, String> {
   let enumerator = enumerator()?;
   let Some(id) = id else {
      return default_device(&enumerator, flow);
   };
   let wide = wide(id);
   // SAFETY: slot 5 of `IMMDeviceEnumerator` is `GetDevice`.
   out_object("no such audio device", |out| unsafe {
      method::<unsafe extern "system" fn(Com, *const u16, *mut Com) -> HResult>(enumerator.raw(), 5)(
         enumerator.raw(),
         wide.as_ptr(),
         out,
      )
   })
}

/// A shared-mode stream of `format` on `device`, which converts to and from
/// the device's own mix format.
struct Stream {
   client:  Object,
   service: Object,
   frames:  u32,
   started: bool,
}

/// How much audio the stream buffers, in 100 ns units.
const BUFFER: i64 = 2_000_000;

/// What the microphone's own processing does to a recording, where its driver
/// has any.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cleaning {
   pub noise: bool,
   pub echo:  bool,
}

/// `AudioClientProperties`.
#[repr(C)]
struct ClientProperties {
   size:     u32,
   offload:  i32,
   category: u32,
   options:  u32,
}

/// `AUDIO_EFFECT`.
#[repr(C)]
struct Effect {
   id:       Guid,
   settable: i32,
   on:       u32,
}

impl Cleaning {
   /// Asks for the processing a call gets, which a stream has to do before it
   /// opens. A driver without any leaves the sound as it is.
   fn prepare(self, client: &Object) -> Result<(), String> {
      if !(self.noise || self.echo) {
         return Ok(());
      }
      let client = query(client, &com::IID_IAUDIO_CLIENT2, "IAudioClient2")?;
      let properties = ClientProperties {
         #[expect(clippy::cast_possible_truncation, reason = "sixteen bytes")]
         size: size_of::<ClientProperties>() as u32,
         offload: 0,
         category: com::AUDIO_CATEGORY_COMMUNICATIONS,
         options: 0,
      };
      // SAFETY: slot 16 of `IAudioClient2` is `SetClientProperties`, which
      // reads the struct it is given for the call.
      check(
         unsafe {
            method::<unsafe extern "system" fn(Com, *const ClientProperties) -> HResult>(
               client.raw(),
               16,
            )(client.raw(), &raw const properties)
         },
         "SetClientProperties",
      )
   }

   /// Turns each of the two on or off, on an open stream. Windows has a say in
   /// that from 11 on.
   fn apply(self, client: &Object) -> Result<(), String> {
      // SAFETY: slot 14 of `IAudioClient` is `GetService`.
      let manager = out_object("IAudioEffectsManager", |out| unsafe {
         method::<unsafe extern "system" fn(Com, *const Guid, *mut Com) -> HResult>(
            client.raw(),
            14,
         )(client.raw(), &com::IID_IAUDIO_EFFECTS_MANAGER, out)
      })?;
      let mut list = ptr::null_mut::<Effect>();
      let mut count = 0u32;
      // SAFETY: slot 5 of `IAudioEffectsManager` is `GetAudioEffects`, which
      // allocates the list for its caller.
      check(
         unsafe {
            method::<unsafe extern "system" fn(Com, *mut *mut Effect, *mut u32) -> HResult>(
               manager.raw(),
               5,
            )(manager.raw(), &raw mut list, &raw mut count)
         },
         "GetAudioEffects",
      )?;
      for at in 0..count as usize {
         if list.is_null() {
            break;
         }
         // SAFETY: `count` effects are at `list`, plain data.
         let effect = unsafe { list.add(at).read() };
         let wanted = if effect.id == com::AUDIO_EFFECT_NOISE_SUPPRESSION {
            self.noise
         } else if effect.id == com::AUDIO_EFFECT_ECHO_CANCELLATION {
            self.echo
         } else {
            continue;
         };
         if effect.settable == 0 || (effect.on != 0) == wanted {
            continue;
         }
         // SAFETY: slot 6 is `SetAudioEffectState`, the effect's id by value.
         let set = unsafe {
            method::<unsafe extern "system" fn(Com, Guid, u32) -> HResult>(manager.raw(), 6)(
               manager.raw(),
               effect.id,
               u32::from(wanted),
            )
         };
         if let Err(err) = check(set, "SetAudioEffectState") {
            log::info!("microphone processing: {err}");
         }
      }
      // SAFETY: the list is ours to free, null when there is none.
      unsafe { com::CoTaskMemFree(list.cast()) };
      Ok(())
   }
}

impl Stream {
   fn open(
      device: &Object,
      format: &WaveFormat,
      service: &Guid,
      cleaning: Option<Cleaning>,
   ) -> Result<Self, String> {
      // SAFETY: slot 3 of `IMMDevice` is `Activate`; slots 3, 4 and 14 of
      // `IAudioClient` are `Initialize`, `GetBufferSize` and `GetService`.
      unsafe {
         let client = out_object("activating the audio client", |out| {
            method::<
               unsafe extern "system" fn(Com, *const Guid, u32, *const c_void, *mut Com) -> HResult,
            >(device.raw(), 3)(
               device.raw(),
               &com::IID_IAUDIO_CLIENT,
               com::CLSCTX_ALL,
               ptr::null(),
               out.cast(),
            )
         })?;
         if let Some(Err(err)) = cleaning.map(|cleaning| cleaning.prepare(&client)) {
            log::info!("microphone processing: {err}");
         }
         check(
            method::<
               unsafe extern "system" fn(
                  Com,
                  u32,
                  u32,
                  i64,
                  i64,
                  *const WaveFormat,
                  *const Guid,
               ) -> HResult,
            >(client.raw(), 3)(
               client.raw(),
               com::AUDCLNT_SHAREMODE_SHARED,
               com::AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                  | com::AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
               BUFFER,
               0,
               format,
               ptr::null(),
            ),
            "opening the audio stream",
         )?;
         if let Some(Err(err)) = cleaning
            .filter(|cleaning| *cleaning != Cleaning::default())
            .map(|cleaning| cleaning.apply(&client))
         {
            log::info!("microphone processing: {err}, the driver's defaults stay");
         }
         let mut frames = 0u32;
         check(
            method::<unsafe extern "system" fn(Com, *mut u32) -> HResult>(client.raw(), 4)(
               client.raw(),
               &raw mut frames,
            ),
            "GetBufferSize",
         )?;
         let service = out_object("IAudioClient::GetService", |out| {
            method::<unsafe extern "system" fn(Com, *const Guid, *mut Com) -> HResult>(
               client.raw(),
               14,
            )(client.raw(), service, out)
         })?;
         Ok(Self {
            client,
            service,
            frames,
            started: false,
         })
      }
   }

   fn start(&mut self) -> Result<(), String> {
      if !self.started {
         // SAFETY: slot 10 of `IAudioClient` is `Start`.
         check(
            unsafe {
               method::<unsafe extern "system" fn(Com) -> HResult>(self.client.raw(), 10)(
                  self.client.raw(),
               )
            },
            "starting the audio stream",
         )?;
         self.started = true;
      }
      Ok(())
   }

   fn stop(&mut self) {
      if self.started {
         // SAFETY: slot 11 of `IAudioClient` is `Stop`.
         unsafe {
            method::<unsafe extern "system" fn(Com) -> HResult>(self.client.raw(), 11)(
               self.client.raw(),
            )
         };
         self.started = false;
      }
   }

   fn padding(&self) -> Result<u32, String> {
      let mut padding = 0u32;
      // SAFETY: slot 6 of `IAudioClient` is `GetCurrentPadding`.
      check(
         unsafe {
            method::<unsafe extern "system" fn(Com, *mut u32) -> HResult>(self.client.raw(), 6)(
               self.client.raw(),
               &raw mut padding,
            )
         },
         "GetCurrentPadding",
      )?;
      Ok(padding)
   }
}

impl Drop for Stream {
   fn drop(&mut self) {
      self.stop();
   }
}

/// A playing output stream of interleaved float frames.
pub struct Output {
   stream:   Stream,
   channels: u16,
}

impl Output {
   /// Opens `device` (the default output for `None`) for `channels` at
   /// `rate`. COM must be initialised on this thread.
   pub fn open(device: Option<&str>, channels: u16, rate: u32) -> Result<Self, String> {
      let device = endpoint(device, com::E_RENDER)?;
      let format = WaveFormat::float(channels, rate);
      Ok(Self {
         stream: Stream::open(&device, &format, &com::IID_IAUDIO_RENDER_CLIENT, None)?,
         channels,
      })
   }

   /// Frames the device has not played yet.
   pub fn queued(&self) -> Result<u32, String> {
      self.stream.padding()
   }

   /// Frames [`Output::write`] can take now.
   pub fn room(&self) -> Result<u32, String> {
      Ok(self.stream.frames.saturating_sub(self.queued()?))
   }

   /// Queues whole frames from the front of `samples`, scaled by `volume`,
   /// as many as fit. Returns how many frames it took.
   pub fn write(&mut self, samples: &mut VecDeque<f32>, volume: f32) -> Result<u32, String> {
      let channels = usize::from(self.channels);
      let available = u32::try_from(samples.len() / channels).unwrap_or(u32::MAX);
      let frames = self.room()?.min(available);
      if frames == 0 {
         return Ok(0);
      }
      let render = self.stream.service.raw();
      let mut data: *mut u8 = ptr::null_mut();
      // SAFETY: slots 3 and 4 of `IAudioRenderClient` are `GetBuffer` and
      // `ReleaseBuffer`; the buffer holds `frames` frames of the stream's
      // float format.
      unsafe {
         check(
            method::<unsafe extern "system" fn(Com, u32, *mut *mut u8) -> HResult>(render, 3)(
               render,
               frames,
               &raw mut data,
            ),
            "IAudioRenderClient::GetBuffer",
         )?;
         for (index, sample) in samples.drain(..frames as usize * channels).enumerate() {
            data
               .add(index * size_of::<f32>())
               .cast::<f32>()
               .write_unaligned(sample * volume);
         }
         check(
            method::<unsafe extern "system" fn(Com, u32, u32) -> HResult>(render, 4)(
               render, frames, 0,
            ),
            "IAudioRenderClient::ReleaseBuffer",
         )?;
      }
      self.stream.start()?;
      Ok(frames)
   }

   pub fn pause(&mut self) {
      self.stream.stop();
   }

   pub fn resume(&mut self) -> Result<(), String> {
      if self.queued()? > 0 {
         self.stream.start()?;
      }
      Ok(())
   }

   /// Drops what is queued, for a seek.
   pub fn reset(&mut self) {
      self.stream.stop();
      // SAFETY: slot 12 of `IAudioClient` is `Reset`, valid while stopped.
      unsafe {
         method::<unsafe extern "system" fn(Com) -> HResult>(self.stream.client.raw(), 12)(
            self.stream.client.raw(),
         );
      }
   }
}

/// A capture stream delivering mono float at a fixed rate.
pub struct Input {
   stream: Stream,
}

impl Input {
   /// Opens `device` (the default input for `None`) as mono at `rate`. COM
   /// must be initialised on this thread.
   pub fn open(device: Option<&str>, rate: u32, cleaning: Cleaning) -> Result<Self, String> {
      let device = endpoint(device, com::E_CAPTURE)?;
      let format = WaveFormat::float(1, rate);
      let mut stream = Stream::open(
         &device,
         &format,
         &com::IID_IAUDIO_CAPTURE_CLIENT,
         Some(cleaning),
      )?;
      stream.start()?;
      Ok(Self { stream })
   }

   /// Calls `take` with every captured block that is ready, zeros for
   /// silence.
   pub fn drain(&self, mut take: impl FnMut(&[f32])) -> Result<(), String> {
      let capture = self.stream.service.raw();
      let mut silence = Vec::new();
      loop {
         let mut next = 0u32;
         // SAFETY: slots 3, 4 and 5 of `IAudioCaptureClient` are `GetBuffer`,
         // `ReleaseBuffer` and `GetNextPacketSize`; the block holds `frames`
         // mono floats until it is released.
         unsafe {
            check(
               method::<unsafe extern "system" fn(Com, *mut u32) -> HResult>(capture, 5)(
                  capture,
                  &raw mut next,
               ),
               "GetNextPacketSize",
            )?;
            if next == 0 {
               return Ok(());
            }
            let mut data: *mut u8 = ptr::null_mut();
            let mut frames = 0u32;
            let mut flags = 0u32;
            check(
               method::<
                  unsafe extern "system" fn(
                     Com,
                     *mut *mut u8,
                     *mut u32,
                     *mut u32,
                     *mut u64,
                     *mut u64,
                  ) -> HResult,
               >(capture, 3)(
                  capture,
                  &raw mut data,
                  &raw mut frames,
                  &raw mut flags,
                  ptr::null_mut(),
                  ptr::null_mut(),
               ),
               "IAudioCaptureClient::GetBuffer",
            )?;
            if flags & com::AUDCLNT_BUFFERFLAGS_SILENT != 0 || data.is_null() {
               silence.clear();
               silence.resize(frames as usize, 0.0);
               take(&silence);
            } else {
               // Shared-mode buffers are aligned to the frame size.
               #[allow(clippy::cast_ptr_alignment)]
               take(std::slice::from_raw_parts(
                  data.cast::<f32>(),
                  frames as usize,
               ));
            }
            check(
               method::<unsafe extern "system" fn(Com, u32) -> HResult>(capture, 4)(
                  capture, frames,
               ),
               "IAudioCaptureClient::ReleaseBuffer",
            )?;
         }
      }
   }
}
