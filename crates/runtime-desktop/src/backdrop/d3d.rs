//! Paints the wallpaper into Discord's window right after GPUI clears it.
//!
//! GPUI's renderer draw (hooked in `gpui_theme::radius`) clears the window's
//! render target first, through `ID3D11DeviceContext::ClearRenderTargetView`
//! for a full frame or `ID3D11DeviceContext1::ClearView` with the damaged
//! rectangles, and then draws its quads (vtable offsets `0x190` and `0x420`
//! called at `0x14ea98bfc` and `0x14ea989d2` from the draw at
//! `0x14ea985b0`, build 2.0.100825). Direct3D 11 builds each device's context
//! vtable on the heap and rewrites its entries when multithread protection
//! changes, so the vtables can't be patched; instead every `d3d11.dll`
//! function those two entries point at, read from throwaway devices of every
//! flavour and protection, is hooked at its entry. The first clear inside
//! each outermost renderer draw is then followed by one full-screen triangle
//! sampling the picture, under everything GPUI then draws.
//!
//! What the triangle binds is read first and bound again after it
//! (`Bound`), since `SwapDeviceContextState` can leave our bindings in place
//! while Discord captures or plays video on the same device.

#[cfg(all(windows, x86_desktop))]
pub use imp::{
   adopt,
   cleared_in,
   grab,
   grab_waiting,
   install,
};

/// A finished frame read back from the window, for the debug server.
#[cfg(not(all(windows, x86_desktop)))]
#[cfg_attr(not(windows), allow(dead_code))]
pub struct Grab {
   pub width:  u32,
   pub height: u32,
   pub bgra:   Vec<u8>,
}

/// Reads the window's next finished frame.
#[cfg(not(all(windows, x86_desktop)))]
#[cfg_attr(not(windows), allow(dead_code))]
pub fn grab(_timeout: std::time::Duration) -> Result<Grab, String> {
   Err("frame grabs are only hooked on Windows".to_owned())
}

/// Whether a frame grab still waits for the window's next clear.
#[cfg(not(all(windows, x86_desktop)))]
pub const fn grab_waiting() -> bool {
   false
}

/// Hooks the clears renderer `renderer`'s own context calls.
#[cfg(not(all(windows, x86_desktop)))]
#[cfg_attr(not(windows), allow(dead_code))]
pub const fn adopt(_renderer: usize) {}

/// Whether a hooked clear ran in renderer draw `serial` on this thread.
#[cfg(not(all(windows, x86_desktop)))]
pub const fn cleared_in(_serial: u64) -> bool {
   false
}

/// Hooks the clears the wallpaper is painted after.
#[cfg(not(all(windows, x86_desktop)))]
pub fn install() -> Result<(), String> {
   Err("wallpaper pictures are drawn on Windows only so far".to_owned())
}

#[cfg(all(windows, x86_desktop))]
mod imp {
   use std::{
      cell::Cell,
      ffi::{
         CStr,
         c_void,
      },
      panic::AssertUnwindSafe,
      ptr::{
         NonNull,
         null,
         null_mut,
      },
      sync::{
         Condvar,
         Mutex,
         OnceLock,
         PoisonError,
         atomic::{
            AtomicBool,
            AtomicPtr,
            AtomicU32,
            AtomicUsize,
            Ordering,
         },
      },
   };

   use phoenix_hook::Inline;
   use phoenix_themes::{
      WallpaperSize,
      decode::Picture,
      layers::LayerFill,
      length::Window,
   };

   use crate::backdrop::wallpaper::{
      self,
      Overlay,
      Shown,
   };

   type Ptr = *mut c_void;

   #[repr(C)]
   #[derive(Clone, Copy)]
   struct Guid(u32, u16, u16, [u8; 8]);

   const IID_CONTEXT1: Guid = Guid(0xbb2c_6faa, 0xb5fb, 0x4082, [
      0x8e, 0x6b, 0x38, 0x8b, 0x8c, 0xfa, 0x90, 0xe1,
   ]);
   const IID_MULTITHREAD: Guid = Guid(0x9b7e_4e00, 0x342c, 0x4106, [
      0xa1, 0x9f, 0x4f, 0x27, 0x04, 0xf6, 0x89, 0xf0,
   ]);
   const IID_RTV: Guid = Guid(0xdfdb_a067, 0x0b8d, 0x4865, [
      0x87, 0x5b, 0xd7, 0xb4, 0x51, 0x6c, 0xc1, 0x64,
   ]);
   const IID_TEXTURE2D: Guid = Guid(0x6f15_aaf2, 0xd208, 0x4e89, [
      0x9a, 0xb4, 0x48, 0x95, 0x35, 0xd3, 0x4f, 0x9c,
   ]);

   // IUnknown, ID3D11DeviceChild, ID3D11View and resources.
   const QUERY_INTERFACE: usize = 0;
   const RELEASE: usize = 2;
   const GET_DEVICE: usize = 3;
   const VIEW_GET_RESOURCE: usize = 7;
   const RTV_GET_DESC: usize = 8;
   const TEXTURE2D_GET_DESC: usize = 10;
   // ID3D11Device, ID3D11Device1.
   const CREATE_BUFFER: usize = 3;
   const CREATE_TEXTURE2D: usize = 5;
   const CREATE_SRV: usize = 7;
   const CREATE_VERTEX_SHADER: usize = 12;
   const CREATE_PIXEL_SHADER: usize = 15;
   const CREATE_BLEND_STATE: usize = 20;
   const CREATE_RASTERIZER_STATE: usize = 22;
   const CREATE_SAMPLER_STATE: usize = 23;
   const GET_FEATURE_LEVEL: usize = 37;
   // ID3D11DeviceContext, ID3D11DeviceContext1.
   const VS_SET_CONSTANT_BUFFERS: usize = 7;
   const PS_SET_SHADER_RESOURCES: usize = 8;
   const PS_SET_SHADER: usize = 9;
   const PS_SET_SAMPLERS: usize = 10;
   const VS_SET_SHADER: usize = 11;
   const DRAW: usize = 13;
   const PS_SET_CONSTANT_BUFFERS: usize = 16;
   const IA_SET_PRIMITIVE_TOPOLOGY: usize = 24;
   const OM_SET_RENDER_TARGETS: usize = 33;
   const OM_SET_BLEND_STATE: usize = 35;
   const RS_SET_STATE: usize = 43;
   const RS_SET_VIEWPORTS: usize = 44;
   const RS_SET_SCISSOR_RECTS: usize = 45;
   const UPDATE_SUBRESOURCE: usize = 48;
   const CLEAR_RENDER_TARGET_VIEW: usize = 50;
   const IA_SET_INPUT_LAYOUT: usize = 17;
   const VS_GET_CONSTANT_BUFFERS: usize = 72;
   const PS_GET_SHADER_RESOURCES: usize = 73;
   const PS_GET_SHADER: usize = 74;
   const PS_GET_SAMPLERS: usize = 75;
   const VS_GET_SHADER: usize = 76;
   const PS_GET_CONSTANT_BUFFERS: usize = 77;
   const IA_GET_INPUT_LAYOUT: usize = 78;
   const IA_GET_PRIMITIVE_TOPOLOGY: usize = 83;
   const OM_GET_RENDER_TARGETS: usize = 89;
   const OM_GET_BLEND_STATE: usize = 91;
   const RS_GET_STATE: usize = 94;
   const RS_GET_VIEWPORTS: usize = 95;
   const RS_GET_SCISSOR_RECTS: usize = 96;
   const CLEAR_VIEW: usize = 132;
   // ID3DBlob.
   const BLOB_POINTER: usize = 3;
   const BLOB_SIZE: usize = 4;
   // ID3D11Multithread.
   const SET_MULTITHREAD_PROTECTED: usize = 5;
   const GET_MULTITHREAD_PROTECTED: usize = 6;

   const SDK_VERSION: u32 = 7;
   const DRIVER_HARDWARE: u32 = 1;
   const DRIVER_WARP: u32 = 5;
   const CREATE_SINGLETHREADED: u32 = 0x1;
   const CREATE_BGRA_SUPPORT: u32 = 0x20;
   const FEATURE_LEVEL_10_0: u32 = 0xa000;
   const FORMAT_RGBA8_TYPELESS: u32 = 27;
   const FORMAT_RGBA8_UNORM: u32 = 28;
   const FORMAT_RGBA8_UNORM_SRGB: u32 = 29;
   const SRGB_FORMATS: [u32; 3] = [FORMAT_RGBA8_UNORM_SRGB, 91, 93];
   const BIND_SHADER_RESOURCE: u32 = 0x8;
   const BIND_CONSTANT_BUFFER: u32 = 0x4;
   const SRV_DIMENSION_TEXTURE2D: u32 = 4;
   const TOPOLOGY_TRIANGLE_LIST: u32 = 4;
   const BLEND_ONE: u32 = 2;
   const BLEND_INV_SRC_COLOR: u32 = 4;
   const BLEND_INV_SRC_ALPHA: u32 = 6;
   const BLEND_OP_ADD: u32 = 1;
   const FILTER_LINEAR: u32 = 0x15;
   const ADDRESS_CLAMP: u32 = 3;
   const COMPARISON_NEVER: u32 = 1;
   const FILL_SOLID: u32 = 3;
   const CULL_NONE: u32 = 1;
   /// Damaged rectangles painted one by one; more paint the whole target.
   const MAX_RECTS: usize = 64;
   /// Distinct `d3d11.dll` functions hooked per method.
   const MAX_VARIANTS: usize = 8;

   const SHADER: &str = r"
cbuffer Wallpaper : register(b0) { float4 map; float4 tint; };
Texture2D picture : register(t0);
SamplerState linear_clamp : register(s0);
struct Pixel { float4 position : SV_Position; float2 uv : TEXCOORD0; };
Pixel vs_main(uint id : SV_VertexID) {
   float2 corner = float2((id << 1) & 2, id & 2);
   Pixel pixel;
   pixel.position = float4(corner.x * 2.0 - 1.0, 1.0 - corner.y * 2.0, 0.0, 1.0);
   pixel.uv = corner * map.xy + map.zw;
   return pixel;
}
float4 ps_main(Pixel pixel) : SV_Target {
   if (any(pixel.uv < 0.0) || any(pixel.uv > 1.0)) return float4(0.0, 0.0, 0.0, 0.0);
   return picture.SampleLevel(linear_clamp, pixel.uv, 0.0) * tint.x;
}
";

   #[repr(C)]
   #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
   pub struct Rect {
      pub left:   i32,
      pub top:    i32,
      pub right:  i32,
      pub bottom: i32,
   }

   #[repr(C)]
   #[derive(Default)]
   struct Texture2dDesc {
      width:           u32,
      height:          u32,
      mip_levels:      u32,
      array_size:      u32,
      format:          u32,
      sample_count:    u32,
      sample_quality:  u32,
      usage:           u32,
      bind_flags:      u32,
      cpu_access:      u32,
      misc_flags:      u32,
   }

   #[repr(C)]
   #[derive(Default)]
   struct ViewDesc {
      format:    u32,
      dimension: u32,
      detail:    [u32; 4],
   }

   #[repr(C)]
   struct SubresourceData {
      bytes:       *const c_void,
      pitch:       u32,
      slice_pitch: u32,
   }

   #[repr(C)]
   struct BufferDesc {
      byte_width:   u32,
      usage:        u32,
      bind_flags:   u32,
      cpu_access:   u32,
      misc_flags:   u32,
      struct_bytes: u32,
   }

   #[repr(C)]
   #[derive(Clone, Copy)]
   struct TargetBlend {
      enable:          i32,
      src:             u32,
      dest:            u32,
      op:              u32,
      src_alpha:       u32,
      dest_alpha:      u32,
      op_alpha:        u32,
      write_mask:      u8,
   }

   #[repr(C)]
   struct BlendDesc {
      alpha_to_coverage: i32,
      independent:       i32,
      targets:           [TargetBlend; 8],
   }

   #[repr(C)]
   struct SamplerDesc {
      filter:     u32,
      address:    [u32; 3],
      lod_bias:   f32,
      anisotropy: u32,
      comparison: u32,
      border:     [f32; 4],
      min_lod:    f32,
      max_lod:    f32,
   }

   #[repr(C)]
   struct RasterizerDesc {
      fill:              u32,
      cull:              u32,
      front_ccw:         i32,
      depth_bias:        i32,
      depth_bias_clamp:  f32,
      slope_bias:        f32,
      depth_clip:        i32,
      scissor:           i32,
      multisample:       i32,
      antialiased_lines: i32,
   }

   #[repr(C)]
   #[derive(Clone, Copy, Default)]
   struct Viewport {
      x:         f32,
      y:         f32,
      width:     f32,
      height:    f32,
      min_depth: f32,
      max_depth: f32,
   }

   /// The shader's constant buffer.
   #[repr(C)]
   #[derive(Clone, Copy, Debug, PartialEq)]
   struct Constants {
      /// `uv = corner * map.xy + map.zw` over the full-screen triangle.
      map:  [f32; 4],
      /// `x` is the opacity.
      tint: [f32; 4],
   }

   #[link(name = "kernel32")]
   unsafe extern "system" {
      fn LoadLibraryW(name: *const u16) -> *mut c_void;
      fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
   }

   type CreateDevice = unsafe extern "system" fn(
      Ptr,
      u32,
      Ptr,
      u32,
      *const u32,
      u32,
      u32,
      *mut Ptr,
      *mut u32,
      *mut Ptr,
   ) -> i32;
   type Compile = unsafe extern "system" fn(
      *const c_void,
      usize,
      *const u8,
      *const c_void,
      Ptr,
      *const u8,
      *const u8,
      u32,
      u32,
      *mut Ptr,
      *mut Ptr,
   ) -> i32;
   type ClearRtv = unsafe extern "system" fn(Ptr, Ptr, *const [f32; 4]);
   type ClearView = unsafe extern "system" fn(Ptr, Ptr, *const [f32; 4], *const Rect, u32);

   /// Reads COM method `index` of `obj` as a function of the given shape and
   /// calls it with `obj` first.
   macro_rules! com {
      ($obj:expr, $index:expr, ($($ty:ty),*) $(-> $ret:ty)?, $($arg:expr),* $(,)?) => {{
         let obj: Ptr = $obj;
         let function: unsafe extern "system" fn(Ptr $(, $ty)*) $(-> $ret)? =
            std::mem::transmute::<*const c_void, _>(method(obj, $index));
         function(obj $(, $arg)*)
      }};
   }

   /// Entry `index` of `obj`'s vtable.
   ///
   /// # Safety
   ///
   /// `obj` is a live COM object with at least `index + 1` methods.
   unsafe fn method(obj: Ptr, index: usize) -> *const c_void {
      // SAFETY: forwarded from the caller.
      unsafe { *(*obj.cast::<*const *const c_void>()).add(index) }
   }

   /// An owned COM reference, released when dropped.
   struct Com(Ptr);

   // SAFETY: Direct3D 11 objects are free-threaded; only the immediate
   // context isn't, and it is used on the thread that drew with it.
   unsafe impl Send for Com {}

   impl Com {
      const fn new(ptr: Ptr) -> Option<Self> {
         if ptr.is_null() { None } else { Some(Self(ptr)) }
      }

      const fn get(&self) -> Ptr {
         self.0
      }

      /// `QueryInterface` for `iid`.
      fn query(&self, iid: &Guid) -> Option<Self> {
         let mut out = null_mut();
         // SAFETY: a live COM object; IUnknown's first method.
         let hr = unsafe {
            com!(self.0, QUERY_INTERFACE, (*const Guid, *mut Ptr) -> i32, iid, &raw mut out)
         };
         if hr < 0 { None } else { Self::new(out) }
      }
   }

   impl Drop for Com {
      fn drop(&mut self) {
         // SAFETY: this holds one reference.
         unsafe { com!(self.0, RELEASE, () -> u32,) };
      }
   }

   fn wide(text: &str) -> Vec<u16> {
      text.encode_utf16().chain(std::iter::once(0)).collect()
   }

   /// Export `name` of system DLL `dll`, loading it when needed.
   fn export(dll: &str, name: &CStr) -> Result<*mut c_void, String> {
      let file = wide(dll);
      // SAFETY: a NUL-terminated name of a DLL Windows ships.
      let module = unsafe { LoadLibraryW(file.as_ptr()) };
      if module.is_null() {
         return Err(format!("{dll} didn't load"));
      }
      // SAFETY: a loaded module and a NUL-terminated name.
      let found = unsafe { GetProcAddress(module, name.as_ptr().cast()) };
      if found.is_null() {
         return Err(format!("{dll} has no {}", name.to_string_lossy()));
      }
      Ok(found)
   }

   /// Set once the clears are hooked; a failure is tried again.
   static INSTALLED: OnceLock<()> = OnceLock::new();
   static GPU: Mutex<Option<Gpu>> = Mutex::new(None);
   /// Compiled `(vertex, pixel)` shader bytecode.
   type Shaders = (Vec<u8>, Vec<u8>);
   static BYTECODE: OnceLock<Result<Shaders, String>> = OnceLock::new();

   thread_local! {
      /// The renderer draw this thread last painted after a clear in.
      static CLEARED: Cell<u64> = const { Cell::new(0) };
      /// The last draw whose first clear a waiting grab looked at.
      static WARMED: Cell<u64> = const { Cell::new(0) };
      /// A renderer draw serial for tests, which run no renderer.
      #[cfg(test)]
      static TEST_DRAW: Cell<Option<u64>> = const { Cell::new(None) };
   }

   fn draw_serial() -> Option<u64> {
      #[cfg(test)]
      if let Some(serial) = TEST_DRAW.get() {
         return Some(serial);
      }
      crate::gpui_theme::renderer_draw()
   }

   /// Whether a hooked clear ran in renderer draw `serial` on this thread.
   pub fn cleared_in(serial: u64) -> bool {
      CLEARED.get() == serial
   }

   /// One detour per hooked function, each calling the original sunhook
   /// stored in its own slot.
   macro_rules! detours {
      ($($rtv:ident, $view:ident, $index:literal;)*) => {
         static RTV_ORIGINALS: [AtomicPtr<c_void>; MAX_VARIANTS] =
            [const { AtomicPtr::new(null_mut()) }; MAX_VARIANTS];
         static VIEW_ORIGINALS: [AtomicPtr<c_void>; MAX_VARIANTS] =
            [const { AtomicPtr::new(null_mut()) }; MAX_VARIANTS];
         $(
            unsafe extern "system" fn $rtv(context: Ptr, rtv: Ptr, color: *const [f32; 4]) {
               // SAFETY: sunhook stores the original's entry before the jump.
               unsafe { cleared_rtv(&RTV_ORIGINALS[$index], context, rtv, color) };
            }

            unsafe extern "system" fn $view(
               context: Ptr,
               view: Ptr,
               color: *const [f32; 4],
               rects: *const Rect,
               count: u32,
            ) {
               // SAFETY: as above.
               unsafe { cleared_view(&VIEW_ORIGINALS[$index], context, view, color, rects, count) };
            }
         )*
         const RTV_DETOURS: [ClearRtv; MAX_VARIANTS] = [$($rtv),*];
         const VIEW_DETOURS: [ClearView; MAX_VARIANTS] = [$($view),*];
      };
   }

   detours! {
      rtv_0, view_0, 0;
      rtv_1, view_1, 1;
      rtv_2, view_2, 2;
      rtv_3, view_3, 3;
      rtv_4, view_4, 4;
      rtv_5, view_5, 5;
      rtv_6, view_6, 6;
      rtv_7, view_7, 7;
   }

   /// Runs the original `ClearRenderTargetView`, then [`after_clear`].
   ///
   /// # Safety
   ///
   /// `original` holds the hooked function's entry, and the rest is what
   /// Direct3D passed.
   unsafe fn cleared_rtv(
      original: &AtomicPtr<c_void>,
      context: Ptr,
      rtv: Ptr,
      color: *const [f32; 4],
   ) {
      let _ = std::panic::catch_unwind(AssertUnwindSafe(|| before_clear(context, rtv)));
      let entry = original.load(Ordering::Acquire);
      if !entry.is_null() {
         // SAFETY: the function hooked, called with what was passed.
         unsafe { std::mem::transmute::<Ptr, ClearRtv>(entry)(context, rtv, color) };
      }
      let _ = std::panic::catch_unwind(AssertUnwindSafe(|| after_clear(context, rtv, &[])));
   }

   /// Runs the original `ClearView`, then [`after_clear`] for render targets.
   ///
   /// # Safety
   ///
   /// As for [`cleared_rtv`].
   unsafe fn cleared_view(
      original: &AtomicPtr<c_void>,
      context: Ptr,
      view: Ptr,
      color: *const [f32; 4],
      rects: *const Rect,
      count: u32,
   ) {
      let _ = std::panic::catch_unwind(AssertUnwindSafe(|| {
         if GRAB_WANTED.load(Ordering::Acquire) && !view.is_null() {
            let view = std::mem::ManuallyDrop::new(Com(view));
            if let Some(rtv) = view.query(&IID_RTV) {
               before_clear(context, rtv.get());
            }
         }
      }));
      let entry = original.load(Ordering::Acquire);
      if !entry.is_null() {
         // SAFETY: the function hooked, called with what was passed.
         unsafe {
            std::mem::transmute::<Ptr, ClearView>(entry)(context, view, color, rects, count);
         };
      }
      let _ = std::panic::catch_unwind(AssertUnwindSafe(|| {
         if draw_serial().is_none() || view.is_null() {
            return;
         }
         let count = count as usize;
         let rects = if rects.is_null() || count == 0 || count > MAX_RECTS {
            &[][..]
         } else {
            // SAFETY: ClearView read `count` rectangles from `rects`.
            unsafe { std::slice::from_raw_parts(rects, count) }
         };
         // ClearView takes any view; only render targets are painted.
         let view = std::mem::ManuallyDrop::new(Com(view));
         if let Some(rtv) = view.query(&IID_RTV) {
            after_clear(context, rtv.get(), rects);
         }
      }));
   }

   /// A finished frame read back from the window's buffer: premultiplied
   /// BGRA rows, top first.
   pub struct Grab {
      pub width:  u32,
      pub height: u32,
      pub bgra:   Vec<u8>,
   }

   static GRAB_WANTED: AtomicBool = AtomicBool::new(false);
   /// Whole-window draws still to run before a grab reads the buffer.
   static GRAB_WARMING: AtomicU32 = AtomicU32::new(0);
   /// Buffers the window's draws take turns in.
   const BUFFERS: u32 = 3;
   static GRABBED: Mutex<Option<Result<Grab, String>>> = Mutex::new(None);
   static GRAB_READY: Condvar = Condvar::new();

   #[repr(C)]
   struct MappedSubresource {
      data:        *mut u8,
      pitch:       u32,
      depth_pitch: u32,
   }

   /// Reads the window's buffer at the start of its next draw, which still
   /// holds a whole earlier frame, asking for frames until one comes or
   /// `timeout` passes.
   pub fn grab(timeout: std::time::Duration) -> Result<Grab, String> {
      // One frame is handed over at a time.
      static TURN: Mutex<()> = Mutex::new(());
      let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
      // Without a wallpaper nothing has hooked the clears yet.
      install()?;
      crate::frames::set_grab_frames(true);
      let grabbed = next_frame(timeout);
      crate::frames::set_grab_frames(false);
      grabbed
   }

   fn next_frame(timeout: std::time::Duration) -> Result<Grab, String> {
      let deadline = std::time::Instant::now() + timeout;
      GRABBED.lock().unwrap_or_else(PoisonError::into_inner).take();
      // The buffer read is an earlier frame's, and without a wallpaper draws
      // only cover what changed, so each gets one whole new frame first.
      GRAB_WARMING.store(BUFFERS, Ordering::Release);
      GRAB_WANTED.store(true, Ordering::Release);
      loop {
         // A plain request waits for the next input while nothing moves.
         crate::modal::force_redraw();
         let now = std::time::Instant::now();
         if now >= deadline {
            GRAB_WANTED.store(false, Ordering::Release);
            return GRABBED
               .lock()
               .unwrap_or_else(PoisonError::into_inner)
               .take()
               .unwrap_or_else(|| Err("the window drew no frame in time".to_owned()));
         }
         let wait = (deadline - now).min(std::time::Duration::from_millis(100));
         let mut slot = GRABBED.lock().unwrap_or_else(PoisonError::into_inner);
         if let Some(done) = slot.take() {
            return done;
         }
         (slot, _) = GRAB_READY.wait_timeout(slot, wait).unwrap_or_else(PoisonError::into_inner);
         if let Some(done) = slot.take() {
            return done;
         }
      }
   }

   /// Whether a frame grab still waits for the window's next clear.
   pub fn grab_waiting() -> bool {
      GRAB_WANTED.load(Ordering::Acquire)
   }

   /// Copies the window's buffer out before the first clear of a draw, when
   /// a grab is waiting.
   fn before_clear(context: Ptr, rtv: Ptr) {
      if rtv.is_null() || !GRAB_WANTED.load(Ordering::Acquire) {
         return;
      }
      let Some(serial) = draw_serial() else {
         return;
      };
      if CLEARED.get() == serial || !is_back_buffer(rtv) || !themed_target() {
         return;
      }
      if WARMED.replace(serial) == serial {
         return;
      }
      if GRAB_WARMING.load(Ordering::Acquire) > 0 {
         GRAB_WARMING.fetch_sub(1, Ordering::AcqRel);
         return;
      }
      if !GRAB_WANTED.swap(false, Ordering::AcqRel) {
         return;
      }
      let done = read_back(context, rtv);
      // A flip-discard buffer can come back empty before its clear; try the
      // next frame instead of handing out a blank picture.
      if done.as_ref().is_ok_and(|grab| grab.bgra.iter().all(|&byte| byte == 0)) {
         GRAB_WANTED.store(true, Ordering::Release);
         return;
      }
      *GRABBED.lock().unwrap_or_else(PoisonError::into_inner) = Some(done);
      GRAB_READY.notify_all();
   }

   fn read_back(context: Ptr, rtv: Ptr) -> Result<Grab, String> {
      const MAP: usize = 14;
      const UNMAP: usize = 15;
      const COPY_RESOURCE: usize = 47;
      const MAP_READ: u32 = 1;
      const USAGE_STAGING: u32 = 3;
      const CPU_READ: u32 = 0x20000;
      const FORMATS_BGRA: [u32; 2] = [87, 91];
      const FORMATS_RGBA: [u32; 2] = [28, 29];
      let rtv = std::mem::ManuallyDrop::new(Com(rtv));
      let (mut resource, mut device) = (null_mut(), null_mut());
      // SAFETY: ID3D11View and ID3D11DeviceChild methods on the live view,
      // each AddRef-ing what it hands out.
      unsafe {
         com!(rtv.get(), VIEW_GET_RESOURCE, (*mut Ptr), &raw mut resource);
         com!(rtv.get(), GET_DEVICE, (*mut Ptr), &raw mut device);
      }
      let resource = Com::new(resource).ok_or("the view has no texture")?;
      let device = Com::new(device).ok_or("the view has no device")?;
      let mut desc = Texture2dDesc::default();
      // SAFETY: the back buffer is a 2D texture; GetDesc fills `desc`.
      unsafe { com!(resource.get(), TEXTURE2D_GET_DESC, (*mut Texture2dDesc), &raw mut desc) };
      let swap = if FORMATS_BGRA.contains(&desc.format) {
         false
      } else if FORMATS_RGBA.contains(&desc.format) {
         true
      } else {
         return Err(format!("the window's format {} isn't 8-bit colour", desc.format));
      };
      if desc.sample_count != 1 || desc.width == 0 || desc.height == 0 {
         return Err("the window's buffer is multisampled or empty".to_owned());
      }
      let staging_desc = Texture2dDesc {
         width: desc.width,
         height: desc.height,
         mip_levels: 1,
         array_size: 1,
         format: desc.format,
         sample_count: 1,
         usage: USAGE_STAGING,
         cpu_access: CPU_READ,
         ..Texture2dDesc::default()
      };
      let mut out = null_mut();
      // SAFETY: a description and out pointer for the call.
      let hr = unsafe {
         com!(
            device.get(),
            CREATE_TEXTURE2D,
            (*const Texture2dDesc, *const SubresourceData, *mut Ptr) -> i32,
            &raw const staging_desc,
            null(),
            &raw mut out,
         )
      };
      let staging = created(hr, out, "grab texture")?;
      let mut mapped = MappedSubresource {
         data:        null_mut(),
         pitch:       0,
         depth_pitch: 0,
      };
      // SAFETY: the drawing thread's own context copies between two textures
      // of one size and format, then maps the CPU-readable one.
      let hr = unsafe {
         com!(context, COPY_RESOURCE, (Ptr, Ptr), staging.get(), resource.get());
         com!(
            context,
            MAP,
            (Ptr, u32, u32, u32, *mut MappedSubresource) -> i32,
            staging.get(),
            0,
            MAP_READ,
            0,
            &raw mut mapped,
         )
      };
      if hr < 0 || mapped.data.is_null() {
         return Err(format!("mapping the grab failed: {hr:#x}"));
      }
      let (width, height) = (desc.width as usize, desc.height as usize);
      let mut bgra = Vec::with_capacity(width * height * 4);
      for row in 0..height {
         // SAFETY: the mapped texture holds `height` rows `pitch` apart, each
         // at least `width` pixels long.
         let line = unsafe {
            std::slice::from_raw_parts(mapped.data.add(row * mapped.pitch as usize), width * 4)
         };
         bgra.extend_from_slice(line);
      }
      // SAFETY: unmaps what was mapped above.
      unsafe { com!(context, UNMAP, (Ptr, u32), staging.get(), 0) };
      if swap {
         for pixel in bgra.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
         }
      }
      Ok(Grab {
         width: desc.width,
         height: desc.height,
         bgra,
      })
   }

   /// Paints the picture after the first clear of an outermost renderer
   /// draw.
   fn after_clear(context: Ptr, rtv: Ptr, rects: &[Rect]) {
      let Some(serial) = draw_serial() else {
         return;
      };
      if rtv.is_null() {
         return;
      }
      // GPUI also clears its atlases and offscreen layers mid-draw; only the
      // swap chain's buffer is the window itself.
      if !is_back_buffer(rtv) {
         return;
      }
      if CLEARED.get() == serial {
         return;
      }
      CLEARED.set(serial);
      // Discord's in-game overlay is its own window drawn by this renderer;
      // it stays see-through over the game.
      if !themed_target() {
         return;
      }
      let Some(shown) = wallpaper::shown() else {
         if let Some(gpu) = GPU.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
            gpu.textures.clear();
         }
         return;
      };
      match paint(context, rtv, rects, &shown) {
         Ok(()) => wallpaper::painted(shown.generation),
         Err(why) => wallpaper::paint_failed(shown.generation, &why),
      }
   }

   /// The functions a throwaway device's immediate context clears through,
   /// with multithread protection as made, on and off: `(ClearRenderTargetView,
   /// ClearView)` pairs read while the device lives.
   fn clears_of(create: CreateDevice, driver: u32, flags: u32) -> Vec<(usize, usize)> {
      let (mut device, mut context, mut level) = (null_mut(), null_mut(), 0u32);
      // SAFETY: D3D11CreateDevice with out pointers that live for the call.
      let hr = unsafe {
         create(
            null_mut(),
            driver,
            null_mut(),
            flags,
            null(),
            0,
            SDK_VERSION,
            &raw mut device,
            &raw mut level,
            &raw mut context,
         )
      };
      let (Some(_device), Some(context)) = (Com::new(device), Com::new(context)) else {
         log::info!("backdrop: no Direct3D device of driver {driver} flags {flags:#x} ({hr:#x})");
         return Vec::new();
      };
      let read = |context: &Com| {
         let context1 = context.query(&IID_CONTEXT1)?;
         // SAFETY: a live context; IUnknown's first method.
         let query = unsafe { method(context1.get(), QUERY_INTERFACE) } as usize;
         let mut queries = CONTEXT_QUERIES.lock().unwrap_or_else(PoisonError::into_inner);
         if !queries.contains(&query) {
            queries.push(query);
         }
         drop(queries);
         // SAFETY: both are live contexts with the full method tables.
         unsafe {
            Some((
               method(context.get(), CLEAR_RENDER_TARGET_VIEW) as usize,
               method(context1.get(), CLEAR_VIEW) as usize,
            ))
         }
      };
      let mut found: Vec<(usize, usize)> = read(&context).into_iter().collect();
      if flags & CREATE_SINGLETHREADED == 0
         && let Some(multithread) = context.query(&IID_MULTITHREAD)
      {
         // SAFETY: ID3D11Multithread::GetMultithreadProtected, to put it back.
         let was = unsafe { com!(multithread.get(), GET_MULTITHREAD_PROTECTED, () -> i32,) };
         for protect in [1i32, 0, was] {
            // SAFETY: ID3D11Multithread::SetMultithreadProtected.
            unsafe { com!(multithread.get(), SET_MULTITHREAD_PROTECTED, (i32) -> i32, protect) };
            found.extend(read(&context));
         }
      }
      found
   }

   /// Whether `addr` is in `d3d11.dll`.
   fn in_d3d11(addr: usize) -> bool {
      #[link(name = "kernel32")]
      unsafe extern "system" {
         fn GetModuleHandleExW(flags: u32, name: *const u16, module: *mut Ptr) -> i32;
         fn GetModuleHandleW(name: *const u16) -> Ptr;
      }
      const FROM_ADDRESS: u32 = 0x4;
      const UNCHANGED_REFCOUNT: u32 = 0x2;
      let mut module = null_mut();
      // SAFETY: lookups with an out pointer that lives for the call.
      unsafe {
         GetModuleHandleExW(
            FROM_ADDRESS | UNCHANGED_REFCOUNT,
            std::ptr::with_exposed_provenance::<u16>(addr),
            &raw mut module,
         ) != 0
            && !module.is_null()
            && module == GetModuleHandleW(wide("d3d11.dll").as_ptr())
      }
   }

   /// The functions hooked so far per method, `(ClearRenderTargetView,
   /// ClearView)`, each in the detour slot of its index.
   static HOOKED: Mutex<(Vec<usize>, Vec<usize>)> = Mutex::new((Vec::new(), Vec::new()));

   /// Hooks each of `functions` not in `hooked` with the next free detour.
   fn hook_all(
      functions: &[usize],
      hooked: &mut Vec<usize>,
      detours: &[usize; MAX_VARIANTS],
      originals: &'static [AtomicPtr<c_void>; MAX_VARIANTS],
      what: &str,
   ) -> usize {
      let mut count = 0;
      for &function in functions {
         if hooked.contains(&function) {
            continue;
         }
         let index = hooked.len();
         if index == MAX_VARIANTS {
            log::warn!("backdrop: {what} at {function:#x} left alone, every detour is taken");
            continue;
         }
         if !in_d3d11(function) {
            log::warn!("backdrop: {what} at {function:#x} is outside d3d11.dll, left alone");
            continue;
         }
         let target = NonNull::new(std::ptr::with_exposed_provenance_mut::<c_void>(function));
         let detour = NonNull::new(std::ptr::with_exposed_provenance_mut::<c_void>(detours[index]));
         let (Some(target), Some(detour)) = (target, detour) else {
            continue;
         };
         // SAFETY: `function` is a d3d11.dll method of the detour's exact
         // signature, and the detour reads its original from the slot sunhook
         // fills before the jump goes in.
         match unsafe { Inline::attach_into(target, detour, &originals[index]) } {
            Ok(_) => {
               hooked.push(function);
               count += 1;
            },
            Err(err) => log::warn!("backdrop: hooking {what} at {function:#x}: {err}"),
         }
      }
      count
   }

   /// Hooks `(ClearRenderTargetView, ClearView)` functions not hooked yet.
   fn hook_clears(rtvs: &[usize], views: &[usize]) -> (usize, usize) {
      let rtv_detours = RTV_DETOURS.map(|detour| detour as *const () as usize);
      let view_detours = VIEW_DETOURS.map(|detour| detour as *const () as usize);
      let mut hooked = HOOKED.lock().unwrap_or_else(PoisonError::into_inner);
      let (rtv_hooked, view_hooked) = &mut *hooked;
      let counts = (
         hook_all(rtvs, rtv_hooked, &rtv_detours, &RTV_ORIGINALS, "ClearRenderTargetView"),
         hook_all(views, view_hooked, &view_detours, &VIEW_ORIGINALS, "ClearView"),
      );
      drop(hooked);
      counts
   }

   /// Whether `len` bytes at `addr` are committed, readable memory.
   fn readable(addr: usize, len: usize) -> bool {
      #[repr(C)]
      struct Basic {
         base: usize,
         allocation_base: usize,
         allocation_protect: u32,
         partition: u16,
         region_size: usize,
         state: u32,
         protect: u32,
         kind: u32,
      }
      #[link(name = "kernel32")]
      unsafe extern "system" {
         fn VirtualQuery(addr: *const c_void, info: *mut Basic, len: usize) -> usize;
      }
      const COMMIT: u32 = 0x1000;
      const READABLE: u32 = 0x02 | 0x04 | 0x08 | 0x20 | 0x40 | 0x80;
      const GUARD: u32 = 0x100;
      if !(0x10000..0x7fff_ffff_0000).contains(&addr) || !addr.is_multiple_of(8) {
         return false;
      }
      // SAFETY: zeroed is a valid `Basic`, filled in by VirtualQuery.
      let mut info: Basic = unsafe { std::mem::zeroed() };
      // SAFETY: an out pointer of the size passed.
      let got = unsafe {
         VirtualQuery(
            std::ptr::with_exposed_provenance(addr),
            &raw mut info,
            size_of::<Basic>(),
         )
      };
      got != 0
         && info.state == COMMIT
         && info.protect & READABLE != 0
         && info.protect & GUARD == 0
         && addr + len <= info.base + info.region_size
   }

   /// The `QueryInterface` functions throwaway immediate contexts have, which
   /// tell a context in the renderer apart from anything else.
   static CONTEXT_QUERIES: Mutex<Vec<usize>> = Mutex::new(Vec::new());
   /// Where in GPUI's renderer its `ID3D11DeviceContext1` sits, once found.
   static CONTEXT_AT: AtomicUsize = AtomicUsize::new(0);
   /// Renderers searched for it, so a layout without one stops costing.
   static SEARCHES: AtomicU32 = AtomicU32::new(0);
   /// The clears the context called through at the last draw.
   static SEEN: (AtomicUsize, AtomicUsize) = (AtomicUsize::new(0), AtomicUsize::new(0));

   /// How far into the renderer its context is looked for.
   const RENDERER_SPAN: usize = 0x2000;

   /// The offset of the first pointer in `renderer` to a Direct3D 11
   /// immediate context, found with `QueryInterface`.
   fn find_context(renderer: usize) -> Option<usize> {
      let queries = CONTEXT_QUERIES.lock().unwrap_or_else(PoisonError::into_inner).clone();
      if queries.is_empty() {
         return None;
      }
      let span = (0..=RENDERER_SPAN)
         .rev()
         .step_by(8)
         .find(|&span| readable(renderer, span))?;
      (0..span).step_by(8).find(|&offset| {
         // SAFETY: `renderer..renderer + span` is readable.
         let object = unsafe { std::ptr::with_exposed_provenance::<usize>(renderer + offset).read() };
         if !readable(object, 8) {
            return false;
         }
         // SAFETY: checked readable just above.
         let table = unsafe { std::ptr::with_exposed_provenance::<usize>(object).read() };
         if !readable(table, (CLEAR_VIEW + 1) * 8) {
            return false;
         }
         // SAFETY: as above.
         let query = unsafe { std::ptr::with_exposed_provenance::<usize>(table).read() };
         if !queries.contains(&query) {
            return false;
         }
         let object = Com(std::ptr::with_exposed_provenance_mut(object));
         let found = object.query(&IID_CONTEXT1).is_some_and(|context1| context1.get() == object.get());
         // The renderer holds this reference; it isn't ours to release.
         std::mem::forget(object);
         found
      })
   }

   /// Hooks the clear functions renderer `renderer`'s own immediate context
   /// calls through. Direct3D 11 swaps a context's "amortized" entries for
   /// specialized ones while it draws, which no throwaway device shows, so
   /// this runs as each outermost renderer draw starts and ends, on the
   /// drawing thread, and hooks every new entry it sees.
   pub fn adopt(renderer: usize) {
      if INSTALLED.get().is_none() || renderer == 0 {
         return;
      }
      let mut at = CONTEXT_AT.load(Ordering::Relaxed);
      if at == 0 {
         if SEARCHES.fetch_add(1, Ordering::Relaxed) >= 4 {
            return;
         }
         let Some(found) = find_context(renderer) else {
            log::warn!("backdrop: no Direct3D context found in the renderer");
            return;
         };
         at = found;
         CONTEXT_AT.store(at, Ordering::Relaxed);
         log::info!("backdrop: renderer context at +{at:#x}");
      }
      // SAFETY: the renderer is mid-draw and holds its context at `at`.
      let context = unsafe { std::ptr::with_exposed_provenance::<Ptr>(renderer + at).read() };
      if context.is_null() {
         return;
      }
      // SAFETY: a live ID3D11DeviceContext1, whose table has both methods.
      let (rtv, view) = unsafe {
         (method(context, CLEAR_RENDER_TARGET_VIEW) as usize, method(context, CLEAR_VIEW) as usize)
      };
      if SEEN.0.load(Ordering::Relaxed) == rtv && SEEN.1.load(Ordering::Relaxed) == view {
         return;
      }
      let (rtvs, views) = hook_clears(&[rtv], &[view]);
      if rtvs + views > 0 {
         log::info!("backdrop: hooked the renderer's own clears ({rtv:#x}, {view:#x})");
         // Clears before this one missed the picture; draw all of it again.
         if wallpaper::shown().is_some() {
            crate::mana_theme::repaint_all();
         }
      }
      SEEN.0.store(rtv, Ordering::Relaxed);
      SEEN.1.store(view, Ordering::Relaxed);
   }

   fn install_once() -> Result<(), String> {
      let create = export("d3d11.dll", c"D3D11CreateDevice")?;
      // SAFETY: D3D11CreateDevice has this documented signature.
      let create = unsafe { std::mem::transmute::<*mut c_void, CreateDevice>(create) };
      let mut found = Vec::new();
      for driver in [DRIVER_HARDWARE, DRIVER_WARP] {
         for flags in [CREATE_BGRA_SUPPORT, CREATE_BGRA_SUPPORT | CREATE_SINGLETHREADED] {
            found.extend(clears_of(create, driver, flags));
         }
      }
      let distinct = |pick: fn(&(usize, usize)) -> usize| {
         let mut list: Vec<usize> = found.iter().map(pick).collect();
         list.sort_unstable();
         list.dedup();
         list
      };
      let (rtvs, views) = (distinct(|pair| pair.0), distinct(|pair| pair.1));
      if rtvs.is_empty() {
         return Err("no Direct3D 11 device could be made to find its clears".to_owned());
      }
      let (rtv, view) = hook_clears(&rtvs, &views);
      if rtv == 0 {
         return Err("ClearRenderTargetView couldn't be hooked".to_owned());
      }
      log::info!(
         "backdrop: hooked {rtv}/{} ClearRenderTargetView and {view}/{} ClearView in d3d11.dll",
         rtvs.len(),
         views.len()
      );
      Ok(())
   }

   /// Hooks the clears the wallpaper is painted after, once.
   pub fn install() -> Result<(), String> {
      static INSTALLING: Mutex<()> = Mutex::new(());
      let _installing = INSTALLING.lock().unwrap_or_else(PoisonError::into_inner);
      if INSTALLED.get().is_none() {
         install_once()?;
         let _ = INSTALLED.set(());
      }
      Ok(())
   }

   /// Compiles the shader pair with the system's `d3dcompiler_47.dll`.
   fn compile() -> Result<Shaders, String> {
      let compile = export("d3dcompiler_47.dll", c"D3DCompile")?;
      // SAFETY: D3DCompile has this documented signature.
      let compile = unsafe { std::mem::transmute::<*mut c_void, Compile>(compile) };
      let one = |entry: &CStr, target: &CStr| -> Result<Vec<u8>, String> {
         let (mut code, mut errors) = (null_mut(), null_mut());
         // SAFETY: the source and NUL-terminated names live for the call.
         let hr = unsafe {
            compile(
               SHADER.as_ptr().cast(),
               SHADER.len(),
               c"wallpaper".as_ptr().cast(),
               null(),
               null_mut(),
               entry.as_ptr().cast(),
               target.as_ptr().cast(),
               0,
               0,
               &raw mut code,
               &raw mut errors,
            )
         };
         let blob_bytes = |blob: &Com| {
            // SAFETY: ID3DBlob's pointer and size describe its bytes.
            unsafe {
               let ptr = com!(blob.get(), BLOB_POINTER, () -> *const u8,);
               let len = com!(blob.get(), BLOB_SIZE, () -> usize,);
               std::slice::from_raw_parts(ptr, len).to_vec()
            }
         };
         let errors = Com::new(errors).map(|blob| blob_bytes(&blob));
         match Com::new(code) {
            Some(code) if hr >= 0 => Ok(blob_bytes(&code)),
            _ => {
               Err(format!(
                  "the wallpaper shader didn't compile ({hr:#x}): {}",
                  errors.map_or_else(String::new, |text| String::from_utf8_lossy(&text)
                     .trim_end_matches('\0')
                     .to_owned())
               ))
            },
         }
      };
      Ok((one(c"vs_main", c"vs_4_0")?, one(c"ps_main", c"ps_4_0")?))
   }

   /// A picture's frame on the GPU.
   struct Texture {
      generation: u64,
      frame:      usize,
      srgb:       bool,
      image:      Com,
      srv:        Com,
   }

   /// What painting needs on one device.
   struct Gpu {
      device:   Com,
      vs:       Com,
      ps:       Com,
      sampler:  Com,
      blend:    Com,
      /// `mix-blend-mode: screen`.
      screen:   Com,
      raster:   Com,
      cbuffer:  Com,
      constant: Option<Constants>,
      /// The wallpaper's, then its layers', by their place among them.
      textures: Vec<Texture>,
   }

   /// One picture of a draw.
   struct Quad {
      srv:       Ptr,
      constants: Constants,
      screen:    bool,
      /// What of the target it is kept to.
      clip:      Rect,
   }

   fn created(hr: i32, out: Ptr, what: &str) -> Result<Com, String> {
      match Com::new(out) {
         Some(com) if hr >= 0 => Ok(com),
         _ => Err(format!("Direct3D didn't create the wallpaper's {what} ({hr:#x})")),
      }
   }

   /// The sampler, blend and rasterizer states the wallpaper draws with.
   ///
   /// # Safety
   /// `d` must be a live `ID3D11Device`.
   unsafe fn fixed_states(d: Ptr) -> Result<(Com, [Com; 2], Com), String> {
      // SAFETY: ID3D11Device methods on the caller's live device, with
      // descriptions and out pointers that live for each call.
      unsafe {
         let sampler_desc = SamplerDesc {
            filter:     FILTER_LINEAR,
            address:    [ADDRESS_CLAMP; 3],
            lod_bias:   0.0,
            anisotropy: 1,
            comparison: COMPARISON_NEVER,
            border:     [0.0; 4],
            min_lod:    0.0,
            max_lod:    f32::MAX,
         };
         let mut out = null_mut();
         let hr = com!(
            d,
            CREATE_SAMPLER_STATE,
            (*const SamplerDesc, *mut Ptr) -> i32,
            &raw const sampler_desc,
            &raw mut out,
         );
         let sampler = created(hr, out, "sampler")?;
         let blend = |dest: u32| {
            let target = TargetBlend {
               enable: 1,
               src: BLEND_ONE,
               dest,
               op: BLEND_OP_ADD,
               src_alpha: BLEND_ONE,
               dest_alpha: BLEND_INV_SRC_ALPHA,
               op_alpha: BLEND_OP_ADD,
               write_mask: 0xF,
            };
            let blend_desc = BlendDesc {
               alpha_to_coverage: 0,
               independent:       0,
               targets:           [target; 8],
            };
            let mut out = null_mut();
            let hr = com!(
               d,
               CREATE_BLEND_STATE,
               (*const BlendDesc, *mut Ptr) -> i32,
               &raw const blend_desc,
               &raw mut out,
            );
            created(hr, out, "blend state")
         };
         let blends = [blend(BLEND_INV_SRC_ALPHA)?, blend(BLEND_INV_SRC_COLOR)?];
         let raster_desc = RasterizerDesc {
            fill:              FILL_SOLID,
            cull:              CULL_NONE,
            front_ccw:         0,
            depth_bias:        0,
            depth_bias_clamp:  0.0,
            slope_bias:        0.0,
            depth_clip:        1,
            scissor:           1,
            multisample:       0,
            antialiased_lines: 0,
         };
         let mut out = null_mut();
         let hr = com!(
            d,
            CREATE_RASTERIZER_STATE,
            (*const RasterizerDesc, *mut Ptr) -> i32,
            &raw const raster_desc,
            &raw mut out,
         );
         let raster = created(hr, out, "rasterizer state")?;
         Ok((sampler, blends, raster))
      }
   }

   impl Gpu {
      /// Makes everything but the texture on `device`.
      fn new(device: Com) -> Result<Self, String> {
         let (vs_code, ps_code) = BYTECODE.get_or_init(compile).clone()?;
         let d = device.get();
         // SAFETY: ID3D11Device methods on a live device, with descriptions
         // and out pointers that live for each call.
         unsafe {
            let level = com!(d, GET_FEATURE_LEVEL, () -> u32,);
            if level < FEATURE_LEVEL_10_0 {
               return Err(format!("Discord's Direct3D device is feature level {level:#x}"));
            }
            let mut out = null_mut();
            let hr = com!(
               d,
               CREATE_VERTEX_SHADER,
               (*const c_void, usize, Ptr, *mut Ptr) -> i32,
               vs_code.as_ptr().cast(),
               vs_code.len(),
               null_mut(),
               &raw mut out,
            );
            let vs = created(hr, out, "vertex shader")?;
            let mut out = null_mut();
            let hr = com!(
               d,
               CREATE_PIXEL_SHADER,
               (*const c_void, usize, Ptr, *mut Ptr) -> i32,
               ps_code.as_ptr().cast(),
               ps_code.len(),
               null_mut(),
               &raw mut out,
            );
            let ps = created(hr, out, "pixel shader")?;
            let (sampler, [blend, screen], raster) = fixed_states(d)?;
            let buffer_desc = BufferDesc {
               byte_width:   u32::try_from(size_of::<Constants>()).unwrap_or(32),
               usage:        0,
               bind_flags:   BIND_CONSTANT_BUFFER,
               cpu_access:   0,
               misc_flags:   0,
               struct_bytes: 0,
            };
            let mut out = null_mut();
            let hr = com!(
               d,
               CREATE_BUFFER,
               (*const BufferDesc, *const SubresourceData, *mut Ptr) -> i32,
               &raw const buffer_desc,
               null(),
               &raw mut out,
            );
            let cbuffer = created(hr, out, "constant buffer")?;
            Ok(Self {
               device,
               vs,
               ps,
               sampler,
               blend,
               screen,
               raster,
               cbuffer,
               constant: None,
               textures: Vec::new(),
            })
         }
      }

      /// Makes or refreshes texture `slot`, one of those before it or the
      /// next, with `frame` of `picture`, which `generation` shows there.
      fn texture(
         &mut self,
         context: Ptr,
         slot: usize,
         (generation, srgb): (u64, bool),
         picture: &Picture,
         frame: usize,
      ) -> Result<Ptr, String> {
         let rgba = &picture
            .frames
            .get(frame)
            .ok_or("the picture has no frames")?
            .rgba;
         let pitch = picture.width * 4;
         let current = self
            .textures
            .get(slot)
            .is_some_and(|texture| texture.generation == generation && texture.srgb == srgb);
         if !current {
            self.textures.truncate(slot);
            let desc = Texture2dDesc {
               width: picture.width,
               height: picture.height,
               mip_levels: 1,
               array_size: 1,
               format: FORMAT_RGBA8_TYPELESS,
               sample_count: 1,
               bind_flags: BIND_SHADER_RESOURCE,
               ..Texture2dDesc::default()
            };
            let data = SubresourceData {
               bytes:       rgba.as_ptr().cast(),
               pitch,
               slice_pitch: 0,
            };
            let d = self.device.get();
            // SAFETY: ID3D11Device methods with descriptions, pixels of the
            // stated size and out pointers that live for each call.
            unsafe {
               let mut out = null_mut();
               let hr = com!(
                  d,
                  CREATE_TEXTURE2D,
                  (*const Texture2dDesc, *const SubresourceData, *mut Ptr) -> i32,
                  &raw const desc,
                  &raw const data,
                  &raw mut out,
               );
               let texture = created(hr, out, "picture texture")?;
               let view = ViewDesc {
                  format:    if srgb { FORMAT_RGBA8_UNORM_SRGB } else { FORMAT_RGBA8_UNORM },
                  dimension: SRV_DIMENSION_TEXTURE2D,
                  detail:    [0, 1, 0, 0],
               };
               let mut out = null_mut();
               let hr = com!(
                  d,
                  CREATE_SRV,
                  (Ptr, *const ViewDesc, *mut Ptr) -> i32,
                  texture.get(),
                  &raw const view,
                  &raw mut out,
               );
               let srv = created(hr, out, "picture view")?;
               self.textures.push(Texture {
                  generation,
                  frame,
                  srgb,
                  image: texture,
                  srv,
               });
            }
         }
         let texture = self
            .textures
            .get_mut(slot)
            .ok_or("the picture texture is gone")?;
         if texture.frame != frame {
            // SAFETY: UpdateSubresource of the whole texture from a frame of
            // its size.
            unsafe {
               com!(
                  context,
                  UPDATE_SUBRESOURCE,
                  (Ptr, u32, *const c_void, *const c_void, u32, u32),
                  texture.image.get(),
                  0,
                  null(),
                  rgba.as_ptr().cast(),
                  pitch,
                  0,
               );
            }
            texture.frame = frame;
         }
         Ok(texture.srv.get())
      }
   }

   /// Where the picture lands in a target of which only `shown` is seen: the
   /// shader's `map` from CSS `background-size` and `background-position`.
   fn placement(
      target: (f32, f32),
      shown: (f32, f32),
      picture: (f32, f32),
      size: WallpaperSize,
      position: [f32; 2],
   ) -> [f32; 4] {
      let (tw, th) = shown;
      let (pw, ph) = (picture.0.max(1.0), picture.1.max(1.0));
      let fill = match size {
         WallpaperSize::Cover => (tw / pw).max(th / ph),
         WallpaperSize::Contain => (tw / pw).min(th / ph),
      };
      let (dw, dh) = ((pw * fill).max(1.0), (ph * fill).max(1.0));
      let (ox, oy) = ((tw - dw) * position[0], (th - dh) * position[1]);
      // A corner at 1.0 is the target's far edge, 0.5 of the triangle's 2.
      [target.0 / dw, target.1 / dh, -ox / dw, -oy / dh]
   }

   /// Where a layer lands in a target of which only `seen` is seen, and what
   /// of the target its box covers. `None` when that is nothing.
   #[expect(
      clippy::cast_precision_loss,
      reason = "picture sides are at most 4096, exact in f32"
   )]
   fn laid(
      overlay: &Overlay,
      target: (f32, f32),
      seen: (f32, f32),
      ms: u64,
   ) -> Option<(Constants, Rect)> {
      let window = Window {
         width:  seen.0,
         height: seen.1,
         scale:  crate::backdrop::screen().2,
      };
      let [left, top, width, height] = overlay.layer.place(window);
      let (opacity, grown) = overlay.layer.look(ms);
      let (wide, high) = (width * grown, height * grown);
      // It grows about its middle, as CSS has it.
      let (x, y) = (left + (width - wide) / 2.0, top + (height - high) / 2.0);
      if opacity <= 0.0 || wide < 1.0 || high < 1.0 {
         return None;
      }
      let picture = (overlay.picture.width as f32, overlay.picture.height as f32);
      let (sx, sy) = (wide / picture.0.max(1.0), high / picture.1.max(1.0));
      let (sx, sy) = match overlay.layer.fill {
         LayerFill::Stretch => (sx, sy),
         LayerFill::Cover => (sx.max(sy), sx.max(sy)),
         LayerFill::Contain => (sx.min(sy), sx.min(sy)),
      };
      let (dw, dh) = ((picture.0 * sx).max(1.0), (picture.1 * sy).max(1.0));
      let [px, py] = overlay.layer.position;
      let (px, py) = ((wide - dw).mul_add(px, x), (high - dh).mul_add(py, y));
      #[expect(
         clippy::cast_possible_truncation,
         reason = "clamped to the target, whose sides fit"
      )]
      let at = |edge: f32, side: f32| edge.clamp(0.0, side) as i32;
      let clip = Rect {
         left:   at(x.floor(), target.0),
         top:    at(y.floor(), target.1),
         right:  at((x + wide).ceil(), target.0),
         bottom: at((y + high).ceil(), target.1),
      };
      let constants = Constants {
         map:  [target.0 / dw, target.1 / dh, -px / dw, -py / dh],
         tint: [opacity, 0.0, 0.0, 0.0],
      };
      (clip.left < clip.right && clip.top < clip.bottom).then_some((constants, clip))
   }

   /// What `a` and `b` share, if anything.
   fn shared(a: Rect, b: Rect) -> Option<Rect> {
      let both = Rect {
         left:   a.left.max(b.left),
         top:    a.top.max(b.top),
         right:  a.right.min(b.right),
         bottom: a.bottom.min(b.bottom),
      };
      (both.left < both.right && both.top < both.bottom).then_some(both)
   }

   /// `IDXGIResource`.
   const IID_DXGI_RESOURCE: Guid = Guid(0x035f_3ab4, 0x482e, 0x4e50, [
      0xb4, 0x1f, 0x8a, 0x7f, 0x8b, 0xd8, 0x96, 0x0b,
   ]);
   /// `IDXGIResource::GetUsage`.
   const DXGI_RESOURCE_GET_USAGE: usize = 9;
   /// `DXGI_USAGE_BACK_BUFFER`.
   const USAGE_BACK_BUFFER: u32 = 0x40;

   /// Whether `rtv` draws into a swap chain's buffer, that is, a window.
   fn is_back_buffer(rtv: Ptr) -> bool {
      // The tests draw into a plain texture standing in for the window.
      if cfg!(test) {
         return true;
      }
      let rtv = std::mem::ManuallyDrop::new(Com(rtv));
      let mut resource = null_mut();
      // SAFETY: ID3D11View::GetResource on the live view, AddRef-ing it.
      unsafe { com!(rtv.get(), VIEW_GET_RESOURCE, (*mut Ptr), &raw mut resource) };
      let Some(dxgi) = Com::new(resource).and_then(|r| r.query(&IID_DXGI_RESOURCE)) else {
         return false;
      };
      let mut usage = 0u32;
      // SAFETY: IDXGIResource::GetUsage into a DXGI_USAGE (a UINT).
      let hr = unsafe { com!(dxgi.get(), DXGI_RESOURCE_GET_USAGE, (*mut u32) -> i32, &raw mut usage) };
      hr >= 0 && usage & USAGE_BACK_BUFFER != 0
   }

   #[link(name = "user32")]
   unsafe extern "system" {
      fn IsWindow(hwnd: isize) -> i32;
      fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
      fn GetClassNameW(hwnd: isize, name: *mut u16, max: i32) -> i32;
      fn GetWindowLongPtrW(hwnd: isize, index: i32) -> isize;
      fn GetClientRect(hwnd: isize, rect: *mut Rect) -> i32;
      fn EnumWindows(each: unsafe extern "system" fn(isize, isize) -> i32, found: isize) -> i32;
      }

   const GWL_EXSTYLE: i32 = -20;
   const GWLP_USERDATA: i32 = -21;
   /// How much of GPUI's renderer is searched for its window handle. Each
   /// window has its own renderer, and the handle doesn't sit at the same
   /// offset in each: the in-game overlay's is past 0x1000.
   const RENDERER_SCAN: usize = 0x2000;
   /// Draws of a renderer that look for the window it is part of before it is
   /// only looked for every so many, and how many.
   const EAGER_SEARCHES: u32 = 64;
   const SEARCH_EVERY: u32 = 256;
   /// Renderers whose window was looked for, kept to this many.
   const KNOWN_RENDERERS: usize = 16;

   /// What tells a renderer's window.
   #[derive(Clone, Copy)]
   enum Told {
      /// The renderer is part of this window's own state.
      Owner(usize),
      /// The renderer keeps a handle at this offset, maybe another window's.
      Field(usize),
      Nothing,
   }

   struct Known {
      renderer: usize,
      told:     Told,
      /// Draws so far without an owner.
      draws:    u32,
   }

   static RENDERER_WINDOWS: Mutex<Vec<Known>> = Mutex::new(Vec::new());
   static LOST_LOGGED: AtomicBool = AtomicBool::new(false);
   static SKIP_LOGGED: AtomicBool = AtomicBool::new(false);

   /// Whether `hwnd` is a live window of this process.
   fn our_window(hwnd: usize) -> bool {
      if !(0x1_0000..=u32::MAX as usize).contains(&hwnd) {
         return false;
      }
      let mut pid = 0u32;
      // SAFETY: Win32 queries that accept any handle value.
      unsafe {
         IsWindow(hwnd.cast_signed()) != 0
            && GetWindowThreadProcessId(hwnd.cast_signed(), &raw mut pid) != 0
            && pid == std::process::id()
      }
   }

   fn gpui_window(hwnd: usize) -> bool {
      if !our_window(hwnd) {
         return false;
      }
      let mut class = [0u16; 32];
      // SAFETY: a buffer of the length passed.
      let n = unsafe { GetClassNameW(hwnd.cast_signed(), class.as_mut_ptr(), 32) };
      class
         .get(..usize::try_from(n).unwrap_or_default())
         .is_some_and(|name| String::from_utf16_lossy(name) == "Zed::Window")
   }

   /// Reads the pointer-sized field at `renderer + offset`.
   fn field(renderer: usize, offset: usize) -> Option<usize> {
      let at = renderer.checked_add(offset)?;
      // SAFETY: `readable` checked the field is committed, readable memory.
      readable(at, 8).then(|| unsafe {
         std::ptr::with_exposed_provenance::<usize>(at).read_volatile()
      })
   }

   /// Whether GPUI window `hwnd` is one the wallpaper goes under.
   fn themed_window(hwnd: usize) -> bool {
      // SAFETY: a Win32 query on a window of this process.
      #[expect(
         clippy::cast_possible_truncation,
         clippy::cast_sign_loss,
         reason = "the extended style is a DWORD stored in a LONG_PTR; its low 32 bits are the value"
      )]
      let ex = unsafe { GetWindowLongPtrW(hwnd.cast_signed(), GWL_EXSTYLE) } as u32;
      crate::backdrop::themes_window(ex)
   }

   /// How far into GPUI's window state its renderer starts at most.
   const RENDERER_REACH: usize = 0x4000;

   /// How far into `hwnd`'s own window state `renderer` sits, if it does: a
   /// GPUI window's user data points at the `Rc` whose value the renderer is
   /// a field of.
   fn reach(hwnd: usize, renderer: usize) -> Option<usize> {
      // SAFETY: a Win32 query on a window of this process.
      let user_data = unsafe { GetWindowLongPtrW(hwnd.cast_signed(), GWLP_USERDATA) };
      let state = field(user_data.cast_unsigned(), 0)?;
      renderer
         .checked_sub(state)
         .filter(|&reach| state != 0 && reach < RENDERER_REACH)
   }

   /// This process's GPUI windows, hidden ones too.
   fn gpui_windows() -> Vec<usize> {
      unsafe extern "system" fn each(hwnd: isize, list: isize) -> i32 {
// SAFETY: `list` is the vector passed to `EnumWindows` below, which
         // calls this on its own thread before it returns.
         let found = unsafe {
            &mut *std::ptr::with_exposed_provenance_mut::<Vec<usize>>(list.cast_unsigned())
         };
         if gpui_window(hwnd.cast_unsigned()) {
            found.push(hwnd.cast_unsigned());
         }
         1
      }
      let mut found = Vec::new();
      // SAFETY: a callback of the signature Windows calls, and a vector that
      // outlives the call.
      let listed = unsafe { EnumWindows(each, (&raw mut found).expose_provenance().cast_signed()) };
      if listed == 0 {
         log::warn!("backdrop: Windows lists no windows");
      }
      found
   }

   /// The window whose own state `renderer` is part of.
   fn owner_of(renderer: usize) -> Option<usize> {
      gpui_windows()
         .into_iter()
         .filter_map(|hwnd| Some((reach(hwnd, renderer)?, hwnd)))
         .min()
         .map(|(_, hwnd)| hwnd)
   }

   /// Where `renderer` keeps a window's handle. It also holds those of other
   /// windows, such as the main one in the overlay's, so one the theme leaves
   /// alone wins over the first one found.
   fn handle_in(renderer: usize) -> Option<usize> {
      let windows = (0..RENDERER_SCAN)
         .step_by(8)
         .map_while(|offset| Some((offset, field(renderer, offset)?)))
         .filter(|&(_, hwnd)| gpui_window(hwnd))
         .collect::<Vec<_>>();
      windows
         .iter()
         .find(|&&(_, hwnd)| !themed_window(hwnd))
         .or_else(|| windows.first())
         .map(|&(offset, _)| offset)
   }

   /// The window GPUI's `renderer` draws into, if it can be told. Windows that
   /// can't be, like the one Discord loads in, don't use up another's tries.
   fn window_of(renderer: usize) -> Option<usize> {
      let resolve = |told| {
         match told {
            Told::Owner(hwnd) => {
               Some(hwnd).filter(|&hwnd| gpui_window(hwnd) && reach(hwnd, renderer).is_some())
            },
            Told::Field(offset) => field(renderer, offset).filter(|&hwnd| gpui_window(hwnd)),
            Told::Nothing => None,
         }
      };
      let (mut told, draws) = RENDERER_WINDOWS
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .iter()
         .find(|known| known.renderer == renderer)
         .map_or((Told::Nothing, 0), |known| (known.told, known.draws));
      let mut window = resolve(told);
      if matches!(told, Told::Owner(_)) && window.is_some() {
         return window;
      }
      // A window can draw before its state is linked to it, so a handle found
      // in the renderer only counts until its owner is.
      if searches_at(draws) {
         if let Some(hwnd) = owner_of(renderer) {
            log::info!("backdrop: renderer {renderer:#x} is part of window {hwnd:#x}");
            told = Told::Owner(hwnd);
         } else if window.is_none() {
            told = handle_in(renderer).map_or(Told::Nothing, Told::Field);
         }
         window = resolve(told);
      }
      if window.is_none() && draws == EAGER_SEARCHES && !LOST_LOGGED.swap(true, Ordering::Relaxed) {
         log::warn!(
            "backdrop: no window for renderer {renderer:#x} yet; the wallpaper is painted in it"
         );
      }
      let mut known = RENDERER_WINDOWS
         .lock()
         .unwrap_or_else(PoisonError::into_inner);
      known.retain(|known| known.renderer != renderer);
      if known.len() >= KNOWN_RENDERERS {
         known.remove(0);
      }
      known.push(Known {
         renderer,
         told,
         draws: draws.saturating_add(1),
      });
      window
   }

   /// Whether the draw after `draws` ones without an owner looks for it again.
   const fn searches_at(draws: u32) -> bool {
      draws < EAGER_SEARCHES || draws.is_multiple_of(SEARCH_EVERY)
   }

   /// Whether the window the running draw targets should get the wallpaper:
   /// not Discord's in-game overlay. A draw whose window can't be told is
   /// painted, as before windows were told apart.
   fn themed_target() -> bool {
      let Some(hwnd) = crate::gpui_theme::drawing_renderer().and_then(window_of) else {
         return true;
      };
      let themed = themed_window(hwnd);
      if !themed && !SKIP_LOGGED.swap(true, Ordering::Relaxed) {
         log::info!("backdrop: leaving overlay window {hwnd:#x} unpainted");
      }
      themed
   }

   /// How much of the back buffer of the window being drawn is seen. GPUI
   /// keeps it larger than a maximized window's inside.
   fn seen(buffer: (f32, f32)) -> (f32, f32) {
      let Some(hwnd) = crate::gpui_theme::drawing_renderer().and_then(window_of) else {
         return buffer;
      };
      let mut inside = Rect::default();
      // SAFETY: a window `window_of` found alive, and a rectangle to fill in.
      let read = unsafe { GetClientRect(hwnd.cast_signed(), &raw mut inside) };
      if read == 0 || inside.right <= 0 || inside.bottom <= 0 {
         return buffer;
      }
      #[expect(clippy::cast_precision_loss, reason = "window sides are exact in f32")]
      let (width, height) = (inside.right as f32, inside.bottom as f32);
      (width.min(buffer.0), height.min(buffer.1))
   }

   /// Draws `shown` into `rtv` inside `rects` (all of it when empty).
   fn paint(context: Ptr, rtv: Ptr, rects: &[Rect], shown: &Shown) -> Result<(), String> {
      let rtv = std::mem::ManuallyDrop::new(Com(rtv));
      let mut view = ViewDesc::default();
      let (mut resource, mut device) = (null_mut(), null_mut());
      // SAFETY: ID3D11RenderTargetView and ID3D11DeviceChild methods on the
      // live view GPUI cleared, each AddRef-ing what it hands out.
      unsafe {
         com!(rtv.get(), RTV_GET_DESC, (*mut ViewDesc), &raw mut view);
         com!(rtv.get(), VIEW_GET_RESOURCE, (*mut Ptr), &raw mut resource);
         com!(rtv.get(), GET_DEVICE, (*mut Ptr), &raw mut device);
      }
      let (resource, device) = (
         Com::new(resource).ok_or("the window target has no texture")?,
         Com::new(device).ok_or("the window target has no device")?,
      );
      let texture = resource
         .query(&IID_TEXTURE2D)
         .ok_or("the window target isn't a 2D texture")?;
      let mut desc = Texture2dDesc::default();
      // SAFETY: ID3D11Texture2D::GetDesc into a description of its layout.
      unsafe { com!(texture.get(), TEXTURE2D_GET_DESC, (*mut Texture2dDesc), &raw mut desc) };
      let srgb = SRGB_FORMATS.contains(&view.format);
      let mut gpu_slot = GPU.lock().unwrap_or_else(PoisonError::into_inner);
      if gpu_slot
         .as_ref()
         .is_none_or(|gpu| gpu.device.get() != device.get())
      {
         *gpu_slot = None;
         *gpu_slot = Some(Gpu::new(device)?);
      }
      let gpu = gpu_slot.as_mut().ok_or("no Direct3D resources")?;
      #[expect(clippy::cast_precision_loss, reason = "texture sides are at most 16384, exact in f32")]
      let (width, height) = (desc.width as f32, desc.height as f32);
      let full = Rect {
         left:   0,
         top:    0,
         right:  i32::try_from(desc.width).unwrap_or(i32::MAX),
         bottom: i32::try_from(desc.height).unwrap_or(i32::MAX),
      };
      let quads = quads(context, gpu, shown, srgb, (width, height), full)?;
      let rects = if rects.is_empty() {
         std::slice::from_ref(&full)
      } else {
         rects
      };
      let viewport = Viewport {
         x: 0.0,
         y: 0.0,
         width,
         height,
         min_depth: 0.0,
         max_depth: 1.0,
      };
      draw(context, gpu, rtv.get(), &quads, &viewport, rects);
      drop(gpu_slot);
      Ok(())
   }

   /// The wallpaper and its layers over a `target` of size `full`, their
   /// textures made.
   #[expect(
      clippy::cast_precision_loss,
      reason = "picture sides are at most 4096, exact in f32"
   )]
   fn quads(
      c: Ptr,
      gpu: &mut Gpu,
      shown: &Shown,
      srgb: bool,
      target: (f32, f32),
      full: Rect,
   ) -> Result<Vec<Quad>, String> {
      let seen = seen(target);
      let of = (shown.generation, srgb);
      let mut quads = vec![Quad {
         srv:       gpu.texture(c, 0, of, &shown.picture, shown.frame_now())?,
         constants: Constants {
            map:  placement(
               target,
               seen,
               (shown.picture.width as f32, shown.picture.height as f32),
               shown.size,
               shown.position,
            ),
            tint: [shown.opacity.clamp(0.0, 1.0), 0.0, 0.0, 0.0],
         },
         screen:    false,
         clip:      full,
      }];
      let ms = shown.shown_ms();
      for (slot, overlay) in (1..).zip(&shown.overlays) {
         // Made in turn, whether it shows this moment or not.
         let srv = gpu.texture(c, slot, of, &overlay.picture, 0)?;
         if let Some((constants, clip)) = laid(overlay, target, seen, ms) {
            quads.push(Quad {
               srv,
               constants,
               screen: overlay.layer.screen,
               clip,
            });
         }
      }
      Ok(quads)
   }

   /// The most render targets a context draws into.
   const MOST_TARGETS: usize = 8;
   /// The most viewports, and scissor rectangles, it holds.
   const MOST_AREAS: usize = 16;

   /// The first `count` of `items` are bound.
   struct Areas<T> {
      items: [T; MOST_AREAS],
      count: u32,
   }

   impl<T: Copy + Default> Areas<T> {
      /// Room for a getter to fill, which reads `count` as how much.
      fn room() -> Self {
         Self {
            items: [T::default(); MOST_AREAS],
            count: 16,
         }
      }
   }

   /// What [`draw`] binds over, as GPUI had it. Each object is a reference of
   /// its own, null where nothing was bound.
   struct Bound {
      targets:      [Option<Com>; MOST_TARGETS],
      depth:        Option<Com>,
      blend:        Option<Com>,
      blend_factor: [f32; 4],
      sample_mask:  u32,
      raster:       Option<Com>,
      viewports:    Areas<Viewport>,
      scissors:     Areas<Rect>,
      layout:       Option<Com>,
      topology:     u32,
      vs:           Option<Com>,
      ps:           Option<Com>,
      vs_constants: Option<Com>,
      ps_constants: Option<Com>,
      resource:     Option<Com>,
      sampler:      Option<Com>,
   }

   fn bound(slot: Option<&Com>) -> Ptr {
      slot.map_or(null_mut(), Com::get)
   }

   impl Bound {
      /// # Safety
      /// `c` is a live immediate context, on the thread drawing with it.
      unsafe fn read(c: Ptr) -> Self {
         // SAFETY: each getter fills in the one object or as many as it is told
         // its array holds, AddRef-ing them, and the two area getters answer
         // how many they filled in.
         unsafe {
            let one = |index: usize| {
               let mut out = null_mut();
               com!(c, index, (*mut Ptr), &raw mut out);
               Com::new(out)
            };
            let first = |index: usize| {
               let mut out = null_mut();
               com!(c, index, (u32, u32, *mut Ptr), 0, 1, &raw mut out);
               Com::new(out)
            };
            let shader = |index: usize| {
               let mut out = null_mut();
               com!(
                  c,
                  index,
                  (*mut Ptr, *mut Ptr, *mut u32),
                  &raw mut out,
                  null_mut(),
                  null_mut(),
               );
               Com::new(out)
            };
            let mut targets = [null_mut(); MOST_TARGETS];
            let mut depth = null_mut();
            com!(
               c,
               OM_GET_RENDER_TARGETS,
               (u32, *mut Ptr, *mut Ptr),
               8,
               targets.as_mut_ptr(),
               &raw mut depth,
            );
            let mut blend = null_mut();
            let (mut blend_factor, mut sample_mask) = ([0.0f32; 4], 0u32);
            com!(
               c,
               OM_GET_BLEND_STATE,
               (*mut Ptr, *mut [f32; 4], *mut u32),
               &raw mut blend,
               &raw mut blend_factor,
               &raw mut sample_mask,
            );
            let mut viewports = Areas::<Viewport>::room();
            com!(
               c,
               RS_GET_VIEWPORTS,
               (*mut u32, *mut Viewport),
               &raw mut viewports.count,
               viewports.items.as_mut_ptr(),
            );
            let mut scissors = Areas::<Rect>::room();
            com!(
               c,
               RS_GET_SCISSOR_RECTS,
               (*mut u32, *mut Rect),
               &raw mut scissors.count,
               scissors.items.as_mut_ptr(),
            );
            let mut topology = 0u32;
            com!(c, IA_GET_PRIMITIVE_TOPOLOGY, (*mut u32), &raw mut topology);
            Self {
               targets: targets.map(Com::new),
               depth: Com::new(depth),
               blend: Com::new(blend),
               blend_factor,
               sample_mask,
               raster: one(RS_GET_STATE),
               viewports,
               scissors,
               layout: one(IA_GET_INPUT_LAYOUT),
               topology,
               vs: shader(VS_GET_SHADER),
               ps: shader(PS_GET_SHADER),
               vs_constants: first(VS_GET_CONSTANT_BUFFERS),
               ps_constants: first(PS_GET_CONSTANT_BUFFERS),
               resource: first(PS_GET_SHADER_RESOURCES),
               sampler: first(PS_GET_SAMPLERS),
            }
         }
      }

      /// # Safety
      /// As [`Self::read`], on the same context.
      unsafe fn restore(&self, c: Ptr) {
         let targets = self.targets.each_ref().map(|target| bound(target.as_ref()));
         // SAFETY: the objects are alive through `self`, and every pointer
         // passed lives for its call.
         unsafe {
            let first = |index: usize, object: &Option<Com>| {
               let raw = bound(object.as_ref());
               com!(c, index, (u32, u32, *const Ptr), 0, 1, &raw const raw);
            };
            com!(
               c,
               OM_SET_RENDER_TARGETS,
               (u32, *const Ptr, Ptr),
               8,
               targets.as_ptr(),
               bound(self.depth.as_ref()),
            );
            // After the targets: a texture still drawn into can't be read.
            first(PS_SET_SHADER_RESOURCES, &self.resource);
            com!(
               c,
               OM_SET_BLEND_STATE,
               (Ptr, *const [f32; 4], u32),
               bound(self.blend.as_ref()),
               &raw const self.blend_factor,
               self.sample_mask,
            );
            com!(c, RS_SET_STATE, (Ptr), bound(self.raster.as_ref()));
            com!(
               c,
               RS_SET_VIEWPORTS,
               (u32, *const Viewport),
               self.viewports.count,
               self.viewports.items.as_ptr(),
            );
            com!(
               c,
               RS_SET_SCISSOR_RECTS,
               (u32, *const Rect),
               self.scissors.count,
               self.scissors.items.as_ptr(),
            );
            com!(c, IA_SET_INPUT_LAYOUT, (Ptr), bound(self.layout.as_ref()));
            com!(c, IA_SET_PRIMITIVE_TOPOLOGY, (u32), self.topology);
            com!(
               c,
               VS_SET_SHADER,
               (Ptr, *const Ptr, u32),
               bound(self.vs.as_ref()),
               null(),
               0,
            );
            com!(
               c,
               PS_SET_SHADER,
               (Ptr, *const Ptr, u32),
               bound(self.ps.as_ref()),
               null(),
               0,
            );
            first(VS_SET_CONSTANT_BUFFERS, &self.vs_constants);
            first(PS_SET_CONSTANT_BUFFERS, &self.ps_constants);
            first(PS_SET_SAMPLERS, &self.sampler);
         }
      }
   }

   /// Draws `quads` into `target` over `rects`, and leaves what was bound
   /// bound.
   fn draw(
      c: Ptr,
      gpu: &mut Gpu,
      target: Ptr,
      quads: &[Quad],
      viewport: &Viewport,
      rects: &[Rect],
   ) {
      // SAFETY: ID3D11DeviceContext methods on the immediate context, on the
      // thread drawing with it. Every pointer passed lives for its call.
      unsafe {
         let before = Bound::read(c);
         com!(c, IA_SET_INPUT_LAYOUT, (Ptr), null_mut());
         com!(c, OM_SET_RENDER_TARGETS, (u32, *const Ptr, Ptr), 1, &raw const target, null_mut());
         com!(c, RS_SET_VIEWPORTS, (u32, *const Viewport), 1, std::ptr::from_ref::<Viewport>(viewport));
         com!(c, RS_SET_STATE, (Ptr), gpu.raster.get());
         com!(c, IA_SET_PRIMITIVE_TOPOLOGY, (u32), TOPOLOGY_TRIANGLE_LIST);
         com!(c, VS_SET_SHADER, (Ptr, *const Ptr, u32), gpu.vs.get(), null(), 0);
         com!(c, PS_SET_SHADER, (Ptr, *const Ptr, u32), gpu.ps.get(), null(), 0);
         let cbuffer = gpu.cbuffer.get();
         com!(c, VS_SET_CONSTANT_BUFFERS, (u32, u32, *const Ptr), 0, 1, &raw const cbuffer);
         com!(c, PS_SET_CONSTANT_BUFFERS, (u32, u32, *const Ptr), 0, 1, &raw const cbuffer);
         let sampler = gpu.sampler.get();
         com!(c, PS_SET_SAMPLERS, (u32, u32, *const Ptr), 0, 1, &raw const sampler);
         for quad in quads {
            if gpu.constant != Some(quad.constants) {
               com!(
                  c,
                  UPDATE_SUBRESOURCE,
                  (Ptr, u32, *const c_void, *const c_void, u32, u32),
                  gpu.cbuffer.get(),
                  0,
                  null(),
                  (&raw const quad.constants).cast(),
                  0,
                  0,
               );
               gpu.constant = Some(quad.constants);
            }
            let blend = if quad.screen { &gpu.screen } else { &gpu.blend };
            let factor = [0.0f32; 4];
            com!(
               c,
               OM_SET_BLEND_STATE,
               (Ptr, *const [f32; 4], u32),
               blend.get(),
               &raw const factor,
               u32::MAX,
            );
            com!(
               c,
               PS_SET_SHADER_RESOURCES,
               (u32, u32, *const Ptr),
               0,
               1,
               &raw const quad.srv
            );
            for rect in rects.iter().filter_map(|rect| shared(*rect, quad.clip)) {
               com!(
                  c,
                  RS_SET_SCISSOR_RECTS,
                  (u32, *const Rect),
                  1,
                  &raw const rect
               );
               com!(c, DRAW, (u32, u32), 3, 0);
            }
         }
         before.restore(c);
      }
   }

   #[cfg(test)]
   pub mod tests {
      use phoenix_themes::decode::{
         Frame,
         Picture,
      };

      use super::*;

      const CREATE_RTV: usize = 9;
      const MAP: usize = 14;
      const UNMAP: usize = 15;
      const COPY_RESOURCE: usize = 47;
      const FORMAT_BGRA8_UNORM: u32 = 87;
      const BIND_RENDER_TARGET: u32 = 0x20;
      const USAGE_STAGING: u32 = 3;
      const CPU_READ: u32 = 0x20000;

      #[repr(C)]
      struct Mapped {
         data:        *mut u8,
         pitch:       u32,
         depth_pitch: u32,
      }

      #[repr(C)]
      struct WindowClass {
         style:        u32,
         proc:         unsafe extern "system" fn(isize, u32, usize, isize) -> isize,
         class_extra:  i32,
         window_extra: i32,
         instance:     *mut c_void,
         icon:         isize,
         cursor:       isize,
         background:   isize,
         menu:         *const u16,
         name:         *const u16,
      }

      #[link(name = "user32")]
      unsafe extern "system" {
         fn DefWindowProcW(hwnd: isize, message: u32, w: usize, l: isize) -> isize;
         fn RegisterClassW(class: *const WindowClass) -> u16;
         fn CreateWindowExW(
            ex: u32,
            class: *const u16,
            title: *const u16,
            style: u32,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
            parent: isize,
            menu: isize,
            instance: *mut c_void,
            param: *const c_void,
         ) -> isize;
         fn SetWindowLongPtrW(hwnd: isize, index: i32, value: isize) -> isize;
         fn DestroyWindow(hwnd: isize) -> i32;
      }

      #[test]
      fn a_window_is_told_after_another_renderer_never_was() {
         let empty = [0usize; 0x400];
         let lost = empty.as_ptr().expose_provenance();
         for _ in 0..EAGER_SEARCHES * 2 {
            assert_eq!(window_of(lost), None);
         }
         assert!(!searches_at(EAGER_SEARCHES) && searches_at(SEARCH_EVERY));

         let name = "Zed::Window\0".encode_utf16().collect::<Vec<_>>();
         let class = WindowClass {
            style:        0,
            proc:         DefWindowProcW,
            class_extra:  0,
            window_extra: 0,
            instance:     null_mut(),
            icon:         0,
            cursor:       0,
            background:   0,
            menu:         null(),
            name:         name.as_ptr(),
         };
         let overlay = 0x0800_0000 | 0x80 | 0x20 | 0x8;
         // SAFETY: a class and hidden windows of this test, which live on its
         // own thread until they are destroyed below.
         let (main, over) = unsafe {
            RegisterClassW(&raw const class);
            let open = |ex| {
               CreateWindowExW(
                  ex,
                  name.as_ptr(),
                  null(),
                  0,
                  0,
                  0,
                  8,
                  8,
                  0,
                  0,
                  null_mut(),
                  null(),
               )
            };
            (open(0), open(overlay))
         };
         assert!(main != 0 && over != 0);
         // The overlay's renderer holds the main window's handle first.
         let mut state = vec![0usize; (0x2E0 + RENDERER_SCAN) / 8];
         state[0x60] = main.cast_unsigned();
         let renderer = state.as_ptr().expose_provenance() + 0x2E0;
         assert_eq!(window_of(renderer), Some(main.cast_unsigned()));
         let holder = [state.as_ptr().expose_provenance()];
         // SAFETY: the window's own user data, pointing at `holder`.
         unsafe {
            SetWindowLongPtrW(
               over,
               GWLP_USERDATA,
               holder.as_ptr().expose_provenance().cast_signed(),
            )
         };
         assert_eq!(window_of(renderer), Some(over.cast_unsigned()));
         assert!(themed_window(main.cast_unsigned()) && !themed_window(over.cast_unsigned()));
         // SAFETY: the windows opened above, on their own thread.
         unsafe {
            DestroyWindow(over);
            DestroyWindow(main);
         }
         assert_eq!(window_of(renderer), None);
      }

      /// A WARP device, its context and a `width` x `height` BGRA target.
      struct Target {
         _device:  Com,
         context:  Com,
         texture:  Com,
         staging:  Com,
         rtv:      Com,
         width:    u32,
         height:   u32,
      }

      fn target(width: u32, height: u32) -> Target {
         let create = export("d3d11.dll", c"D3D11CreateDevice").expect("d3d11");
         // SAFETY: D3D11CreateDevice's documented signature.
         let create = unsafe { std::mem::transmute::<*mut c_void, CreateDevice>(create) };
         let (mut device, mut context, mut level) = (null_mut(), null_mut(), 0u32);
         // SAFETY: out pointers that live for the call.
         let hr = unsafe {
            create(
               null_mut(),
               DRIVER_WARP,
               null_mut(),
               CREATE_BGRA_SUPPORT,
               null(),
               0,
               SDK_VERSION,
               &raw mut device,
               &raw mut level,
               &raw mut context,
            )
         };
         assert!(hr >= 0, "WARP device: {hr:#x}");
         let device = Com::new(device).expect("device");
         let context = Com::new(context).expect("context");
         let make = |usage: u32, bind: u32, cpu: u32| {
            let desc = Texture2dDesc {
               width,
               height,
               mip_levels: 1,
               array_size: 1,
               format: FORMAT_BGRA8_UNORM,
               sample_count: 1,
               usage,
               bind_flags: bind,
               cpu_access: cpu,
               ..Texture2dDesc::default()
            };
            let mut out = null_mut();
            // SAFETY: a description and out pointer for the call.
            let hr = unsafe {
               com!(
                  device.get(),
                  CREATE_TEXTURE2D,
                  (*const Texture2dDesc, *const SubresourceData, *mut Ptr) -> i32,
                  &raw const desc,
                  null(),
                  &raw mut out,
               )
            };
            created(hr, out, "test texture").expect("texture")
         };
         let texture = make(0, BIND_RENDER_TARGET, 0);
         let staging = make(USAGE_STAGING, 0, CPU_READ);
         let mut out = null_mut();
         // SAFETY: a render target texture and an out pointer.
         let hr = unsafe {
            com!(
               device.get(),
               CREATE_RTV,
               (Ptr, *const c_void, *mut Ptr) -> i32,
               texture.get(),
               null(),
               &raw mut out,
            )
         };
         let rtv = created(hr, out, "test view").expect("rtv");
         Target {
            _device: device,
            context,
            texture,
            staging,
            rtv,
            width,
            height,
         }
      }

      impl Target {
         /// Clears through the context's own vtable, as GPUI does.
         fn clear(&self, color: [f32; 4]) {
            // SAFETY: ClearRenderTargetView on the live view.
            unsafe {
               com!(
                  self.context.get(),
                  CLEAR_RENDER_TARGET_VIEW,
                  (Ptr, *const [f32; 4]),
                  self.rtv.get(),
                  &raw const color,
               );
            }
         }

         fn clear_rects(&self, color: [f32; 4], rects: &[Rect]) {
            let context1 = self.context.query(&IID_CONTEXT1).expect("context1");
            // SAFETY: ClearView on the live view with `rects`.
            unsafe {
               com!(
                  context1.get(),
                  CLEAR_VIEW,
                  (Ptr, *const [f32; 4], *const Rect, u32),
                  self.rtv.get(),
                  &raw const color,
                  rects.as_ptr(),
                  u32::try_from(rects.len()).unwrap_or_default(),
               );
            }
         }

         /// BGRA pixels, row by row.
         fn read(&self) -> Vec<[u8; 4]> {
            let c = self.context.get();
            let mut mapped = Mapped {
               data:        null_mut(),
               pitch:       0,
               depth_pitch: 0,
            };
            let mut pixels = Vec::new();
            // SAFETY: a copy into the staging twin, mapped for reading and
            // read within its pitch.
            unsafe {
               com!(c, COPY_RESOURCE, (Ptr, Ptr), self.staging.get(), self.texture.get());
               let hr = com!(
                  c,
                  MAP,
                  (Ptr, u32, u32, u32, *mut Mapped) -> i32,
                  self.staging.get(),
                  0,
                  1,
                  0,
                  &raw mut mapped,
               );
               assert!(hr >= 0, "map: {hr:#x}");
               for y in 0..self.height {
                  let row = mapped.data.add((y * mapped.pitch) as usize);
                  for x in 0..self.width {
                     let p = row.add((x * 4) as usize);
                     pixels.push([*p, *p.add(1), *p.add(2), *p.add(3)]);
                  }
               }
               com!(c, UNMAP, (Ptr, u32), self.staging.get(), 0);
            }
            pixels
         }
      }

      /// A picture of opaque red on the left half and opaque blue on the
      /// right, premultiplied already.
      fn halves(width: u32, height: u32) -> Picture {
         let mut rgba = Vec::new();
         for _ in 0..height {
            for x in 0..width {
               rgba.extend_from_slice(if x < width / 2 {
                  &[255, 0, 0, 255]
               } else {
                  &[0, 0, 255, 255]
               });
            }
         }
         Picture {
            width,
            height,
            frames: vec![Frame { rgba, delay_ms: 0 }],
         }
      }

      #[test]
      fn placement_covers_and_centers() {
         let wide = (200.0, 100.0);
         // A square picture covering a 2:1 target is scaled to its width and
         // cropped evenly top and bottom.
         let map = placement(wide, wide, (50.0, 50.0), WallpaperSize::Cover, [0.5, 0.5]);
         assert!((map[0] - 1.0).abs() < 1e-6);
         assert!((map[1] - 0.5).abs() < 1e-6);
         assert!(map[2].abs() < 1e-6);
         assert!((map[3] - 0.25).abs() < 1e-6);
         // Contained, it is scaled to the height and centered across.
         let map = placement(wide, wide, (50.0, 50.0), WallpaperSize::Contain, [0.5, 0.5]);
         assert!((map[0] - 2.0).abs() < 1e-6);
         assert!((map[2] + 0.5).abs() < 1e-6);
         // A taller target than is seen keeps the picture where it was.
         let map = placement((200.0, 150.0), wide, (50.0, 50.0), WallpaperSize::Cover, [
            0.5, 0.5,
         ]);
         assert!((map[1] - 0.75).abs() < 1.0e-6);
         assert!((map[3] - 0.25).abs() < 1.0e-6);
      }

      /// One test for everything touching the process-wide hooks and state.
      /// Everything `of` holds, to compare.
      fn summary(of: &Bound) -> String {
         let objects = [
            &of.depth,
            &of.blend,
            &of.raster,
            &of.layout,
            &of.vs,
            &of.ps,
            &of.vs_constants,
            &of.ps_constants,
            &of.resource,
            &of.sampler,
         ]
         .map(|object| bound(object.as_ref()));
         let targets = of.targets.each_ref().map(|target| bound(target.as_ref()));
         let areas = of
            .viewports
            .items
            .map(|area| [area.x, area.y, area.width, area.height]);
         let cuts = of
            .scissors
            .items
            .map(|cut| [cut.left, cut.top, cut.right, cut.bottom]);
         format!(
            "{objects:?} {targets:?} {} {:?} {} {areas:?} {} {cuts:?} {}",
            of.topology, of.blend_factor, of.sample_mask, of.viewports.count, of.scissors.count
         )
      }

      /// A blue picture screened over the top left quarter, at half strength.
      fn blue_screen() -> Overlay {
         let css = ":root { --background-image: url(https://a.b/c.png) } body::before { content: ''; \
                    position: fixed; left: 0; top: 0; width: 50%; height: 50%; mix-blend-mode: \
                    screen; background: url(https://a.b/d.png) 0 0 / 100% 100%; opacity: .5 }";
         let palette =
            phoenix_themes::ThemeSpec::parse_css(css).resolve(phoenix_themes::ThemeMode::Dark);
         let layer = palette.wallpaper.expect("wallpaper").layers.remove(0);
         let blue = Picture {
            width:  1,
            height: 1,
            frames: vec![Frame {
               rgba:     vec![0, 0, 255, 255],
               delay_ms: 0,
            }],
         };
         Overlay {
            picture: blue,
            layer,
         }
      }

      /// Binds what a draw into `target` needs, and what is bound then.
      fn bind_draw(target: &Target) -> Bound {
         let context = target.context.get();
         let (view, area, cut) = (
            target.rtv.get(),
            Viewport {
               x:         1.0,
               y:         2.0,
               width:     3.0,
               height:    4.0,
               min_depth: 0.0,
               max_depth: 1.0,
            },
            Rect {
               left:   5,
               top:    6,
               right:  7,
               bottom: 8,
            },
         );
         // SAFETY: the test's own context, and pointers that live for each
         // call.
         unsafe {
            com!(
               context,
               OM_SET_RENDER_TARGETS,
               (u32, *const Ptr, Ptr),
               1,
               &raw const view,
               null_mut()
            );
            com!(
               context,
               RS_SET_VIEWPORTS,
               (u32, *const Viewport),
               1,
               &raw const area
            );
            com!(
               context,
               RS_SET_SCISSOR_RECTS,
               (u32, *const Rect),
               1,
               &raw const cut
            );
            com!(context, IA_SET_PRIMITIVE_TOPOLOGY, (u32), 1);
            Bound::read(context)
         }
      }

      #[test]
      fn hooked_clears_paint_the_picture() {
         install().expect("hooks");
         let target = target(16, 8);
         let generation = wallpaper::show_for_test(
            halves(4, 2),
            WallpaperSize::Cover,
            [0.5, 0.5],
            1.0,
            Vec::new(),
         );

         // Outside a renderer draw a clear is only a clear.
         target.clear([0.0, 0.0, 0.0, 0.0]);
         assert!(target.read().iter().all(|p| *p == [0, 0, 0, 0]));

         // Inside one, the picture is painted over the first clear: red on
         // the left, blue on the right, opaque.
         TEST_DRAW.set(Some(1));
         target.clear([0.0, 0.0, 0.0, 0.0]);
         assert!(cleared_in(1));
         let pixels = target.read();
         assert_eq!(pixels[0], [0, 0, 255, 255], "left is red (BGRA)");
         assert_eq!(pixels[15], [255, 0, 0, 255], "right is blue (BGRA)");
         assert!(wallpaper::drawn());
         assert!(wallpaper::shown().is_some_and(|shown| shown.generation == generation));

         // A second clear in the same draw is GPUI's, left alone.
         target.clear([0.0, 1.0, 0.0, 1.0]);
         assert_eq!(target.read()[0], [0, 255, 0, 255]);

         // A damaged-rectangle clear paints only inside its rectangles.
         TEST_DRAW.set(Some(2));
         let rect = Rect {
            left:   0,
            top:    0,
            right:  4,
            bottom: 8,
         };
         target.clear_rects([0.0, 0.0, 0.0, 0.0], &[rect]);
         let pixels = target.read();
         assert_eq!(pixels[0], [0, 0, 255, 255], "inside the rectangle");
         assert_eq!(pixels[8], [0, 255, 0, 255], "outside it, untouched");

         // Half opacity leaves the window half see-through, premultiplied.
         let _ = wallpaper::show_for_test(
            halves(4, 2),
            WallpaperSize::Cover,
            [0.5, 0.5],
            0.5,
            Vec::new(),
         );
         TEST_DRAW.set(Some(3));
         target.clear([0.0, 0.0, 0.0, 0.0]);
         let left = target.read()[0];
         assert!((126..=129).contains(&left[2]) && (126..=129).contains(&left[3]), "{left:?}");

         // A layer lightens what is under its box: blue over red is magenta.
         let _ =
            wallpaper::show_for_test(halves(4, 2), WallpaperSize::Cover, [0.5, 0.5], 1.0, vec![
               blue_screen(),
            ]);
         TEST_DRAW.set(Some(4));
         let context = target.context.get();
         let before = bind_draw(&target);
         target.clear([0.0, 0.0, 0.0, 0.0]);
         // Discord goes on drawing as it was.
         // SAFETY: as above.
         let after = unsafe { Bound::read(context) };
         assert_eq!(summary(&after), summary(&before));
         assert_eq!(after.scissors.count, 1);
         assert_eq!(after.scissors.items[0].left, 5);
         // SAFETY: as above.
         unsafe {
            com!(
               context,
               OM_SET_RENDER_TARGETS,
               (u32, *const Ptr, Ptr),
               0,
               null(),
               null_mut()
            );
         };
         let pixels = target.read();
         let under = pixels[0];
         assert!(
            (126..=129).contains(&under[0]) && under[2] == 255 && under[3] == 255,
            "{under:?}"
         );
         assert_eq!(pixels[4 * 16], [0, 0, 255, 255], "below its box");
         assert_eq!(pixels[15], [255, 0, 0, 255], "beside its box");
         TEST_DRAW.set(None);
      }
   }
}
