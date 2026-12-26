//! The COM, Core Audio (WASAPI) and Media Foundation calls the audio surface
//! makes, by vtable slot. Media Foundation is loaded at run time: Windows N
//! editions ship without it, and an import would keep the whole runtime from
//! loading there.

use std::{
   ffi::c_void,
   ptr,
   sync::OnceLock,
};

pub type Com = *mut *const *const c_void;
pub type HResult = i32;

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Guid(pub u32, pub u16, pub u16, pub [u8; 8]);

/// A `PROPVARIANT`: the type tag, padding and a 16-byte union.
#[repr(C)]
pub struct PropVariant {
   pub vt:       u16,
   pub reserved: [u16; 3],
   pub value:    [u64; 2],
}

impl PropVariant {
   pub const fn empty() -> Self {
      Self {
         vt:       0,
         reserved: [0; 3],
         value:    [0; 2],
      }
   }
}

pub const VT_I8: u16 = 20;
pub const VT_UI8: u16 = 21;
pub const VT_LPWSTR: u16 = 31;

#[repr(C)]
pub struct PropertyKey {
   pub fmtid: Guid,
   pub pid:   u32,
}

/// `WAVEFORMATEX`, packed as the header declares it.
#[repr(C, packed(2))]
#[derive(Clone, Copy)]
pub struct WaveFormat {
   pub tag:             u16,
   pub channels:        u16,
   pub samples_per_sec: u32,
   pub avg_bytes:       u32,
   pub block_align:     u16,
   pub bits:            u16,
   pub extra:           u16,
}

pub const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;

impl WaveFormat {
   /// Interleaved 32-bit float.
   pub const fn float(channels: u16, rate: u32) -> Self {
      Self {
         tag: WAVE_FORMAT_IEEE_FLOAT,
         channels,
         samples_per_sec: rate,
         avg_bytes: rate * channels as u32 * 4,
         block_align: channels * 4,
         bits: 32,
         extra: 0,
      }
   }
}

pub const CLSID_MM_DEVICE_ENUMERATOR: Guid = Guid(0xBCDE_0395, 0xE52F, 0x467C, [
   0x8E, 0x3D, 0xC4, 0x57, 0x92, 0x91, 0x69, 0x2E,
]);
pub const IID_IMM_DEVICE_ENUMERATOR: Guid = Guid(0xA956_64D2, 0x9614, 0x4F35, [
   0xA7, 0x46, 0xDE, 0x8D, 0xB6, 0x36, 0x17, 0xE6,
]);
pub const IID_IAUDIO_CLIENT: Guid = Guid(0x1CB9_AD4C, 0xDBFA, 0x4C32, [
   0xB1, 0x78, 0xC2, 0xF5, 0x68, 0xA7, 0x03, 0xB2,
]);
pub const IID_IAUDIO_RENDER_CLIENT: Guid = Guid(0xF294_ACFC, 0x3146, 0x4483, [
   0xA7, 0xBF, 0xAD, 0xDC, 0xA7, 0xC2, 0x60, 0xE2,
]);
pub const IID_IAUDIO_CAPTURE_CLIENT: Guid = Guid(0xC8AD_BD64, 0xE71E, 0x48A0, [
   0xA4, 0xDE, 0x18, 0x5C, 0x39, 0x5C, 0xD3, 0x17,
]);
pub const IID_IAUDIO_CLIENT2: Guid = Guid(0x7267_78CD, 0xF60A, 0x4EDA, [
   0x82, 0xDE, 0xE4, 0x76, 0x10, 0xCD, 0x78, 0xAA,
]);
/// `IAudioEffectsManager`, from Windows 11 on.
pub const IID_IAUDIO_EFFECTS_MANAGER: Guid = Guid(0x4460_B3AE, 0x4B44, 0x4527, [
   0x86, 0x76, 0x75, 0x48, 0xA8, 0xAC, 0xD2, 0x60,
]);
pub const AUDIO_EFFECT_ECHO_CANCELLATION: Guid = Guid(0x6F64_ADBE, 0x8211, 0x11E2, [
   0x8C, 0x70, 0x2C, 0x27, 0xD7, 0xF0, 0x01, 0xFA,
]);
pub const AUDIO_EFFECT_NOISE_SUPPRESSION: Guid = Guid(0x6F64_ADBF, 0x8211, 0x11E2, [
   0x8C, 0x70, 0x2C, 0x27, 0xD7, 0xF0, 0x01, 0xFA,
]);
/// `AudioCategory_Communications`.
pub const AUDIO_CATEGORY_COMMUNICATIONS: u32 = 3;
pub const PKEY_DEVICE_FRIENDLY_NAME: PropertyKey = PropertyKey {
   fmtid: Guid(0xA45C_254E, 0xDF1C, 0x4EFD, [
      0x80, 0x20, 0x67, 0xD1, 0x46, 0xA8, 0x50, 0xE0,
   ]),
   pid:   14,
};
pub const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: Guid = Guid(0x0000_0003, 0x0000, 0x0010, [
   0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
]);

pub const MF_MT_MAJOR_TYPE: Guid = Guid(0x48EB_A18E, 0xF8C9, 0x4687, [
   0xBF, 0x11, 0x0A, 0x74, 0xC9, 0xF9, 0x6A, 0x8F,
]);
pub const MF_MT_SUBTYPE: Guid = Guid(0xF7E3_4C9A, 0x42E8, 0x4714, [
   0xB7, 0x4B, 0xCB, 0x29, 0xD7, 0x2C, 0x35, 0xE5,
]);
pub const MF_MEDIA_TYPE_AUDIO: Guid = Guid(0x7364_7561, 0x0000, 0x0010, [
   0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
]);
pub const MF_AUDIO_FORMAT_FLOAT: Guid = KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
pub const MF_MT_AUDIO_NUM_CHANNELS: Guid = Guid(0x37E4_8BF5, 0x645E, 0x4C5B, [
   0x89, 0xDE, 0xAD, 0xA9, 0xE2, 0x9B, 0x69, 0x6A,
]);
pub const MF_MT_AUDIO_SAMPLES_PER_SECOND: Guid = Guid(0x5FAE_EAE7, 0x0290, 0x4C31, [
   0x9E, 0x8A, 0xC5, 0x34, 0xF6, 0x8D, 0x9D, 0xBA,
]);
pub const MF_PD_DURATION: Guid = Guid(0x6C99_0D33, 0xBB8E, 0x477A, [
   0x85, 0x98, 0x0D, 0x5D, 0x96, 0xFC, 0xD8, 0x8A,
]);
pub const GUID_NULL: Guid = Guid(0, 0, 0, [0; 8]);

pub const CLSCTX_ALL: u32 = 0x17;
pub const COINIT_MULTITHREADED: u32 = 0;
pub const E_RENDER: u32 = 0;
pub const E_CAPTURE: u32 = 1;
pub const E_CONSOLE: u32 = 0;
pub const DEVICE_STATE_ACTIVE: u32 = 1;
pub const STGM_READ: u32 = 0;
pub const AUDCLNT_SHAREMODE_SHARED: u32 = 0;
pub const AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM: u32 = 0x8000_0000;
pub const AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY: u32 = 0x0800_0000;
pub const AUDCLNT_BUFFERFLAGS_SILENT: u32 = 0x2;
pub const MF_VERSION: u32 = 0x0002_0070;
pub const MF_SOURCE_READER_ALL_STREAMS: u32 = 0xFFFF_FFFE;
pub const MF_SOURCE_READER_FIRST_AUDIO_STREAM: u32 = 0xFFFF_FFFD;
pub const MF_SOURCE_READER_MEDIASOURCE: u32 = 0xFFFF_FFFF;
pub const MF_SOURCE_READERF_ERROR: u32 = 0x1;
pub const MF_SOURCE_READERF_ENDOFSTREAM: u32 = 0x2;

#[link(name = "ole32")]
unsafe extern "system" {
   fn CoInitializeEx(reserved: *const c_void, flags: u32) -> HResult;
   fn CoUninitialize();
   pub fn CoCreateInstance(
      clsid: *const Guid,
      outer: *mut c_void,
      context: u32,
      iid: *const Guid,
      out: *mut Com,
   ) -> HResult;
   pub fn CoTaskMemFree(ptr: *mut c_void);
   pub fn PropVariantClear(value: *mut PropVariant) -> HResult;
}

#[link(name = "kernel32")]
unsafe extern "system" {
   fn LoadLibraryW(name: *const u16) -> *mut c_void;
   fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
}

/// Method `index` of `this`'s vtable, as `F`.
///
/// # Safety
///
/// `this` is a live COM object whose method at `index` has the signature `F`.
pub unsafe fn method<F: Copy>(this: Com, index: usize) -> F {
   // SAFETY: forwarded from the caller; a vtable slot is a function pointer.
   unsafe { std::mem::transmute_copy(&*(*this).add(index)) }
}

/// An owned COM reference, released on drop.
pub struct Object(Com);

impl Object {
   /// Takes ownership of `raw`, or `None` for null.
   pub const fn new(raw: Com) -> Option<Self> {
      if raw.is_null() { None } else { Some(Self(raw)) }
   }

   pub const fn raw(&self) -> Com {
      self.0
   }
}

impl Drop for Object {
   fn drop(&mut self) {
      // SAFETY: `IUnknown::Release` is slot 2 of every COM vtable, and this
      // object owns one reference.
      unsafe { method::<unsafe extern "system" fn(Com) -> u32>(self.0, 2)(self.0) };
   }
}

/// `Err` with the `HRESULT` for a failure.
pub fn check(hr: HResult, what: &str) -> Result<(), String> {
   if hr < 0 {
      #[allow(clippy::cast_sign_loss)]
      let code = hr as u32;
      Err(format!("{what} failed ({code:#010x})"))
   } else {
      Ok(())
   }
}

/// Calls `out` with a fresh out pointer and wraps what it stored.
pub fn out_object(what: &str, call: impl FnOnce(*mut Com) -> HResult) -> Result<Object, String> {
   let mut raw: Com = ptr::null_mut();
   check(call(&raw mut raw), what)?;
   Object::new(raw).ok_or_else(|| format!("{what} returned nothing"))
}

/// COM initialised on this thread for as long as it lives.
pub struct Apartment(bool);

impl Apartment {
   pub fn enter() -> Self {
      // SAFETY: plain call; a thread already in another apartment gets
      // `RPC_E_CHANGED_MODE`, which still lets it use these objects.
      let hr = unsafe { CoInitializeEx(ptr::null(), COINIT_MULTITHREADED) };
      Self(hr >= 0)
   }
}

impl Drop for Apartment {
   fn drop(&mut self) {
      if self.0 {
         // SAFETY: balances the successful `CoInitializeEx` above.
         unsafe { CoUninitialize() };
      }
   }
}

/// `s` as a NUL-terminated UTF-16 string.
pub fn wide(s: &str) -> Vec<u16> {
   s.encode_utf16().chain(Some(0)).collect()
}

/// The NUL-terminated UTF-16 string at `ptr`.
///
/// # Safety
///
/// `ptr` is null or a readable NUL-terminated UTF-16 string.
pub unsafe fn from_wide(ptr: *const u16) -> String {
   if ptr.is_null() {
      return String::new();
   }
   let mut len = 0;
   // SAFETY: the caller promises a terminator.
   while unsafe { *ptr.add(len) } != 0 {
      len += 1;
   }
   // SAFETY: `len` units were just read.
   String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(ptr, len) })
}

type MfStartup = unsafe extern "system" fn(u32, u32) -> HResult;
type MfShutdown = unsafe extern "system" fn() -> HResult;
type MfCreateMediaType = unsafe extern "system" fn(*mut Com) -> HResult;
type MfCreateByteStreamOnStream = unsafe extern "system" fn(Com, *mut Com) -> HResult;
type MfCreateReaderFromUrl = unsafe extern "system" fn(*const u16, Com, *mut Com) -> HResult;
type MfCreateReaderFromByteStream = unsafe extern "system" fn(Com, Com, *mut Com) -> HResult;
type ShCreateMemStream = unsafe extern "system" fn(*const u8, u32) -> Com;

/// The Media Foundation and shell functions, loaded once.
pub struct Mf {
   pub startup:                 MfStartup,
   pub shutdown:                MfShutdown,
   pub create_media_type:       MfCreateMediaType,
   pub byte_stream_on_stream:   MfCreateByteStreamOnStream,
   pub reader_from_url:         MfCreateReaderFromUrl,
   pub reader_from_byte_stream: MfCreateReaderFromByteStream,
   pub mem_stream:              ShCreateMemStream,
}

fn proc(module: *mut c_void, name: &[u8]) -> Result<*mut c_void, String> {
   debug_assert_eq!(name.last(), Some(&0));
   // SAFETY: `module` is a loaded module and `name` is NUL-terminated.
   let found = unsafe { GetProcAddress(module, name.as_ptr()) };
   if found.is_null() {
      Err(format!(
         "{} is missing",
         String::from_utf8_lossy(&name[..name.len() - 1])
      ))
   } else {
      Ok(found)
   }
}

fn library(name: &str) -> Result<*mut c_void, String> {
   let wide = wide(name);
   // SAFETY: `wide` is NUL-terminated.
   let module = unsafe { LoadLibraryW(wide.as_ptr()) };
   if module.is_null() {
      Err(format!(
         "{name} is not installed (Windows N needs the Media Feature Pack)"
      ))
   } else {
      Ok(module)
   }
}

fn load_mf() -> Result<Mf, String> {
   let mfplat = library("mfplat.dll")?;
   let readwrite = library("mfreadwrite.dll")?;
   let shlwapi = library("shlwapi.dll")?;
   // SAFETY: each pointer is the export named, with the documented signature.
   unsafe {
      Ok(Mf {
         startup:                 std::mem::transmute::<*mut c_void, MfStartup>(proc(
            mfplat,
            b"MFStartup\0",
         )?),
         shutdown:                std::mem::transmute::<*mut c_void, MfShutdown>(proc(
            mfplat,
            b"MFShutdown\0",
         )?),
         create_media_type:       std::mem::transmute::<*mut c_void, MfCreateMediaType>(proc(
            mfplat,
            b"MFCreateMediaType\0",
         )?),
         byte_stream_on_stream:   std::mem::transmute::<*mut c_void, MfCreateByteStreamOnStream>(
            proc(mfplat, b"MFCreateMFByteStreamOnStream\0")?,
         ),
         reader_from_url:         std::mem::transmute::<*mut c_void, MfCreateReaderFromUrl>(proc(
            readwrite,
            b"MFCreateSourceReaderFromURL\0",
         )?),
         reader_from_byte_stream: std::mem::transmute::<*mut c_void, MfCreateReaderFromByteStream>(
            proc(readwrite, b"MFCreateSourceReaderFromByteStream\0")?,
         ),
         mem_stream:              std::mem::transmute::<*mut c_void, ShCreateMemStream>(proc(
            shlwapi,
            b"SHCreateMemStream\0",
         )?),
      })
   }
}

/// Media Foundation, or why it is unavailable.
pub fn mf() -> Result<&'static Mf, String> {
   static MF: OnceLock<Result<Mf, String>> = OnceLock::new();
   MF.get_or_init(load_mf).as_ref().map_err(Clone::clone)
}

/// Media Foundation started on this thread for as long as it lives.
pub struct MfSession(&'static Mf);

impl MfSession {
   pub fn start() -> Result<Self, String> {
      let mf = mf()?;
      // SAFETY: documented call; balanced by `MFShutdown` on drop.
      check(unsafe { (mf.startup)(MF_VERSION, 0) }, "MFStartup")?;
      Ok(Self(mf))
   }

   pub const fn mf(&self) -> &'static Mf {
      self.0
   }
}

impl Drop for MfSession {
   fn drop(&mut self) {
      // SAFETY: balances the `MFStartup` in `start`.
      unsafe { (self.0.shutdown)() };
   }
}
